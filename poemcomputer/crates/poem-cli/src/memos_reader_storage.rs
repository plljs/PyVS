//! Authorized canonical enhanced-memory transaction, shared by both frontends.
use crate::{CliContext, CliError};
use poem_db::MemoryEntry;
use poem_i18n::t;
use poem_memory::memos_mem_read::ReadPersistencePlan;
fn invalid(reason: &str) -> CliError {
    CliError::Config {
        reason: reason.into(),
    }
}
/// Apply canonical mutations, raw-file graph edges and organize followup atomically.
pub fn commit_read_plan(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    plan: &ReadPersistencePlan,
    snapshots: &[MemoryEntry],
) -> Result<(), CliError> {
    commit_read_plan_with_identities(context, session, plan, snapshots, &Default::default())
}
/// Identities originate in the trusted embedding executor, not model metadata.
pub(crate) fn commit_read_plan_with_identities(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    plan: &ReadPersistencePlan,
    snapshots: &[MemoryEntry],
    identities: &std::collections::HashMap<String, (String, String)>,
) -> Result<(), CliError> {
    commit_read_plan_with_publications(context, session, plan, snapshots, identities, None)
}
pub(crate) fn commit_read_plan_with_publications(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    plan: &ReadPersistencePlan,
    snapshots: &[MemoryEntry],
    identities: &std::collections::HashMap<String, (String, String)>,
    publications: Option<crate::memos_multimodal_pipeline::PublicationBatch>,
) -> Result<(), CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if crate::memory::memory_mode(context)? != "memos" {
        return Err(invalid(&t("cli.memosReaderStorage.storageNeedsMemos")));
    }
    let mut ordered_raw_files = plan.raw_files.clone();
    poem_memory::memos_mem_read::relate_rawfile_memories(&mut ordered_raw_files)
        .map_err(|reason| invalid(&reason))?;
    for (actual, expected) in plan.raw_files.iter().zip(&ordered_raw_files) {
        for field in ["following_id", "preceding_id"] {
            if actual.metadata[field] != expected.metadata[field] {
                return Err(invalid(&t("cli.memosReaderStorage.rawFileAdjacency")));
            }
        }
    }
    if plan.edges
        != poem_memory::memos_mem_read::rawfile_edges(&plan.raw_files, &plan.enhanced)
            .map_err(|reason| invalid(&reason))?
    {
        return Err(invalid(&t("cli.memosReaderStorage.graphDiffers")));
    }
    if (!plan.enhanced.is_empty() || !plan.raw_files.is_empty()) && plan.source_versions.is_empty()
    {
        return Err(invalid(&t("cli.memosReaderStorage.insertionsNeedFences")));
    }
    if plan
        .source_versions
        .iter()
        .any(|(id, _)| !plan.delete_ids.contains(id))
    {
        return Err(invalid(&t("cli.memosReaderStorage.sourceFenceNotAtomic")));
    }
    if plan.replacement_ids.iter().any(|id| {
        !plan.enhanced.iter().any(|item| {
            item.id == *id
                && matches!(
                    item.metadata["memory_type"].as_str(),
                    Some("UserMemory" | "LongTermMemory")
                )
        })
    }) {
        return Err(invalid(&t("cli.memosReaderStorage.replacementNotEnhanced")));
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    plan.task.validate().map_err(|reason| invalid(&reason))?;
    if plan.task.label != "mem_read"
        || plan.task.session_id != session.as_str()
        || plan.task.mem_cube_id != cube
        || access.user_id.as_deref() != Some(plan.task.user_id.as_str())
    {
        return Err(CliError::PermissionDenied);
    }
    let trigger = plan
        .task
        .info
        .as_ref()
        .and_then(|info| info.get("trigger_source"));
    let trigger = match trigger {
        None => "Messages",
        Some(serde_json::Value::String(value)) => value.as_str(),
        _ => return Err(invalid(&t("cli.memosReaderStorage.triggerNotString"))),
    };
    let log_context = poem_db::sqlite_async::MutationLogContext {
        task_id: plan.task.task_id.clone(),
        trigger_source: trigger.into(),
    };
    let mut tasks = Vec::new();
    if let Some(task) = &plan.organize {
        task.validate().map_err(|reason| invalid(&reason))?;
        if task.label != "mem_organize"
            || task.session_id != session.as_str()
            || task.mem_cube_id != cube
            || access.user_id.as_deref() != Some(task.user_id.as_str())
        {
            return Err(CliError::PermissionDenied);
        }
        let ids: Vec<String> = serde_json::from_str(&task.content)
            .map_err(|_| invalid(&t("cli.memosReaderStorage.invalidFollowupIds")))?;
        if ids
            != plan
                .enhanced
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>()
        {
            return Err(invalid(&t("cli.memosReaderStorage.followupIdsDiffer")));
        }
        tasks.push(
            serde_json::to_value(task)
                .map_err(|_| invalid(&t("cli.memosReaderStorage.followupSerializeFailed")))?,
        );
    }
    let snapshot = |id: &str| -> Result<&MemoryEntry, CliError> {
        let matches = snapshots
            .iter()
            .filter(|entry| entry.id == id)
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err(invalid(&t("cli.memosReaderStorage.needUniqueSnapshot")));
        }
        let entry = matches[0];
        if !entry.is_authorized_for(&access)
            || entry.metadata["mem_cube_id"].as_str() != Some(&cube)
            || entry.deleted_at.is_some()
        {
            return Err(CliError::PermissionDenied);
        }
        Ok(entry)
    };
    for (id, version) in &plan.source_versions {
        if snapshot(id)?.metadata["version"].as_u64() != Some(*version) {
            return Err(invalid(&t("cli.memosReaderStorage.sourceRevisionMismatch")));
        }
    }
    let mut changes = Vec::new();
    let mut changed = std::collections::BTreeSet::new();
    for id in &plan.delete_ids {
        if !changed.insert(id.clone()) {
            return Err(invalid(&t("cli.memosReaderStorage.duplicateDeletion")));
        }
        let old = snapshot(id)?;
        let mut patch = serde_json::json!({});
        if plan.soft_delete {
            patch["replaced_by"] = serde_json::json!(plan.replacement_ids);
        }
        changes.push((
            id.clone(),
            old.metadata["version"]
                .as_u64()
                .ok_or_else(|| invalid(&t("cli.memosReaderStorage.targetRevisionMissing")))?,
            None,
            patch,
        ));
    }
    for id in &plan.archive_ids {
        if changed.contains(id) {
            continue;
        }
        let old = snapshot(id)?;
        changes.push((
            id.clone(),
            old.metadata["version"]
                .as_u64()
                .ok_or_else(|| invalid(&t("cli.memosReaderStorage.archiveRevisionMissing")))?,
            Some(old.value.clone()),
            serde_json::json!({"status":"archived"}),
        ));
    }
    let identity = crate::memory::embedding_config(context)?
        .map(|config| {
            crate::memory::embedding_client(context, &config)
                .map(|(_, version)| (config.model, version))
        })
        .transpose()?;
    let prepared =
        poem_memory::memos_tree_add::prepare_batch_add(&plan.enhanced, chrono::Utc::now())
            .map_err(|reason| invalid(&reason))?;
    if let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryScheduler")
        .filter(|value| !value.is_null())
    {
        let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
            .map_err(|reason| invalid(&reason))?;
        if settings.enabled && settings.graph_resolution && !prepared.graph_nodes.is_empty() {
            let mut task = plan.task.clone();
            task.label = "graph_add".into();
            // Deterministic task ID ties the outbox to the reader operation and
            // rejects conflicting retries rather than silently replacing work.
            task.item_id = format!("{}:graph_add", plan.task.item_id);
            task.content = serde_json::to_string(&prepared.added_ids)
                .map_err(|_| invalid(&t("cli.memosReaderStorage.graphAddSerializeFailed")))?;
            task.validate().map_err(|reason| invalid(&reason))?;
            tasks.push(serde_json::to_value(task).map_err(|_| {
                invalid(&t("cli.memosReaderStorage.graphAddFollowupSerializeFailed"))
            })?);
        }
    }
    // Reader outputs are replacement nodes. Never clean up sources after an
    // upstream batch type filter silently discarded their replacements.
    if !prepared.skipped_working_ids.is_empty() {
        return Err(invalid(&t("cli.memosReaderStorage.notGraphMemoryType")));
    }
    let mut inserts = Vec::new();
    for item in prepared.graph_nodes.iter().chain(&plan.raw_files) {
        if changed.contains(&item.id) || plan.archive_ids.contains(&item.id) {
            return Err(invalid(&t("cli.memosReaderStorage.outputConflictsTarget")));
        }
        let mut entry = MemoryEntry::new(
            session.clone(),
            poem_db::MemoryScope::Project,
            format!("reader:{}", item.id),
            item.memory.clone(),
        )
        .with_ownership(
            cube.clone(),
            access.user_id.clone(),
            access.agent_id.clone(),
        )
        .with_source("mem_read");
        entry.id = item.id.clone();
        entry.metadata = item.metadata.clone();
        if !entry.metadata.is_object() {
            return Err(invalid(&t("cli.memosReaderStorage.metadataNotObject")));
        }
        entry.metadata["user_id"] = serde_json::json!(access.user_id);
        entry.metadata["session_id"] = serde_json::json!(session.as_str());
        entry.metadata["mem_cube_id"] = serde_json::json!(cube);
        entry.metadata["version"] = serde_json::json!(1);
        entry.metadata["history"] = serde_json::json!([]);
        if entry.metadata["embedding"].is_null() {
            entry
                .metadata
                .as_object_mut()
                .unwrap()
                .remove("embedding_model");
            entry
                .metadata
                .as_object_mut()
                .unwrap()
                .remove("embedding_version");
        } else if let Some((model, version)) = identities.get(&item.id).or(identity.as_ref()) {
            if model.trim().is_empty() || version.trim().is_empty() {
                return Err(invalid(&t(
                    "cli.memosReaderStorage.invalidExecutorIdentity",
                )));
            }
            let vector: Vec<f64> = serde_json::from_value(entry.metadata["embedding"].clone())
                .map_err(|_| invalid(&t("cli.memosReaderStorage.embeddingMissing")))?;
            if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
                return Err(invalid(&t("cli.memosReaderStorage.invalidEmbedding")));
            }
            let dimension = u32::try_from(vector.len())
                .map_err(|_| invalid(&t("cli.memosReaderStorage.dimensionOverflow")))?;
            entry.metadata["embedding_model"] = serde_json::json!(model);
            entry.metadata["embedding_version"] = serde_json::json!(version);
            entry = entry.with_embedding(model, version, dimension, false);
        }
        entry
            .metadata
            .as_object_mut()
            .unwrap()
            .remove("embedding_identity");
        inserts.push(entry);
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let session = session.clone();
    let workspace = context.workspace_root.clone();
    let snapshots = snapshots.to_vec();
    let edges = plan.edges.clone();
    // After submission, timeout/commit errors may have an unknown outcome.
    // Keep objects until a durable receipt/reference reconciliation can prove
    // they are unreferenced. Preflight errors above still compensate on drop.
    if let Some(publications) = publications {
        publications.handoff();
    }
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store
                .mutate_memory_batch_with_graph_context(
                    &access,
                    &inserts,
                    &changes,
                    Some(&snapshots),
                    Some(&cube),
                    &tasks,
                    &edges,
                    true,
                    Some(&log_context),
                )
                .await
        },
        context.timeout,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_ownership_compensates_preflight_and_retains_submitted_files() {
        let (dir, mut context, session, original) = fixture();
        let plan = plan(&original);
        let path = dir.path().join("new-skill.zip");
        let publication = || {
            std::fs::write(&path, b"new archive").unwrap();
            let owned = path.clone();
            let batch = crate::memos_multimodal_pipeline::PublicationBatch::default();
            batch.register(move || std::fs::remove_file(owned).map_err(|e| e.to_string()));
            batch
        };
        context.allow_write = false;
        let batch = publication();
        assert!(
            commit_read_plan_with_publications(
                &context,
                &session,
                &plan,
                std::slice::from_ref(&original),
                &Default::default(),
                Some(batch)
            )
            .is_err()
        );
        assert!(!path.exists());
        context.allow_write = true;
        let batch = publication();
        commit_read_plan_with_publications(
            &context,
            &session,
            &plan,
            &[original],
            &Default::default(),
            Some(batch),
        )
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new archive");
    }
    fn fixture() -> (
        tempfile::TempDir,
        CliContext,
        poem_protocol::SessionId,
        MemoryEntry,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("reader-storage").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let original = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "raw",
            "raw text",
            "test",
            None,
            serde_json::json!({"version":1,"mem_cube_id":cube}),
        )
        .unwrap();
        (dir, context, session, original)
    }
    fn plan(original: &MemoryEntry) -> ReadPersistencePlan {
        let mut raw = poem_memory::memos::TextualMemoryItem::new(&original.value);
        raw.id = original.id.clone();
        raw.metadata = original.metadata.clone();
        let task=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":original.workspace_id,"session_id":original.thread_id.as_str(),"label":"mem_read","task_id":"reader-business","info":{"trigger_source":"Document"},"content":serde_json::to_string(&vec![original.id.clone()]).unwrap()})).unwrap();
        let mut enhanced = poem_memory::memos::TextualMemoryItem::new("enhanced text");
        enhanced.metadata["memory_type"] = "LongTermMemory".into();
        poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &[raw],
            vec![vec![enhanced]],
            false,
            true,
            true,
        )
        .unwrap()
    }
    #[test]
    fn executor_identity_overrides_model_metadata_in_canonical_columns() {
        let (_dir, context, session, original) = fixture();
        let mut plan = plan(&original);
        plan.enhanced[0].metadata["embedding"] = serde_json::json!([1., 0.]);
        plan.enhanced[0].metadata["embedding_identity"] =
            serde_json::json!({"model":"spoof","version":"spoof"});
        let identities = std::collections::HashMap::from([(
            plan.enhanced[0].id.clone(),
            ("backup-model".into(), "actual-endpoint-v1".into()),
        )]);
        commit_read_plan_with_identities(&context, &session, &plan, &[original], &identities)
            .unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records[0].embedding_model.as_deref(), Some("backup-model"));
        assert_eq!(
            records[0].embedding_version.as_deref(),
            Some("actual-endpoint-v1")
        );
        assert_eq!(records[0].embedding_dimension, Some(2));
        assert!(records[0].metadata.get("embedding_identity").is_none());
    }
    #[test]
    fn unembedded_reader_output_does_not_inherit_configured_vector_identity() {
        let (_dir, context, session, original) = fixture();
        let mut plan = plan(&original);
        plan.enhanced[0].metadata["embedding"] = serde_json::Value::Null;
        plan.enhanced[0].metadata["embedding_model"] = "invented".into();
        plan.enhanced[0].metadata["embedding_version"] = "invented".into();
        commit_read_plan(&context, &session, &plan, &[original]).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert!(records[0].embedding_model.is_none());
        assert!(records[0].embedding_dimension.is_none());
        assert!(records[0].metadata.get("embedding_model").is_none());
        assert!(records[0].metadata.get("embedding_version").is_none());
    }
    #[test]
    fn raw_file_adjacency_rejects_cross_document_links_even_with_matching_edges() {
        let (_dir, context, session, original) = fixture();
        let mut plan = plan(&original);
        let raw = |document: &str, index: u64| {
            let mut item =
                poem_memory::memos::TextualMemoryItem::new(format!("{document} {index}"));
            item.metadata = serde_json::json!({"memory_type":"RawFileMemory","sources":[{"type":"file","doc_path":document,"chunk_index":index}],"summary_ids":[plan.enhanced[0].id]});
            item
        };
        let first = raw("first.md", 0);
        let next = raw("first.md", 1);
        let other = raw("other.md", 0);
        let first_id = first.id.clone();
        let next_id = next.id.clone();
        let other_id = other.id.clone();
        plan.raw_files = vec![next, other, first];
        poem_memory::memos_mem_read::relate_rawfile_memories(&mut plan.raw_files).unwrap();
        plan.raw_files[2].metadata["following_id"] = serde_json::json!(other_id);
        plan.edges =
            poem_memory::memos_mem_read::rawfile_edges(&plan.raw_files, &plan.enhanced).unwrap();
        let error = commit_read_plan(&context, &session, &plan, std::slice::from_ref(&original))
            .unwrap_err();
        assert!(error.to_string().contains("document chunk order"));
        assert_eq!(
            crate::memory::list_persistent_memories(&context, &session).unwrap()[0].id,
            original.id
        );
        poem_memory::memos_mem_read::relate_rawfile_memories(&mut plan.raw_files).unwrap();
        plan.edges =
            poem_memory::memos_mem_read::rawfile_edges(&plan.raw_files, &plan.enhanced).unwrap();
        commit_read_plan(&context, &session, &plan, &[original]).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(
            records
                .iter()
                .find(|item| item.id == first_id)
                .unwrap()
                .metadata["following_id"],
            next_id
        );
        assert!(
            records
                .iter()
                .find(|item| item.id == other_id)
                .unwrap()
                .metadata["following_id"]
                .is_null()
        );
    }
    #[test]
    fn reader_graph_add_outbox_is_atomic_and_preserves_original_identity() {
        for conflict in [false, true] {
            let (_dir, mut context, session, original) = fixture();
            context.runtime_config.project.legacy_extra.insert(
                "memoryScheduler".into(),
                serde_json::json!({"enabled":true,"graph_resolution":true}),
            );
            let plan = plan(&original);
            let id = format!("{}:graph_add", plan.task.item_id);
            if conflict {
                let mut task = plan.task.clone();
                task.item_id = id.clone();
                task.label = "graph_add".into();
                task.content = "[]".into();
                crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
                    context.clone(),
                    session.clone(),
                )
                .enqueue(&task)
                .unwrap();
            }
            let result =
                commit_read_plan(&context, &session, &plan, std::slice::from_ref(&original));
            let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
            if conflict {
                assert!(result.is_err());
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].id, original.id);
            } else {
                result.unwrap();
                assert_eq!(records[0].id, plan.enhanced[0].id);
                let path = crate::memory::persistent_memory_database_path(&context);
                let access = crate::memory::memory_access_context(&context, &session);
                crate::memory::run_memory_async(
                    async move {
                        let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                        let status = store
                            .task_status(&access, "root", &id, chrono::Utc::now().timestamp())
                            .await?
                            .unwrap();
                        assert_eq!(status["task_type"], "graph_add");
                        assert_eq!(status["status"], "waiting");
                        assert_eq!(status["business_task_id"], "reader-business");
                        Ok(())
                    },
                    context.timeout,
                )
                .unwrap();
            }
        }
    }
    #[test]
    fn reader_storage_commits_insert_and_versioned_cleanup_together() {
        let (_dir, context, session, original) = fixture();
        let plan = plan(&original);
        let followup = plan.organize.as_ref().unwrap().clone();
        let new_id = plan.enhanced[0].id.clone();
        commit_read_plan(&context, &session, &plan, &[original.clone()]).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, new_id);
        assert_eq!(records[0].metadata["session_id"], session.as_str());
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                use poem_db::MemoryStore;
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let deleted = store
                    .export_memories(&access)
                    .await?
                    .entries
                    .into_iter()
                    .find(|entry| entry.id == original.id)
                    .unwrap();
                assert!(deleted.deleted_at.is_some());
                assert_eq!(deleted.metadata["replaced_by"], serde_json::json!([new_id]));
                let status = store
                    .task_status(
                        &access,
                        "root",
                        &followup.item_id,
                        chrono::Utc::now().timestamp(),
                    )
                    .await?
                    .unwrap();
                assert_eq!(status["status"], "waiting");
                let tasks = store
                    .claim_scheduler_tasks_for_labels(
                        &access,
                        "root",
                        &access.workspace_id,
                        "test",
                        chrono::Utc::now().timestamp(),
                        30,
                        10,
                        Some(&["mem_organize".into()]),
                    )
                    .await?;
                assert_eq!(tasks, vec![serde_json::to_value(followup).unwrap()]);
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn reader_storage_stale_snapshot_rolls_back_new_inserts() {
        let (_dir, context, session, original) = fixture();
        let plan = plan(&original);
        let path = crate::memory::persistent_memory_database_path(&context);
        let access = crate::memory::memory_access_context(&context, &session);
        let id = original.id.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store
                    .revise_memory_batch(
                        &access,
                        &[(
                            id,
                            1,
                            Some("concurrent update".into()),
                            serde_json::json!({}),
                        )],
                    )
                    .await
            },
            context.timeout,
        )
        .unwrap();
        assert!(commit_read_plan(&context, &session, &plan, &[original]).is_err());
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "concurrent update");
    }
    #[test]
    fn reader_storage_applies_tree_batch_metadata_and_rejects_filtered_replacements() {
        let (_dir, context, session, original) = fixture();
        let mut rejected = plan(&original);
        rejected.enhanced[0].metadata["memory_type"] = "WorkingMemory".into();
        rejected.replacement_ids.clear();
        assert!(commit_read_plan(&context, &session, &rejected, &[original.clone()]).is_err());
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, original.id);
        let mut accepted = plan(&original);
        let id = accepted.enhanced[0].id.clone();
        accepted.enhanced[0].metadata["tags"] = serde_json::json!(["mode:fast"]);
        accepted.enhanced[0].metadata["background"] = "raw provenance".into();
        accepted.enhanced[0].metadata["working_binding"] = "spoof".into();
        commit_read_plan(&context, &session, &accepted, &[original]).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, id);
        assert_eq!(records[0].metadata["working_binding"], id);
        assert_eq!(records[0].metadata["is_fast"], true);
        assert_eq!(
            records[0].metadata["background"],
            format!("raw provenance || [working_binding:{id}] direct built from raw inputs")
        );
        assert!(
            chrono::DateTime::parse_from_rfc3339(
                records[0].metadata["updated_at"].as_str().unwrap()
            )
            .is_ok()
        );
    }
    #[test]
    fn reader_followup_conflict_rolls_back_memory_mutations() {
        let (_dir, context, session, original) = fixture();
        let plan = plan(&original);
        let mut conflicting = plan.organize.as_ref().unwrap().clone();
        conflicting.content = "[]".into();
        let path = crate::memory::persistent_memory_database_path(&context);
        let access = crate::memory::memory_access_context(&context, &session);
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store
                    .enqueue_scheduler_task(&access, &serde_json::to_value(conflicting).unwrap())
                    .await
            },
            context.timeout,
        )
        .unwrap();
        let before =
            crate::memos_scheduler_runtime::read_web_log_messages(&context, &session, 0, 100)
                .unwrap();
        assert!(commit_read_plan(&context, &session, &plan, &[original.clone()]).is_err());
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, original.id);
        assert_eq!(records[0].metadata["version"], 1);
        assert_eq!(
            crate::memos_scheduler_runtime::read_web_log_messages(&context, &session, 0, 100)
                .unwrap(),
            before
        );
    }
    #[test]
    fn reader_storage_commits_raw_nodes_and_material_summary_edges() {
        let (_dir, context, session, original) = fixture();
        let mut plan = plan(&original);
        let summary = plan.enhanced[0].id.clone();
        let mut raw = poem_memory::memos::TextualMemoryItem::new("raw file chunk");
        raw.metadata["memory_type"] = "RawFileMemory".into();
        raw.metadata["summary_ids"] = serde_json::json!([summary]);
        let raw_id = raw.id.clone();
        plan.raw_files.push(raw);
        plan.edges =
            poem_memory::memos_mem_read::rawfile_edges(&plan.raw_files, &plan.enhanced).unwrap();
        commit_read_plan(&context, &session, &plan, &[original]).unwrap();
        let logs =
            crate::memos_scheduler_runtime::read_web_log_messages(&context, &session, 0, 100)
                .unwrap();
        let event = &logs.last().unwrap().1;
        assert_eq!(event["memory_len"], 3);
        assert_eq!(event["task_id"], "reader-business");
        assert!(
            event["memcube_log_content"]
                .as_array()
                .unwrap()
                .iter()
                .all(|change| change["trigger_source"] == "Document")
        );
        let changes = event["memcube_log_content"].as_array().unwrap();
        assert_eq!(
            changes
                .iter()
                .filter(|change| change["operation"] == "ADD")
                .count(),
            2
        );
        assert_eq!(
            changes
                .iter()
                .filter(|change| change["operation"] == "DELETE")
                .count(),
            1
        );
        let path = crate::memory::persistent_memory_database_path(&context);
        let access = crate::memory::memory_access_context(&context, &session);
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                assert_eq!(
                    store
                        .memory_neighbors(
                            &access,
                            &summary,
                            "MATERIAL",
                            poem_db::memory_graph::Direction::Outgoing
                        )
                        .await?,
                    vec![raw_id.clone()]
                );
                assert_eq!(
                    store
                        .memory_neighbors(
                            &access,
                            &raw_id,
                            "SUMMARY",
                            poem_db::memory_graph::Direction::Outgoing
                        )
                        .await?,
                    vec![summary]
                );
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn reader_storage_rejects_foreign_task_and_invalid_log_context_before_writes() {
        let (_dir, context, session, original) = fixture();
        let mut plan = plan(&original);
        plan.task.user_id = "foreign".into();
        assert!(matches!(
            commit_read_plan(&context, &session, &plan, &[original.clone()]),
            Err(CliError::PermissionDenied)
        ));
        plan.task.user_id = "root".into();
        plan.task
            .info
            .as_mut()
            .unwrap()
            .insert("trigger_source".into(), serde_json::json!([]));
        assert!(commit_read_plan(&context, &session, &plan, &[original.clone()]).is_err());
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, original.id);
        assert_eq!(records[0].metadata["version"], 1);
    }
}
