//! Shared CLI/GUI canonical storage adapter for graph optimizer plans.
use crate::{CliContext, CliError};
use poem_db::MemoryEntry;
use poem_i18n::t;
use poem_memory::memos_structure::StructurePlan;

pub fn commit_structure_plan(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    plan: &StructurePlan,
    snapshots: &[MemoryEntry],
    log_context: Option<&poem_db::sqlite_async::MutationLogContext>,
) -> Result<(), CliError> {
    let invalid = |reason: String| CliError::Config { reason };
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if crate::memory::memory_mode(context)? != "memos" {
        return Err(invalid(t("cli.memosStructureStorage.requiresMemosMode")));
    }
    if plan.parents.is_empty() {
        return if plan.parent_edges.is_empty() {
            Ok(())
        } else {
            Err(invalid(t("cli.memosStructureStorage.edgesWithoutParents")))
        };
    }
    if snapshots.is_empty() {
        return Err(invalid(t("cli.memosStructureStorage.snapshotsMissing")));
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    if snapshots.iter().any(|source| {
        !source.is_authorized_for(&access) || source.metadata["mem_cube_id"].as_str() != Some(&cube)
    }) {
        return Err(CliError::PermissionDenied);
    }
    let identity = crate::memory::embedding_config(context)?
        .map(|config| {
            crate::memory::embedding_client(context, &config)
                .map(|(_, version)| (config.model, version))
        })
        .transpose()?;
    let mut parents = Vec::new();
    for item in &plan.parents {
        if item.metadata["user_id"].as_str() != access.user_id.as_deref()
            || item.metadata["mem_cube_id"].as_str() != Some(&cube)
        {
            return Err(CliError::PermissionDenied);
        }
        let mut entry = MemoryEntry::new(
            session.clone(),
            snapshots[0].scope,
            format!("structure:{}", item.id),
            item.memory.clone(),
        )
        .with_ownership(
            cube.clone(),
            access.user_id.clone(),
            access.agent_id.clone(),
        )
        .with_source("mem_organize");
        entry.id = item.id.clone();
        entry.metadata = item.metadata.clone();
        entry.metadata["session_id"] = serde_json::json!(session.as_str());
        if let Some((model, version)) = &identity {
            let vector: Vec<f64> = serde_json::from_value(entry.metadata["embedding"].clone())
                .map_err(|_| invalid(t("cli.memosStructureStorage.embeddingMissing")))?;
            let dimension = u32::try_from(vector.len())
                .map_err(|_| invalid(t("cli.memosStructureStorage.embeddingDimensionOverflow")))?;
            entry.metadata["embedding_model"] = serde_json::json!(model);
            entry.metadata["embedding_version"] = serde_json::json!(version);
            entry = entry.with_embedding(model, version, dimension, false);
        }
        parents.push(entry);
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let workspace = context.workspace_root.clone();
    let session = session.clone();
    let snapshots = snapshots.to_vec();
    let edges = plan.parent_edges.clone();
    let log_context = log_context.map(|c| poem_db::sqlite_async::MutationLogContext {
        task_id: c.task_id.clone(),
        trigger_source: c.trigger_source.clone(),
    });
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store
                .commit_structure_nodes(
                    &access,
                    &parents,
                    &snapshots,
                    &cube,
                    &edges,
                    log_context.as_ref(),
                )
                .await
        },
        context.timeout,
    )
}
