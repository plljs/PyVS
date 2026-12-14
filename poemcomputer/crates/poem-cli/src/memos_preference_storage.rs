//! Canonical preference trace revisions, shared by both frontends.
use poem_db::MemoryEntry;
use poem_i18n::t;
use poem_memory::{SideQueryError, memos_preference_trace::PreferenceOperation};
fn invalid(reason: String) -> SideQueryError {
    SideQueryError::ParseFailed { reason }
}
fn configured_embedding_identity(
    context: &crate::CliContext,
) -> Result<Option<(String, String)>, SideQueryError> {
    let Some(config) = crate::memory::embedding_config(context)
        .map_err(|_| invalid(t("cli.memosPreferenceStorage.embeddingConfigInvalid")))?
    else {
        return Ok(None);
    };
    let (_, version) = crate::memory::embedding_client(context, &config)
        .map_err(|_| invalid(t("cli.memosPreferenceStorage.embeddingApiNotConfigured")))?;
    Ok(Some((config.model, version)))
}
pub struct PreferenceIngestionResult {
    pub persisted_ids: Vec<String>,
    pub extraction_failures: Vec<poem_memory::memos_preference_extractor::PreferenceTaskFailure>,
    pub storage_failures: Vec<(String, SideQueryError)>,
    pub duplicate_ids: Vec<String>,
    pub vector_sync_failure: Option<SideQueryError>,
    pub change_log_task_id: Option<String>,
    pub change_log_failure: Option<SideQueryError>,
}
#[derive(Clone, Copy, Default)]
pub struct PreferenceIngestionOptions {
    pub deduplicate_with_text: bool,
}
impl PreferenceIngestionOptions {
    pub fn from_config(context: &crate::CliContext) -> Result<Self, SideQueryError> {
        match context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryPreferenceDedup")
        {
            None => Ok(Self::default()),
            Some(serde_json::Value::Bool(value)) => Ok(Self {
                deduplicate_with_text: *value,
            }),
            _ => Err(invalid(t("cli.memosPreferenceStorage.dedupNotBoolean"))),
        }
    }
}
/// Shared extraction-to-storage orchestration. Each preference kind is one atomic commit.
pub fn ingest_preferences(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    conversations: &[Vec<serde_json::Value>],
    created_at: &str,
    max_workers: usize,
    provider: &dyn poem_memory::SideQueryProvider,
    embed: &(dyn Fn(&str) -> Result<Vec<f64>, SideQueryError> + Sync),
) -> Result<PreferenceIngestionResult, SideQueryError> {
    ingest_preferences_with_options(
        context,
        session,
        conversations,
        created_at,
        max_workers,
        provider,
        embed,
        PreferenceIngestionOptions::from_config(context)?,
    )
}
pub fn ingest_preferences_with_options(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    conversations: &[Vec<serde_json::Value>],
    created_at: &str,
    max_workers: usize,
    provider: &dyn poem_memory::SideQueryProvider,
    embed: &(dyn Fn(&str) -> Result<Vec<f64>, SideQueryError> + Sync),
    options: PreferenceIngestionOptions,
) -> Result<PreferenceIngestionResult, SideQueryError> {
    ingest_preferences_with_task_context(
        context,
        session,
        conversations,
        created_at,
        max_workers,
        provider,
        embed,
        options,
        &serde_json::Map::new(),
        &serde_json::Map::new(),
    )
}
pub fn ingest_preferences_with_task_context(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    conversations: &[Vec<serde_json::Value>],
    created_at: &str,
    max_workers: usize,
    provider: &dyn poem_memory::SideQueryProvider,
    embed: &(dyn Fn(&str) -> Result<Vec<f64>, SideQueryError> + Sync),
    options: PreferenceIngestionOptions,
    info: &serde_json::Map<String, serde_json::Value>,
    user_context: &serde_json::Map<String, serde_json::Value>,
) -> Result<PreferenceIngestionResult, SideQueryError> {
    if !context.allow_write {
        return Err(invalid(t("cli.memosPreferenceStorage.writesDisabled")));
    }
    let access = crate::memory::memory_access_context(context, session);
    let path = crate::memory::persistent_memory_database_path(context);
    let identity = access.clone();
    let registration_session = session.clone();
    let workspace = context.workspace_root.clone();
    crate::memory::run_memory_async(
        async move {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store
                .ensure_session(&registration_session, &workspace)
                .await?;
            store.ensure_memos_identity(&identity).await?;
            if !store
                .memos_cube_access(&identity, &identity.workspace_id)
                .await?
            {
                store
                    .create_memos_cube(&identity, &identity.workspace_id, "Workspace", None)
                    .await?;
            }
            Ok(())
        },
        context.timeout,
    )
    .map_err(|_| invalid(t("cli.memosPreferenceStorage.registryInitFailed")))?;
    let mut trusted = user_context.clone();
    trusted.insert("user_id".into(), serde_json::json!(access.user_id));
    trusted.insert("session_id".into(), serde_json::json!(session.as_str()));
    trusted.insert("mem_cube_id".into(), serde_json::json!(access.workspace_id));
    let batch = poem_memory::memos_preference_extractor::extract_batch(
        conversations,
        "conversation",
        info,
        &trusted,
        created_at,
        max_workers,
        provider,
        embed,
    )?;
    let mut output = PreferenceIngestionResult {
        persisted_ids: Vec::new(),
        extraction_failures: batch.failures,
        storage_failures: Vec::new(),
        duplicate_ids: Vec::new(),
        vector_sync_failure: None,
        change_log_task_id: None,
        change_log_failure: None,
    };
    let mut added_ids = Vec::new();
    for kind in ["explicit_preference", "implicit_preference"] {
        let result = (|| {
            let mut incoming = Vec::new();
            let mut recalled = std::collections::BTreeMap::new();
            for memory in batch
                .memories
                .iter()
                .filter(|m| m.metadata["preference_type"].as_str() == Some(kind))
            {
                let record = poem_memory::memos_preference_adder::to_record(memory)?;
                if options.deduplicate_with_text {
                    let text = CanonicalPreferenceTextRecall {
                        context,
                        session,
                        embed,
                    };
                    if poem_memory::memos_preference_adder::duplicate_in_text(
                        &record, &text, provider,
                    )? {
                        output.duplicate_ids.push(record.id.clone());
                        continue;
                    }
                }
                for (entry, _) in search_preferences(context, session, kind, &record.vector, 5)? {
                    recalled.insert(entry.id.clone(), entry);
                }
                incoming.push(record);
            }
            if incoming.is_empty() {
                return Ok(Vec::new());
            }
            let snapshots: Vec<_> = recalled.into_values().collect();
            let mut old = Vec::new();
            for entry in &snapshots {
                let mut item = poem_memory::memos::TextualMemoryItem::new(&entry.value);
                item.id = entry.id.clone();
                item.metadata = entry.metadata.clone();
                old.push(poem_memory::memos_preference_adder::to_record(&item)?);
            }
            let plan = poem_memory::memos_preference_trace::generate_trace(
                &incoming, &old, created_at, provider, embed,
            )?;
            let store = CanonicalPreferenceTraceStore {
                context,
                session,
                recalled: &snapshots,
            };
            let ids = poem_memory::memos_preference_trace::execute_trace(&store, kind, &plan)?;
            // Only committed insertions belong to the add handler. Revisions and
            // tombstones must not be mislabeled as new memories.
            added_ids.extend(plan.iter().filter_map(|operation| match operation {
                PreferenceOperation::Add(record) => Some(record.id.clone()),
                _ => None,
            }));
            Ok(ids)
        })();
        match result {
            Ok(ids) => output.persisted_ids.extend(ids),
            Err(error) => output.storage_failures.push((kind.into(), error)),
        }
    }
    if crate::memory::drain_vector_jobs(context, session).is_err() {
        output.vector_sync_failure =
            Some(invalid(t("cli.memosPreferenceStorage.vectorSyncQueued")));
    }
    match crate::memos_scheduler_runtime::dispatch_added_memories(context, session, &added_ids) {
        Ok(task) => output.change_log_task_id = task,
        Err(_) => {
            output.change_log_failure =
                Some(invalid(t("cli.memosPreferenceStorage.changeLogFailed")))
        }
    }
    Ok(output)
}
pub struct CanonicalPreferenceSearch<'a> {
    pub context: &'a crate::CliContext,
    pub session: &'a poem_protocol::SessionId,
}
pub struct CanonicalPreferenceTextRecall<'a> {
    pub context: &'a crate::CliContext,
    pub session: &'a poem_protocol::SessionId,
    pub embed: &'a (dyn Fn(&str) -> Result<Vec<f64>, SideQueryError> + Sync),
}
impl poem_memory::memos_preference_adder::PreferenceTextRecall
    for CanonicalPreferenceTextRecall<'_>
{
    fn search_text(
        &self,
        query: &str,
        limit: usize,
        user: &str,
        session: &str,
        cube: &str,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, SideQueryError> {
        let access = crate::memory::memory_access_context(self.context, self.session);
        if access.user_id.as_deref() != Some(user)
            || self.session.as_str() != session
            || access.workspace_id != cube
        {
            return Err(invalid(t(
                "cli.memosPreferenceStorage.textRecallScopeDenied",
            )));
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let path = crate::memory::persistent_memory_database_path(self.context);
        let cube = cube.to_owned();
        let session = session.to_owned();
        let entries = crate::memory::run_memory_async(
            async move {
                use poem_db::MemoryStore;
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                if !store.memos_cube_access(&access, &cube).await? {
                    return Err(poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosPreferenceStorage.textRecallCubeAccessDenied",
                    )));
                }
                Ok(store
                    .list_memories_authorized(&access)
                    .await?
                    .into_iter()
                    .filter(|entry| {
                        entry.thread_id.as_str() == session
                            && entry.metadata["mem_cube_id"].as_str() == Some(&cube)
                            && entry.metadata.get("preference_type").is_none()
                    })
                    .collect::<Vec<_>>())
            },
            self.context.timeout,
        )
        .map_err(|_| invalid(t("cli.memosPreferenceStorage.textRecallFailed")))?;
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let query_vector = (self.embed)(query)?;
        let mut scored = Vec::new();
        // Re-embed with the same provider rather than compare vectors from different models.
        for entry in entries {
            let vector = (self.embed)(&entry.value)?;
            let score = poem_memory::memos_reranker::cosine(&query_vector, &vector)
                .map_err(|_| invalid(t("cli.memosPreferenceStorage.textRecallVectorInvalid")))?;
            let mut item = poem_memory::memos::TextualMemoryItem::new(entry.value);
            item.id = entry.id;
            item.metadata = entry.metadata;
            scored.push((item, score));
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
        scored.truncate(limit);
        Ok(scored.into_iter().map(|(item, _)| item).collect())
    }
}
fn matches_filter(
    metadata: &serde_json::Value,
    filter: &serde_json::Value,
    depth: usize,
) -> Result<bool, SideQueryError> {
    if depth > 32 {
        return Err(invalid(t("cli.memosPreferenceStorage.filterTooDeep")));
    }
    if filter.is_null() {
        return Ok(true);
    }
    let fields = filter
        .as_object()
        .ok_or_else(|| invalid(t("cli.memosPreferenceStorage.filterNotObject")))?;
    let mut matched = true;
    for (key, value) in fields {
        if key == "and" {
            let clauses = value
                .as_array()
                .ok_or_else(|| invalid(t("cli.memosPreferenceStorage.andFilterNotList")))?;
            for clause in clauses {
                matched &= matches_filter(metadata, clause, depth + 1)?;
            }
        } else {
            if value.is_object() || value.is_array() {
                return Err(invalid(t(
                    "cli.memosPreferenceStorage.unsupportedFilterOperator",
                )));
            }
            matched &= metadata.get(key).unwrap_or(&serde_json::Value::Null) == value;
        }
    }
    Ok(matched)
}
impl poem_memory::memos_preference_retriever::PreferenceSearch for CanonicalPreferenceSearch<'_> {
    fn search(
        &self,
        embedding: &[f64],
        _: &str,
        kind: &str,
        limit: usize,
        filter: &serde_json::Value,
    ) -> Result<Vec<poem_memory::memos_preference_retriever::PreferenceHit>, SideQueryError> {
        matches_filter(&serde_json::json!({}), filter, 0)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut hits = Vec::new();
        for (entry, score) in
            search_preferences(self.context, self.session, kind, embedding, usize::MAX)?
        {
            if !matches_filter(&entry.metadata, filter, 0)? {
                continue;
            }
            let payload = entry
                .metadata
                .as_object()
                .cloned()
                .ok_or_else(|| invalid(t("cli.memosPreferenceStorage.metadataInvalid")))?;
            hits.push(poem_memory::memos_preference_retriever::PreferenceHit {
                id: entry.id,
                memory: entry.value,
                score,
                payload,
                vector: None,
            });
            if hits.len() == limit {
                break;
            }
        }
        Ok(hits)
    }
}
/// Exact local cosine retrieval from canonical authorized records, retaining revision snapshots.
pub fn search_preferences(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    collection: &str,
    embedding: &[f64],
    limit: usize,
) -> Result<Vec<(MemoryEntry, f64)>, SideQueryError> {
    if !matches!(collection, "explicit_preference" | "implicit_preference") {
        return Err(invalid(t("cli.memosPreferenceStorage.collectionInvalid")));
    }
    if embedding.is_empty() || embedding.iter().any(|v| !v.is_finite()) {
        return Err(invalid(t("cli.memosPreferenceStorage.queryVectorInvalid")));
    }
    if limit == 0 {
        return Ok(Vec::new());
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let collection = collection.to_owned();
    let embedding = embedding.to_vec();
    let identity = configured_embedding_identity(context)?;
    crate::memory::run_memory_async(
        async move {
            use poem_db::MemoryStore;
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_access(&access, &cube).await? {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosPreferenceStorage.preferenceCubeAccessDenied",
                )));
            }
            let mut results = Vec::new();
            for entry in store.list_memories_authorized(&access).await? {
                if entry.metadata["mem_cube_id"].as_str() != Some(&cube)
                    || entry.metadata["preference_type"].as_str() != Some(&collection)
                {
                    continue;
                }
                if let Some((model, version)) = &identity {
                    if entry.metadata["embedding_model"].as_str() != Some(model)
                        || entry.metadata["embedding_version"].as_str() != Some(version)
                    {
                        continue;
                    }
                }
                let Some(vector) = entry.metadata.get("embedding") else {
                    continue;
                };
                let vector: Vec<f64> = serde_json::from_value(vector.clone()).map_err(|_| {
                    poem_db::DatabaseError::InvalidInput(t(
                        "cli.memosPreferenceStorage.invalidStoredVector",
                    ))
                })?;
                let score = poem_memory::memos_reranker::cosine(&embedding, &vector)
                    .map_err(poem_db::DatabaseError::InvalidInput)?;
                results.push((entry, score));
            }
            results.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
            results.truncate(limit);
            Ok(results)
        },
        context.timeout,
    )
    .map_err(|_| invalid(t("cli.memosPreferenceStorage.searchFailed")))
}
pub struct CanonicalPreferenceTraceStore<'a> {
    pub context: &'a crate::CliContext,
    pub session: &'a poem_protocol::SessionId,
    pub recalled: &'a [MemoryEntry],
}
impl poem_memory::memos_preference_trace::PreferenceTraceStore
    for CanonicalPreferenceTraceStore<'_>
{
    fn commit_trace(
        &self,
        collection: &str,
        operations: &[PreferenceOperation],
    ) -> Result<(), SideQueryError> {
        commit_revisions(
            self.context,
            self.session,
            collection,
            self.recalled,
            operations,
        )
    }
}
/// Recalled entries must be captured before model processing to preserve expected revisions.
pub fn commit_revisions(
    context: &crate::CliContext,
    session: &poem_protocol::SessionId,
    collection: &str,
    recalled: &[MemoryEntry],
    operations: &[PreferenceOperation],
) -> Result<(), SideQueryError> {
    if !context.allow_write {
        return Err(invalid(t("cli.memosPreferenceStorage.writesDisabled")));
    }
    if !matches!(collection, "explicit_preference" | "implicit_preference") {
        return Err(invalid(t("cli.memosPreferenceStorage.collectionInvalid")));
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let mut changes = Vec::new();
    let mut inserts = Vec::new();
    let identity = configured_embedding_identity(context)?;
    for op in operations {
        let (id, content, mut patch) = match op {
            PreferenceOperation::Add(record) => {
                uuid::Uuid::parse_str(&record.id)
                    .map_err(|_| invalid(t("cli.memosPreferenceStorage.insertionIdInvalid")))?;
                if record.vector.is_empty() || record.vector.iter().any(|v| !v.is_finite()) {
                    return Err(invalid(t(
                        "cli.memosPreferenceStorage.insertionVectorInvalid",
                    )));
                }
                let mut entry = MemoryEntry::new(
                    session.clone(),
                    poem_db::MemoryScope::Session,
                    format!("preference:{}", record.id),
                    record.memory.clone(),
                )
                .with_ownership(
                    cube.clone(),
                    access.user_id.clone(),
                    access.agent_id.clone(),
                )
                .with_source("preference");
                entry.id = record.id.clone();
                entry.metadata = serde_json::Value::Object(record.payload.clone());
                entry.metadata["user_id"] = serde_json::json!(access.user_id);
                entry.metadata["session_id"] = session.as_str().into();
                entry.metadata["mem_cube_id"] = cube.clone().into();
                entry.metadata["preference_type"] = collection.into();
                entry.metadata["version"] = 1.into();
                entry.metadata["history"] = serde_json::json!([]);
                entry.metadata["status"] = "activated".into();
                entry.metadata["embedding"] = serde_json::json!(record.vector);
                entry.metadata["original_text"] = serde_json::json!(record.original_text);
                if let Some((model, version)) = &identity {
                    entry.metadata["embedding_model"] = model.clone().into();
                    entry.metadata["embedding_version"] = version.clone().into();
                    entry = entry.with_embedding(
                        model,
                        version,
                        u32::try_from(record.vector.len()).map_err(|_| {
                            invalid(t("cli.memosPreferenceStorage.dimensionOverflow"))
                        })?,
                        false,
                    );
                }
                inserts.push(entry);
                continue;
            }
            PreferenceOperation::Update(record) => {
                if record.vector.is_empty() || record.vector.iter().any(|v| !v.is_finite()) {
                    return Err(invalid(t(
                        "cli.memosPreferenceStorage.revisionVectorInvalid",
                    )));
                }
                let mut patch = serde_json::Value::Object(record.payload.clone());
                patch["embedding"] = serde_json::json!(record.vector);
                patch["original_text"] = serde_json::json!(record.original_text);
                if let Some((model, version)) = &identity {
                    patch["embedding_model"] = model.clone().into();
                    patch["embedding_version"] = version.clone().into();
                }
                (record.id.clone(), Some(record.memory.clone()), patch)
            }
            PreferenceOperation::Delete(id) => (id.clone(), None, serde_json::json!({})),
        };
        let matches: Vec<_> = recalled.iter().filter(|entry| entry.id == id).collect();
        if matches.len() != 1 {
            return Err(invalid(t(
                "cli.memosPreferenceStorage.revisionSnapshotNotUnique",
            )));
        }
        let old = matches[0];
        if !old.is_authorized_for(&access)
            || old.metadata["mem_cube_id"].as_str() != Some(&cube)
            || old.metadata["preference_type"].as_str() != Some(collection)
        {
            return Err(invalid(t(
                "cli.memosPreferenceStorage.snapshotAccessDenied",
            )));
        }
        for key in ["user_id", "session_id", "mem_cube_id", "preference_type"] {
            if let Some(value) = old.metadata.get(key) {
                patch[key] = value.clone();
            } else {
                patch.as_object_mut().unwrap().remove(key);
            }
        }
        changes.push((
            id,
            old.metadata["version"].as_u64().unwrap_or(1),
            content,
            patch,
        ));
    }
    if changes.is_empty() && inserts.is_empty() {
        return Ok(());
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let snapshots = recalled.to_vec();
    let session = session.clone();
    let workspace = context.workspace_root.clone();
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            if !store.memos_cube_access(&access, &cube).await? {
                return Err(poem_db::DatabaseError::InvalidInput(t(
                    "cli.memosPreferenceStorage.preferenceCubeAccessDenied",
                )));
            }
            store.ensure_session(&session, &workspace).await?;
            store
                .mutate_memory_batch_in_cube(
                    &access,
                    &inserts,
                    &changes,
                    Some(&snapshots),
                    Some(&cube),
                )
                .await
        },
        context.timeout,
    )
    .map_err(|_| invalid(t("cli.memosPreferenceStorage.transactionFailed")))
}
#[cfg(test)]
mod tests {
    use super::*;
    struct ExtractionModel;
    struct DedupModel;
    impl poem_memory::SideQueryProvider for DedupModel {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            if prompt.contains("\"retrieved_memories\"") || prompt.contains("exists") {
                Ok("{\"exists\":true}".into())
            } else {
                Ok("[{\"explicit_preference\":\"tea\",\"implicit_preference\":\"tea\",\"context_summary\":\"User likes tea\"}]".into())
            }
        }
    }
    #[test]
    fn preference_ingestion_dedup_skips_explicit_records() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.config.remove("userId");
        context.config.remove("accountId");
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("dedup-ingestion").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "tea",
            "User likes tea",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let conversations = vec![vec![
            serde_json::json!({"role":"user","content":"I like tea"}),
        ]];
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryPreferenceDedup".into(), serde_json::json!(true));
        let output = ingest_preferences(
            &context,
            &session,
            &conversations,
            "2026-10-12T12:00:00",
            2,
            &DedupModel,
            &|_| Ok(vec![1.0]),
        )
        .unwrap();
        assert!(output.extraction_failures.is_empty());
        assert!(output.storage_failures.is_empty());
        assert_eq!(output.duplicate_ids.len(), 1);
        assert_eq!(output.persisted_ids.len(), 1);
        assert!(
            search_preferences(&context, &session, "explicit_preference", &[1.0], 5)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            search_preferences(&context, &session, "implicit_preference", &[1.0], 5)
                .unwrap()
                .len(),
            1
        );
    }
    impl poem_memory::SideQueryProvider for ExtractionModel {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            Ok("[{\"explicit_preference\":\"tea\",\"implicit_preference\":\"tea\",\"context_summary\":\"User likes tea\"}]".into())
        }
    }
    #[test]
    fn preference_ingestion_extracts_and_persists_both_kinds() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.config.remove("userId");
        context.config.remove("accountId");
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("preference-ingestion").unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),serde_json::json!({"model":"embed-a","baseUrl":"https://example.test/v1","apiKey":"test-key"}));
        context.runtime_config.project.legacy_extra.insert("memoryVector".into(),serde_json::json!({"endpoint":"https://example.test","collection":"preferences","dimensions":0}));
        let conversations = vec![vec![
            serde_json::json!({"role":"user","content":"I like tea"}),
        ]];
        let info = serde_json::json!({"source_task":"pref-add","user_id":"spoofed"})
            .as_object()
            .unwrap()
            .clone();
        let user_context =
            serde_json::json!({"project_id":"project","session_id":"spoofed-session"})
                .as_object()
                .unwrap()
                .clone();
        let output = ingest_preferences_with_task_context(
            &context,
            &session,
            &conversations,
            "2026-10-12T12:00:00",
            2,
            &ExtractionModel,
            &|_| Ok(vec![1.0]),
            PreferenceIngestionOptions::default(),
            &info,
            &user_context,
        )
        .unwrap();
        assert_eq!(output.persisted_ids.len(), 2);
        assert!(output.extraction_failures.is_empty());
        assert!(output.storage_failures.is_empty());
        assert!(output.vector_sync_failure.is_some());
        assert!(output.change_log_failure.is_none());
        let task_id = output
            .change_log_task_id
            .clone()
            .expect("committed additions dispatch a durable task");
        context
            .runtime_config
            .project
            .legacy_extra
            .remove("memoryVector");
        assert_eq!(
            search_preferences(&context, &session, "explicit_preference", &[1.0], 5)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            search_preferences(&context, &session, "implicit_preference", &[1.0], 5)
                .unwrap()
                .len(),
            1
        );
        context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryEmbedding")
            .unwrap()["model"] = "embed-b".into();
        assert!(
            search_preferences(&context, &session, "explicit_preference", &[1.0], 5)
                .unwrap()
                .is_empty()
        );
        context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryEmbedding")
            .unwrap()["model"] = "embed-a".into();
        let path = crate::memory::persistent_memory_database_path(&context);
        let access = crate::memory::memory_access_context(&context, &session);
        crate::memory::run_memory_async(
            async move {
                use poem_db::MemoryStore;
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let records = store.list_memories_authorized(&access).await?;
                assert_eq!(records.len(), 2);
                for record in records {
                    assert_eq!(record.metadata["source_task"], "pref-add");
                    assert_eq!(record.metadata["project_id"], "project");
                    assert_eq!(record.metadata["user_id"], "root");
                    assert_eq!(record.metadata["session_id"], "preference-ingestion");
                }
                assert_eq!(
                    store
                        .business_task_status(
                            &access,
                            "root",
                            &task_id,
                            chrono::Utc::now().timestamp()
                        )
                        .await?
                        .unwrap()["status"],
                    "completed"
                );
                let events = store
                    .memory_events(&access, "root", &access.workspace_id, 0, 10)
                    .await?;
                assert_eq!(events.len(), 1);
                assert_eq!(
                    events[0].1["memcube_log_content"].as_array().unwrap().len(),
                    2
                );
                assert!(
                    store
                        .delete_memos_cube(&access, &access.workspace_id)
                        .await?
                );
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        assert!(
            ingest_preferences(
                &context,
                &session,
                &conversations,
                "2026-10-12T12:00:00",
                2,
                &ExtractionModel,
                &|_| Ok(vec![1.0])
            )
            .is_err()
        );
    }
    #[test]
    fn preference_trace_store_persists_add_update_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.config.remove("userId");
        context.config.remove("accountId");
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("preference-roundtrip").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "initialize",
            "initialize",
            "conversation",
            None,
            serde_json::json!({"mem_cube_id":cube}),
        )
        .unwrap();
        let embed = |_: &str| Ok(vec![1.0]);
        let text = CanonicalPreferenceTextRecall {
            context: &context,
            session: &session,
            embed: &embed,
        };
        use poem_memory::memos_preference_adder::PreferenceTextRecall;
        let access = crate::memory::memory_access_context(&context, &session);
        assert_eq!(
            text.search_text(
                "initialize",
                5,
                access.user_id.as_deref().unwrap(),
                session.as_str(),
                &cube
            )
            .unwrap()
            .len(),
            1
        );
        assert!(
            text.search_text("initialize", 5, "stranger", session.as_str(), &cube)
                .is_err()
        );
        let id = uuid::Uuid::new_v4().to_string();
        let make_record = |text: &str| poem_memory::memos_preference_adder::PreferenceRecord {
            id: id.clone(),
            memory: text.into(),
            original_text: Some(text.into()),
            vector: vec![1.0],
            payload:
                serde_json::json!({"preference":text,"user_id":"spoofed","mem_cube_id":"spoofed"})
                    .as_object()
                    .unwrap()
                    .clone(),
        };
        let load = || {
            let path = crate::memory::persistent_memory_database_path(&context);
            let access = crate::memory::memory_access_context(&context, &session);
            let id = id.clone();
            crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                    store.vector_job_memory(&access, &id).await
                },
                context.timeout,
            )
            .unwrap()
            .unwrap()
        };
        let store = CanonicalPreferenceTraceStore {
            context: &context,
            session: &session,
            recalled: &[],
        };
        let ids = poem_memory::memos_preference_trace::execute_trace(
            &store,
            "explicit_preference",
            &[PreferenceOperation::Add(make_record("tea"))],
        )
        .unwrap();
        assert_eq!(ids, vec![id.clone()]);
        let original = load();
        assert_eq!(original.value, "tea");
        assert_ne!(original.metadata["user_id"], "spoofed");
        let found =
            search_preferences(&context, &session, "explicit_preference", &[1.0], 5).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0.id, id);
        assert_eq!(found[0].1, 1.0);
        assert!(
            search_preferences(&context, &session, "implicit_preference", &[1.0], 5)
                .unwrap()
                .is_empty()
        );
        let search = CanonicalPreferenceSearch {
            context: &context,
            session: &session,
        };
        let results = poem_memory::memos_preference_retriever::retrieve(
            "tea",
            1,
            None,
            None,
            0.5,
            &search,
            &|_| Ok(vec![1.0]),
            None,
        )
        .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, id);
        let filter = serde_json::json!({"user_id":"spoofed"});
        assert!(
            poem_memory::memos_preference_retriever::retrieve(
                "tea",
                1,
                filter.as_object(),
                None,
                0.5,
                &search,
                &|_| Ok(vec![1.0]),
                None
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            matches_filter(
                &serde_json::json!({}),
                &serde_json::json!({"score":{"gt":0}}),
                0
            )
            .is_err()
        );
        let snapshots = vec![original];
        let store = CanonicalPreferenceTraceStore {
            context: &context,
            session: &session,
            recalled: &snapshots,
        };
        poem_memory::memos_preference_trace::execute_trace(
            &store,
            "explicit_preference",
            &[PreferenceOperation::Update(make_record("green tea"))],
        )
        .unwrap();
        assert!(
            poem_memory::memos_preference_trace::execute_trace(
                &store,
                "explicit_preference",
                &[PreferenceOperation::Delete(id.clone())]
            )
            .is_err()
        );
        let updated = load();
        assert_eq!(updated.value, "green tea");
        assert_eq!(updated.metadata["version"], 2);
        let snapshots = vec![updated];
        let store = CanonicalPreferenceTraceStore {
            context: &context,
            session: &session,
            recalled: &snapshots,
        };
        poem_memory::memos_preference_trace::execute_trace(
            &store,
            "explicit_preference",
            &[PreferenceOperation::Delete(id.clone())],
        )
        .unwrap();
        assert!(load().deleted_at.is_some());
        let path = crate::memory::persistent_memory_database_path(&context);
        let access = crate::memory::memory_access_context(&context, &session);
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let events = store.memory_events(&access, "root", &cube, 0, 10).await?;
                assert_eq!(
                    events.len(),
                    2,
                    "failed stale deletion must not emit an event"
                );
                assert_eq!(events[0].1["memcube_log_content"][0]["operation"], "UPDATE");
                assert_eq!(
                    events[0].1["memcube_log_content"][0]["original_content"],
                    "tea"
                );
                assert_eq!(
                    events[0].1["memcube_log_content"][0]["content"],
                    "green tea"
                );
                assert_eq!(events[1].1["memcube_log_content"][0]["operation"], "DELETE");
                assert_eq!(
                    events[1].1["memcube_log_content"][0]["original_content"],
                    "green tea"
                );
                assert!(events[1].1["memcube_log_content"][0]["content"].is_null());
                assert!(store.delete_memos_cube(&access, &cube).await?);
                assert!(
                    store
                        .mutate_memory_batch_in_cube(&access, &[], &[], None, Some(&cube))
                        .await
                        .is_err()
                );
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn preference_revision_adapter_rejects_disabled_writes_and_missing_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        let session = poem_protocol::SessionId::new("preference-storage").unwrap();
        context.allow_write = false;
        assert!(commit_revisions(&context, &session, "explicit_preference", &[], &[]).is_err());
        context.allow_write = true;
        assert!(commit_revisions(&context, &session, "unknown", &[], &[]).is_err());
        assert!(
            commit_revisions(
                &context,
                &session,
                "explicit_preference",
                &[],
                &[PreferenceOperation::Delete(
                    uuid::Uuid::new_v4().to_string()
                )]
            )
            .is_err()
        );
        assert!(commit_revisions(&context, &session, "explicit_preference", &[], &[]).is_ok());
    }
}
