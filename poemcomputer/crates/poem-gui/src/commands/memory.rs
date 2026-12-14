use crate::GuiState;
use crate::commands::config::cli_context_for_app_config;
use poem_cli::memory::{
    MemoryExportBundle, MemoryImportPolicy, PersistentMemoryEntry, PersistentMemoryScope,
};
use poem_protocol::SessionId;
use tauri::State;

fn owned_state(state: &GuiState) -> GuiState {
    GuiState {
        cron: state.cron.clone(),
        runtime: state.runtime.clone(),
        app_handle: state.app_handle.clone(),
        agent_bridge: state.agent_bridge.clone(),
    }
}

/// Capture the requesting session before queueing blocking storage work. A tab
/// switch must not move an in-flight read/import into another workspace.
async fn memory_worker<T: Send + 'static>(
    state: &GuiState,
    session_id: Option<String>,
    working_directory: Option<String>,
    action: impl FnOnce(poem_cli::CliContext, SessionId) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let session = session_id
        .as_deref()
        .map_or_else(
            || state.runtime.session_handler.get_current_session(),
            |id| state.runtime.session_handler.get_session(id),
        )
        .ok_or_else(|| "memory operation requires an active GUI session".to_string())?;
    let workspace = session
        .working_directory
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| state.runtime.working_directory());
    if let Some(expected) = working_directory {
        let expected = std::fs::canonicalize(expected).map_err(|error| error.to_string())?;
        let actual = std::fs::canonicalize(&workspace).map_err(|error| error.to_string())?;
        if expected != actual {
            return Err("memory workspace changed; reload before retrying".into());
        }
    }
    let state = owned_state(state);
    tauri::async_runtime::spawn_blocking(move || {
        if state
            .runtime
            .session_handler
            .get_session(&session.id)
            .is_none()
        {
            return Err(poem_i18n::t("gui.text.10054423c952").into());
        }
        let context = poem_gui_core::query::load_cli_context_for_gui_workspace(&workspace)
            .map_err(|error| error.to_string())?;
        let session_id = SessionId::new(session.id).map_err(|error| error.to_string())?;
        // Canonical CRUD uses local durable storage and does not need Redis,
        // graph services, or connection probes to complete.
        action(context, session_id)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn list_memory_events(
    state: State<'_, GuiState>,
    after: Option<i64>,
    limit: Option<u32>,
    session_id: Option<String>,
    working_directory: Option<String>,
) -> Result<Vec<(i64, serde_json::Value)>, String> {
    memory_worker(
        &state,
        session_id,
        working_directory,
        move |context, session| {
            poem_cli::memos_scheduler_runtime::read_web_log_messages(
                &context,
                &session,
                after.unwrap_or(0),
                limit.unwrap_or(100),
            )
            .map_err(|error| error.to_string())
        },
    )
    .await
}

#[tauri::command]
pub async fn list_memories(
    state: State<'_, GuiState>,
    session_id: Option<String>,
    working_directory: Option<String>,
) -> Result<Vec<PersistentMemoryEntry>, String> {
    memory_worker(&state, session_id, working_directory, |context, session| {
        poem_cli::memory::list_persistent_memories(&context, &session)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn put_memory(
    state: State<'_, GuiState>,
    session_id: Option<String>,
    working_directory: Option<String>,
    key: String,
    value: String,
    scope: Option<String>,
    ttl_seconds: Option<u64>,
) -> Result<PersistentMemoryEntry, String> {
    let scope = match scope.as_deref().unwrap_or("workspace") {
        "session" => PersistentMemoryScope::Session,
        "user" => PersistentMemoryScope::User,
        "agent" => PersistentMemoryScope::Agent,
        "workspace" => PersistentMemoryScope::Workspace,
        value => return Err(format!("unsupported memory scope: {value}")),
    };
    memory_worker(
        &state,
        session_id,
        working_directory,
        move |context, session| {
            poem_cli::memory::save_persistent_memory(
                &context,
                &session,
                scope,
                key,
                value,
                "gui",
                ttl_seconds.map(std::time::Duration::from_secs),
            )
            .map_err(|error| error.to_string())
        },
    )
    .await
}

#[tauri::command]
pub async fn delete_memory(
    state: State<'_, GuiState>,
    session_id: Option<String>,
    working_directory: Option<String>,
    entry_id: Option<String>,
    key: String,
    reason: String,
) -> Result<bool, String> {
    memory_worker(
        &state,
        session_id,
        working_directory,
        move |context, session| {
            let result = if let Some(id) = entry_id {
                poem_cli::memory::delete_persistent_memory_entry(&context, &session, &id, &reason)
            } else {
                poem_cli::memory::delete_persistent_memory(&context, &session, &key, &reason)
            };
            result.map_err(|error| error.to_string())
        },
    )
    .await
}

#[tauri::command]
pub async fn export_memories(
    state: State<'_, GuiState>,
    session_id: Option<String>,
    working_directory: Option<String>,
) -> Result<MemoryExportBundle, String> {
    memory_worker(&state, session_id, working_directory, |context, session| {
        poem_cli::memory::export_persistent_memories(&context, &session)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn import_memories(
    state: State<'_, GuiState>,
    session_id: Option<String>,
    working_directory: Option<String>,
    bundle: MemoryExportBundle,
    policy: String,
) -> Result<u64, String> {
    let policy = match policy.as_str() {
        "same_workspace_only" => MemoryImportPolicy::SameWorkspaceOnly,
        "remap_to_current_workspace" => MemoryImportPolicy::RemapToCurrentWorkspace,
        "preserve_source_workspace" => MemoryImportPolicy::PreserveSourceWorkspace,
        value => return Err(format!("unsupported memory import policy: {value}")),
    };
    memory_worker(
        &state,
        session_id,
        working_directory,
        move |context, session| {
            poem_cli::memory::import_persistent_memories(&context, &session, bundle, policy)
                .map_err(|error| error.to_string())
        },
    )
    .await
}

#[tauri::command]
pub async fn migrate_memory_records(
    state: State<'_, GuiState>,
    target_mode: String,
    migrate: bool,
    working_directory: Option<String>,
) -> Result<u64, String> {
    if !matches!(target_mode.as_str(), "native" | "memos") {
        return Err("unsupported memory mode".into());
    }
    if !migrate && target_mode != "memos" {
        return Ok(0);
    }
    let session = state.runtime.session_handler.get_current_session();
    let state = owned_state(&state);
    tauri::async_runtime::spawn_blocking(move || {
        // Both modes share the canonical store. This is a record check, not a
        // fabricated data migration, and remains available without a session.
        let config = if let Some(workspace) = working_directory {
            crate::commands::config::config_for_workspace(std::path::Path::new(&workspace))?
        } else {
            crate::commands::config::try_effective_config_for_session(
                session.as_ref().map(|session| session.id.as_str()),
                &state,
            )?
        };
        let context = cli_context_for_app_config(&config)?;
        if target_mode == "memos" {
            let id = session
                .as_ref()
                .map(|session| session.id.clone())
                .unwrap_or_else(|| "memos-initialization".into());
            let id = SessionId::new(id).map_err(|error| error.to_string())?;
            poem_cli::memory::initialize_memos_workspace(&context, &id)
                .map_err(|error| error.to_string())?;
        }
        if !migrate {
            return Ok(0);
        }
        let path = poem_cli::memory::persistent_memory_database_path(&context);
        if !path.is_file() {
            return Ok(0);
        }
        poem_cli::memory::count_persistent_memory_records(path).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn rebuild_memory_index(
    state: State<'_, GuiState>,
    session_id: Option<String>,
    working_directory: Option<String>,
) -> Result<String, String> {
    memory_worker(
        &state,
        session_id,
        working_directory,
        |context, _session| {
            poem_cli::memory::render_memory_reindex(&context).map_err(|error| error.to_string())
        },
    )
    .await
}

#[tauri::command]
pub async fn get_dream_status(
    state: State<'_, GuiState>,
    after: Option<i64>,
    limit: Option<u32>,
    session_id: Option<String>,
    working_directory: Option<String>,
) -> Result<Vec<(i64, serde_json::Value)>, String> {
    memory_worker(
        &state,
        session_id,
        working_directory,
        move |context, session| {
            poem_cli::memos_scheduler_runtime::read_web_log_messages(
                &context,
                &session,
                after.unwrap_or(0),
                limit.unwrap_or(100),
            )
            .map(|events| {
                events
                    .into_iter()
                    .filter(|(_, value)| {
                        value.get("source").and_then(|v| v.as_str()) == Some("dream")
                            || value
                                .get("type")
                                .and_then(|v| v.as_str())
                                .map(|v| v.contains("dream"))
                                .unwrap_or(false)
                    })
                    .collect()
            })
            .map_err(|error| error.to_string())
        },
    )
    .await
}
