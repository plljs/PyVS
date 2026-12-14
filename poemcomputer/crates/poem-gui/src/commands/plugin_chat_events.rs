//! Tells plugins about ordinary chat turns, for the plugins the user switched on.
//!
//! A plugin declares `ui.chatModes` in its manifest; the user picks the actual `chatMode`
//! (`off` by default) in the plugin settings. Only plugins whose mode is `observe` are told, and
//! only after the built-in reply has finished and been saved, so the built-in answer is never
//! delayed or changed. The notice carries ids only; the plugin reads the text through
//! `chat.messages` (which asks the user for `host.chat.read` the first time).
//!
//! A plugin that is slow or broken cannot hold up chat: the notice is written to its settings file
//! and the plugin picks it up on its own schedule.

use crate::GuiState;
use serde_json::{Map, Value, json};

pub const CHAT_REPLY_SLOT: &str = "chat:reply";

/// Plugin ids whose `chatMode` is exactly `mode` and whose manifest offers that mode.
fn plugins_in_mode(state: &GuiState, mode: &str) -> Vec<String> {
    let Ok(config) = super::config::active_config(state) else {
        return Vec::new();
    };
    let Ok(context) = super::config::cli_context_for_app_config(&config) else {
        return Vec::new();
    };
    let Ok(plugins) = poem_cli::runtime::discover_executable_plugins_for_runtime(&context) else {
        return Vec::new();
    };
    plugins
        .into_iter()
        .filter(|plugin| offers_mode(plugin.manifest.ui.as_ref(), mode))
        .map(|plugin| plugin.manifest.id)
        .filter(|id| chosen_mode(id) == mode)
        .collect()
}

/// True when the manifest's `ui.chatModes` lists `mode`.
pub fn offers_mode(ui: Option<&Value>, mode: &str) -> bool {
    ui.and_then(|ui| ui.get("chatModes"))
        .and_then(Value::as_array)
        .is_some_and(|modes| modes.iter().any(|m| m.as_str() == Some(mode)))
}

/// The user's choice for this plugin; anything unrecognised counts as `off`.
pub fn chosen_mode(plugin_id: &str) -> String {
    poem_plugins::plugin_settings::read(plugin_id)
        .ok()
        .and_then(|values| {
            values
                .get(poem_plugins::plugin_settings::CHAT_MODE_KEY)
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .filter(|mode| poem_plugins::manifest::CHAT_MODES.contains(&mode.as_str()))
        .unwrap_or_else(|| "off".into())
}

/// Called after the built-in reply of `session_id` is saved. Never blocks and never fails the turn.
pub fn notify_reply_finished(
    state: &GuiState,
    session_id: &str,
    user_message_id: &str,
    assistant_message_id: &str,
) {
    let ids = plugins_in_mode(state, "observe");
    if ids.is_empty() {
        return;
    }
    let owned = GuiState {
        cron: state.cron.clone(),
        runtime: state.runtime.clone(),
        app_handle: state.app_handle.clone(),
        agent_bridge: state.agent_bridge.clone(),
    };
    let (session_id, user_message_id, assistant_message_id) = (
        session_id.to_owned(),
        user_message_id.to_owned(),
        assistant_message_id.to_owned(),
    );
    std::thread::spawn(move || {
        let Ok(config) = super::config::active_config(&owned) else {
            return;
        };
        for id in ids {
            // The process may not be running (the host only auto-starts some plugins); start it first.
            if let Err(error) = super::helunox::ensure_running(&owned, &config, &id) {
                eprintln!("[plugin-chat] {id} not started: {error}");
                continue;
            }
            let token = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let mut patch = Map::new();
            patch.insert(
                "slotRequest".into(),
                json!({
                    "id": CHAT_REPLY_SLOT,
                    "token": token,
                    "context": {
                        "sessionId": session_id,
                        "userMessageId": user_message_id,
                        "assistantMessageId": assistant_message_id,
                    }
                }),
            );
            if let Err(error) = poem_plugins::plugin_settings::write(&id, &patch) {
                eprintln!("[plugin-chat] {id} notice not written: {error}");
            }
        }
    });
}

/// What the settings page shows for a plugin: the modes it offers and the one currently chosen.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatModeInfo {
    pub offered: Vec<String>,
    pub mode: String,
}

fn offered_modes(state: &GuiState, plugin_id: &str) -> Result<Vec<String>, String> {
    let (plugin, _) = super::plugin_host::plugin(state, plugin_id)?;
    Ok(poem_plugins::manifest::CHAT_MODES
        .iter()
        .filter(|mode| offers_mode(plugin.manifest.ui.as_ref(), mode))
        .map(|mode| (*mode).to_owned())
        .collect())
}

/// Native, user-initiated: a plugin cannot reach this through its own page or process.
#[tauri::command(async)]
pub fn get_plugin_chat_mode(
    plugin_id: String,
    state: tauri::State<'_, GuiState>,
) -> Result<ChatModeInfo, String> {
    let offered = offered_modes(&state, &plugin_id)?;
    // A stored mode the manifest no longer offers is shown (and acts) as off.
    let mode = chosen_mode(&plugin_id);
    let mode = if offered.contains(&mode) {
        mode
    } else {
        "off".into()
    };
    Ok(ChatModeInfo { offered, mode })
}

#[tauri::command(async)]
pub fn set_plugin_chat_mode(
    plugin_id: String,
    mode: String,
    state: tauri::State<'_, GuiState>,
) -> Result<(), String> {
    if mode != "off" && !offered_modes(&state, &plugin_id)?.contains(&mode) {
        return Err("该插件没有声明这个聊天模式".into());
    }
    let mut patch = Map::new();
    patch.insert(
        poem_plugins::plugin_settings::CHAT_MODE_KEY.into(),
        Value::String(mode),
    );
    poem_plugins::plugin_settings::write(&plugin_id, &patch).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_offers_a_mode_only_when_it_lists_it() {
        let ui = json!({"chatModes": ["observe"]});
        assert!(offers_mode(Some(&ui), "observe"));
        assert!(!offers_mode(Some(&ui), "takeover"));
        assert!(!offers_mode(Some(&json!({})), "observe"));
        assert!(!offers_mode(None, "observe"));
    }
}
