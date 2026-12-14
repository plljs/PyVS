//! Generic bridge between a plugin-contributed slot component (see `ui.slots` in the plugin
//! manifest) and the plugin's own process. A click writes `slotRequest {id, token}` into the
//! plugin's `settings.json`; the plugin process watches it and publishes progress under `status`.

use crate::GuiState;
use serde_json::{Map, Value};
use tauri::State;

/// Plugin ids become part of an MCP server name and a settings path; keep them plain.
fn checked_plugin_id(id: &str) -> Result<&str, String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("插件 ID 无效".into());
    }
    Ok(id)
}

/// Starts the plugin's host process if it is not running yet. The host only auto-starts software
/// plugins on a path nothing calls today, so the import has to make sure the watcher exists.
pub(super) fn ensure_running(
    state: &GuiState,
    config: &super::config::AppConfig,
    plugin_id: &str,
) -> Result<(), String> {
    let context = super::config::cli_context_for_app_config(config)?;
    let owner = state.runtime.mcp_runtime_for_context(&context)?;
    owner
        .lock()
        .map_err(|_| "MCP runtime lock poisoned".to_string())?
        .sync_without_startup(&context);
    poem_cli::mcp_runtime_controller::McpRuntimeController::retry_shared_provider(
        &owner,
        &context,
        &format!("plugin:{plugin_id}:{plugin_id}-host"),
        &poem_mcp::McpRequestControl::default(),
    )
    .map(|_| ())
    .map_err(|error| format!("无法启动插件 {plugin_id} 的进程：{error}"))
}

/// Asks the plugin to start an import. Returns the request token the page uses to ignore stale
/// status from an earlier run.
#[tauri::command]
pub async fn plugin_slot_request(
    state: State<'_, GuiState>,
    plugin_id: String,
    slot_id: String,
    context: Option<Value>,
) -> Result<u64, String> {
    // Context is small, plain data the page chose (session / message ids); never trust its size.
    if context
        .as_ref()
        .is_some_and(|value| value.to_string().len() > 4096)
    {
        return Err("插槽上下文过大".into());
    }
    checked_plugin_id(&plugin_id)?;
    // `cmd:<name>` is a plugin `/` command; anything else is a slot button id.
    checked_plugin_id(slot_id.strip_prefix("cmd:").unwrap_or(&slot_id))?;
    let config = super::config::active_config(&state)?;
    let owned = GuiState {
        cron: state.cron.clone(),
        runtime: state.runtime.clone(),
        app_handle: state.app_handle.clone(),
        agent_bridge: state.agent_bridge.clone(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        ensure_running(&owned, &config, &plugin_id)?;
        // The watcher ignores a request that existed before it started, so write only after the
        // process is up, and give it a moment to take its baseline.
        std::thread::sleep(std::time::Duration::from_millis(800));
        let token = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut patch = Map::new();
        patch.insert(
            "slotRequest".into(),
            serde_json::json!({ "id": slot_id, "token": token, "context": context }),
        );
        poem_plugins::plugin_settings::write(&plugin_id, &patch)?;
        Ok(token)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The plugin's last published status (`null` when it has not published one yet).
#[tauri::command]
pub fn plugin_slot_status(plugin_id: String) -> Result<Value, String> {
    let values = poem_plugins::plugin_settings::read(checked_plugin_id(&plugin_id)?)?;
    Ok(values.get("status").cloned().unwrap_or(Value::Null))
}
