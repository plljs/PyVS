use crate::{GuiState, error::GuiError};
use poem_cli::ide_diff_runtime::{
    IdeDiffRuntimeStatus, McpIdeDiffRpcClient, prepare_permission_ide_diff_open_request,
};
use serde::{Deserialize, Serialize};
use tauri::State;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenIdeDiffRequest {
    pub permission_request_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenIdeDiffResponse {
    pub tool_result: serde_json::Value,
    pub tab_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeDiffStatusResponse {
    #[serde(flatten)]
    status: IdeDiffRuntimeStatus,
    tab_name: Option<String>,
}

fn client(state: &GuiState) -> McpIdeDiffRpcClient {
    McpIdeDiffRpcClient::new(state.runtime.ide_mcp_server_manager.clone(), None)
}

fn owned_state(state: &GuiState) -> GuiState {
    GuiState {
        cron: state.cron.clone(),
        runtime: state.runtime.clone(),
        app_handle: state.app_handle.clone(),
        agent_bridge: state.agent_bridge.clone(),
    }
}

fn worker_error(error: impl std::fmt::Display) -> GuiError {
    GuiError::coded(
        "gui.permission.resolve_failed",
        "gui.permission.resolveFailed",
        error.to_string(),
    )
}

#[tauri::command]
pub async fn get_ide_diff_status(
    state: State<'_, GuiState>,
    permission_request_id: Option<String>,
) -> Result<IdeDiffStatusResponse, GuiError> {
    let state = owned_state(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let status = client(&state).status();
        let tab_name = permission_request_id
            .and_then(|id| state.runtime.ide_diff_tabs.lock().get(id.trim()).cloned());
        IdeDiffStatusResponse { status, tab_name }
    })
    .await
    .map_err(worker_error)
}

#[tauri::command]
pub async fn open_ide_diff(
    state: State<'_, GuiState>,
    request: OpenIdeDiffRequest,
) -> Result<OpenIdeDiffResponse, GuiError> {
    let state = owned_state(&state);
    tauri::async_runtime::spawn_blocking(move || open_ide_diff_impl(&state, request))
        .await
        .map_err(worker_error)?
}

fn open_ide_diff_impl(
    state: &GuiState,
    request: OpenIdeDiffRequest,
) -> Result<OpenIdeDiffResponse, GuiError> {
    let permission_request_id = request.permission_request_id.trim();
    if permission_request_id.is_empty() {
        return Err(GuiError::coded(
            "gui.permission.invalid_decision",
            "gui.permission.invalidDecision",
            "permissionRequestId must not be empty",
        )
        .param("permissionRequestId", permission_request_id));
    }
    if state
        .runtime
        .ide_diff_tabs
        .lock()
        .contains_key(permission_request_id)
    {
        return Err(GuiError::coded(
            "gui.permission.invalid_response",
            "gui.permission.invalidResponse",
            "permission request is already bound to an IDE diff tab",
        )
        .param("permissionRequestId", permission_request_id));
    }
    let pending = crate::commands::permission::pending_permission_request(permission_request_id)
        .ok_or_else(|| {
            GuiError::coded(
                "gui.permission.request_missing",
                "gui.permission.invalidResponse",
                "permission request does not exist, has already been resolved, or has expired",
            )
            .param("permissionRequestId", permission_request_id)
        })?;
    let client = client(&state);
    let prepared = prepare_permission_ide_diff_open_request(
        &pending.request.tool_name,
        &pending.request.parameters,
        &pending.working_directory,
        &uuid::Uuid::new_v4().simple().to_string()[..8],
        |path| client.to_ide_path(path),
    )
    .map_err(|error| {
        GuiError::coded(
            "gui.permission.resolve_failed",
            "gui.permission.resolveFailed",
            error.to_string(),
        )
        .param("permissionRequestId", permission_request_id)
    })?;
    {
        let mut tabs = state.runtime.ide_diff_tabs.lock();
        match tabs.entry(permission_request_id.to_string()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(prepared.tab_name.clone());
            }
            std::collections::hash_map::Entry::Occupied(_) => {
                return Err(worker_error(
                    "permission request is already bound to an IDE diff tab",
                ));
            }
        }
    }
    let tool_result = match client.open_diff(prepared.request) {
        Ok(tool_result) => tool_result,
        Err(error) => {
            remove_owned_tab(state, permission_request_id, &prepared.tab_name);
            return Err(GuiError::coded(
                "gui.permission.resolve_failed",
                "gui.permission.resolveFailed",
                error.to_string(),
            )
            .param("permissionRequestId", permission_request_id)
            .param("tabName", &prepared.tab_name));
        }
    };
    if crate::commands::permission::pending_permission_request(permission_request_id).is_none()
        || state
            .runtime
            .ide_diff_tabs
            .lock()
            .get(permission_request_id)
            != Some(&prepared.tab_name)
    {
        let _ = client.close_tab(&prepared.tab_name);
        remove_owned_tab(state, permission_request_id, &prepared.tab_name);
        return Err(GuiError::coded(
            "gui.permission.resolve_failed",
            "gui.permission.resolveFailed",
            "permission request was resolved while the IDE diff was opening; the tab was closed",
        )
        .param("permissionRequestId", permission_request_id)
        .param("tabName", &prepared.tab_name));
    }
    Ok(OpenIdeDiffResponse {
        tool_result,
        tab_name: prepared.tab_name,
    })
}

#[tauri::command]
pub async fn close_ide_diff_tab(
    state: State<'_, GuiState>,
    permission_request_id: String,
) -> Result<(), GuiError> {
    let state = owned_state(&state);
    tauri::async_runtime::spawn_blocking(move || {
        close_ide_diff_tab_impl(&state, permission_request_id)
    })
    .await
    .map_err(worker_error)?
}

fn remove_owned_tab(state: &GuiState, request_id: &str, tab: &str) {
    let mut tabs = state.runtime.ide_diff_tabs.lock();
    if tabs.get(request_id).is_some_and(|current| current == tab) {
        tabs.remove(request_id);
    }
}

fn close_ide_diff_tab_impl(
    state: &GuiState,
    permission_request_id: String,
) -> Result<(), GuiError> {
    let permission_request_id = permission_request_id.trim();
    if permission_request_id.is_empty() {
        return Err(GuiError::coded(
            "gui.permission.invalid_decision",
            "gui.permission.invalidDecision",
            "permissionRequestId must not be empty",
        )
        .param("permissionRequestId", permission_request_id));
    }
    let tab_name = state
        .runtime
        .ide_diff_tabs
        .lock()
        .remove(permission_request_id)
        .ok_or_else(|| {
            GuiError::coded(
                "gui.permission.request_missing",
                "gui.permission.invalidResponse",
                "no IDE diff tab is bound to this permission request",
            )
            .param("permissionRequestId", permission_request_id)
        })?;
    if let Err(error) = client(&state).close_tab(&tab_name) {
        state
            .runtime
            .ide_diff_tabs
            .lock()
            .entry(permission_request_id.to_string())
            .or_insert_with(|| tab_name.clone());
        return Err(GuiError::coded(
            "gui.permission.resolve_failed",
            "gui.permission.resolveFailed",
            error.to_string(),
        )
        .param("permissionRequestId", permission_request_id)
        .param("tabName", &tab_name));
    }
    Ok(())
}
