//! ADD_AFTER integration for application-owned Cube writes.
use crate::{CliContext, CliError};
use poem_memory::memos_cube::MemoryType;
use poem_protocol::SessionId;
use serde_json::Value;
use std::collections::BTreeMap;

fn selected(value: Option<&String>, name: &str) -> bool {
    value.is_some_and(|value| value.split(',').any(|item| item.trim() == name))
}

pub fn enabled_with_environment(
    context: &CliContext,
    environment: &BTreeMap<String, String>,
) -> bool {
    // Upstream CommunityDreamPlugin is opt-in; explicit disabling wins over
    // either the native project configuration or the upstream plugin allowlist.
    if selected(environment.get("MEMOS_DISABLED_PLUGINS"), "dream") {
        return false;
    }
    context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryDream")
        .and_then(|config| config.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| selected(environment.get("MEMOS_ENABLED_PLUGINS"), "dream"))
}

pub fn enabled(context: &CliContext) -> bool {
    enabled_with_environment(context, &std::env::vars().collect())
}

/// Call only after a successful canonical Cube add/ingest, using the backend's
/// returned IDs and resolved Cube ID. This never runs a model inline. Pending
/// signals are consumed by the existing enabled Dream maintenance runtime.
pub fn record_committed_cube_add(
    context: &CliContext,
    session: &SessionId,
    cube: &str,
    memory_type: MemoryType,
    ids: &[String],
) -> Result<(), CliError> {
    if memory_type != MemoryType::Text || ids.is_empty() || !enabled(context) {
        return Ok(());
    }
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let access = crate::memory::memory_access_context(context, session);
    let user = access.user_id.clone().ok_or(CliError::PermissionDenied)?;
    let path = crate::memory::persistent_memory_database_path(context);
    let session = session.clone();
    let workspace = context.workspace_root.clone();
    let cube = cube.to_owned();
    let ids = ids.to_vec();
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.ensure_session(&session, &workspace).await?;
            store.ensure_memos_identity(&access).await?;
            // A trusted operator Cube can predate the local scheduler registry.
            // Existing inactive/revoked entries are never recreated or reactivated.
            if !store.memos_cube_is_registered(&access, &cube).await? {
                store.create_memos_cube(&access, &cube, &cube, None).await?;
            }
            store
                .record_dream_signals(&access, &user, &cube, &ids)
                .await
        },
        context.timeout,
    )
    .map_err(|error| CliError::Config {
        reason: poem_i18n::t_with_params(
            "cli.memosDreamSignals.persistFailed",
            &[("error", error.to_string().as_str())],
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dream_add_capture_is_opt_in_and_explicit_disable_wins() {
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        let mut environment = BTreeMap::new();
        assert!(!enabled_with_environment(&context, &environment));
        environment.insert("MEMOS_ENABLED_PLUGINS".into(), " other, dream ".into());
        assert!(enabled_with_environment(&context, &environment));
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryDream".into(), serde_json::json!({"enabled":false}));
        assert!(!enabled_with_environment(&context, &environment));
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryDream".into(), serde_json::json!({"enabled":true}));
        assert!(enabled_with_environment(&context, &environment));
        environment.insert("MEMOS_DISABLED_PLUGINS".into(), "dream".into());
        assert!(!enabled_with_environment(&context, &environment));
    }
}
