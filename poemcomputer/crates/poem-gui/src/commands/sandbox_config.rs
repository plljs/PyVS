//! GUI commands for security flags and the standard TUI/CLI sandbox config.
//!
//! **接入状态：** 前端当前没有 `invoke` `get_sandbox_settings` /
//! `save_sandbox_settings` / `reset_sandbox_settings`（设置页通过
//! `patch_settings` 写原始 JSON）。保留给后续 UI；确定不用时可整模块删除。

use crate::error::GuiError;
use serde::{Deserialize, Serialize};
use std::path::Path;

fn load_effective_config(state: &crate::GuiState) -> Result<poem_config::ResolvedConfig, String> {
    let config = crate::commands::config::active_config(state)?;
    poem_config::load_runtime_config(
        Path::new(&config.working_directory),
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    )
    .map_err(|error| error.to_string())
}

fn sandbox_error(
    code: &'static str,
    message_key: &'static str,
    detail: impl Into<String>,
) -> GuiError {
    GuiError::coded(code, message_key, detail)
}

/// GUI 拥有的安全开关。网络沙箱仅由通过 `SandboxSettings` 暴露的标准
/// TUI/CLI `sandbox` 配置控制。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecuritySettings {
    pub attachment_access_restricted: bool,
}

/// TUI/CLI 标准沙箱配置对象。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxSettings {
    pub value: serde_json::Value,
}

#[tauri::command]
pub fn get_security_settings(
    state: tauri::State<'_, crate::GuiState>,
) -> Result<SecuritySettings, String> {
    let config = crate::commands::config::active_config(&state)?;
    Ok(SecuritySettings {
        attachment_access_restricted: config.attachment_access_restricted,
    })
}

#[tauri::command]
pub fn save_security_settings(
    settings: SecuritySettings,
    state: tauri::State<'_, crate::GuiState>,
) -> Result<(), GuiError> {
    let config = crate::commands::config::active_config(&state)
        .map_err(|error| sandbox_error("gui.config.load_failed", "gui.config.loadFailed", error))?;
    crate::commands::config::write_settings_patch(
        &serde_json::json!({"attachment_access_restricted":settings.attachment_access_restricted}),
        "workspace",
        Path::new(&config.working_directory),
    )
    .map_err(|error| sandbox_error("gui.config.save_failed", "gui.config.saveFailed", error))?;
    println!("[security] Saved security settings");
    Ok(())
}

#[tauri::command]
pub fn get_sandbox_settings(
    state: tauri::State<'_, crate::GuiState>,
) -> Result<SandboxSettings, GuiError> {
    let loaded = load_effective_config(&state).map_err(|error| {
        sandbox_error("gui.sandbox.load_failed", "gui.sandbox.loadFailed", error)
    })?;
    let value = loaded
        .project
        .sandbox
        .unwrap_or_else(|| serde_json::json!({"enabled": true}));
    Ok(SandboxSettings { value })
}

#[tauri::command]
pub fn reset_sandbox_settings(
    state: tauri::State<'_, crate::GuiState>,
) -> Result<SandboxSettings, GuiError> {
    let config = crate::commands::config::active_config(&state)
        .map_err(|error| sandbox_error("gui.config.load_failed", "gui.config.loadFailed", error))?;
    let value = serde_json::json!({"enabled":true});
    crate::commands::config::write_settings_patch(
        &serde_json::json!({"sandbox":value}),
        "workspace",
        Path::new(&config.working_directory),
    )
    .map_err(|error| sandbox_error("gui.sandbox.reset_failed", "gui.sandbox.resetFailed", error))?;
    Ok(SandboxSettings { value })
}
