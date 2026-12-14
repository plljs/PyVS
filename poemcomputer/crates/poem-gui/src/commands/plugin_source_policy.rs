//! Native user configuration; never exposed through the plugin bridge.
use tauri::Emitter;
#[tauri::command]
pub async fn inspect_plugin_source_policy() -> Result<serde_json::Value, String> {
    tokio::task::spawn_blocking(|| {
        poem_plugins::source_policy::management_snapshot(
            &poem_plugins::source_policy::default_path(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn save_plugin_source_policy(
    revision: String,
    policy: poem_plugins::source_policy::Policy,
    confirm_repair: bool,
    state: tauri::State<'_, crate::GuiState>,
) -> Result<poem_plugins::source_policy::Snapshot, String> {
    let saved = tokio::task::spawn_blocking(move || {
        let path = poem_plugins::source_policy::default_path();
        if poem_plugins::source_policy::snapshot(&path).is_err() && !confirm_repair {
            return Err("Explicit source policy repair confirmation required".into());
        }
        poem_plugins::source_policy::save(&path, &revision, &policy)
    })
    .await
    .map_err(|e| e.to_string())??;
    // The policy is already committed. Revalidate every owned workspace before
    // acknowledging it, including connections created outside the current tab.
    let cleanup = super::plugin_catalog::notify_catalog_changed(&state).await;
    // Even cleanup failure must invalidate pages and cached descriptions.
    let _ = state.app_handle.emit(
        "plugin-source-policy-changed",
        serde_json::json!({"revision":saved.revision}),
    );
    cleanup?;
    Ok(saved)
}
