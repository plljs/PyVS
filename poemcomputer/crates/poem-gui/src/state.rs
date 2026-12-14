//! GUI 状态管理

use poem_gui_core::GuiRuntime;
use std::sync::Arc;
use tauri::AppHandle;

/// GUI 全局状态
pub struct GuiState {
    pub runtime: Arc<GuiRuntime>,
    pub app_handle: AppHandle,
    pub agent_bridge: Arc<crate::agent_bridge::GuiAgentBridge>,
    pub(crate) cron: Arc<std::sync::Mutex<crate::cron_runtime::GuiCronDriver>>,
}

impl GuiState {
    pub fn new(app_handle: AppHandle) -> Self {
        let runtime = Arc::new(GuiRuntime::new(None));
        let agent_bridge = Arc::new(crate::agent_bridge::GuiAgentBridge::with_runtime(
            runtime.clone(),
        ));
        Self {
            runtime,
            app_handle,
            agent_bridge,
            cron: Arc::new(std::sync::Mutex::new(
                crate::cron_runtime::GuiCronDriver::default(),
            )),
        }
    }
}
