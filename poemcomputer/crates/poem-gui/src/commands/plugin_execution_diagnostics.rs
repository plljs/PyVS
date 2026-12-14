//! User-facing diagnostics only; deliberately absent from the plugin bridge.
use super::{GuiState, workspace};
use sha2::{Digest, Sha256};
use tauri::{Manager, State};
#[tauri::command]
pub async fn list_plugin_execution_diagnostics(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    let (context, _) = workspace::management_context(&state, &plugin_id)?;
    let principal = poem_plugins::identity::principal(&context.workspace_root, &plugin_id)?;
    let root = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-execution-diagnostics");
    let token = format!("{:x}", Sha256::digest(principal.as_bytes()));
    let entries = tokio::task::spawn_blocking(move || {
        poem_plugins::execution_diagnostics::list(&root, &principal)
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(serde_json::json!({"entries":entries,"workspaceToken":token}))
}
#[tauri::command]
pub async fn clear_plugin_execution_diagnostics(
    plugin_id: String,
    workspace_token: String,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let (context, _) = workspace::management_context(&state, &plugin_id)?;
    let principal = poem_plugins::identity::principal(&context.workspace_root, &plugin_id)?;
    if workspace_token != format!("{:x}", Sha256::digest(principal.as_bytes())) {
        return Err("Diagnostics workspace changed; refresh before clearing".into());
    }
    let root = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-execution-diagnostics");
    tokio::task::spawn_blocking(move || {
        poem_plugins::execution_diagnostics::clear(&root, &principal)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn reset_all_plugin_execution_diagnostics(
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let root = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-execution-diagnostics");
    tokio::task::spawn_blocking(move || poem_plugins::execution_diagnostics::reset_all(&root))
        .await
        .map_err(|e| e.to_string())?
}
