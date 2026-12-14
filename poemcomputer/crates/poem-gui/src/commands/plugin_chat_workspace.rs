//! Session-scoped plugin cards and sandboxed right-sidebar panels.
use super as host;
use crate::GuiState;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use tauri::{Emitter, State};
pub(super) static LOCK: Mutex<()> = Mutex::new(());
fn business_params(method: &str, params: &Value) -> Result<Value, String> {
    let mut fields = params
        .as_object()
        .ok_or("Chat workspace params must be an object")?
        .clone();
    if let Some(request_id) = fields.remove("_requestId") {
        poem_plugins::host_contract::validate_task_request_id(
            request_id.as_str().ok_or("invalid task requestId type")?,
        )?;
    }
    let business = Value::Object(fields);
    poem_plugins::host_contract::validate_chat_workspace_params(method, &business)?;
    Ok(business)
}
fn validate_entry(value: &Value, panel: bool) -> Result<Value, String> {
    let id = host::text(value, "id")?;
    host::validate_page_id(&id)?;
    let title = host::text(value, "title")?;
    if title.chars().count() > 100 {
        return Err("Title exceeds 100 characters".into());
    }
    if panel {
        return host::validate_page(
            &json!({"id":value["id"],"title":value["title"],"html":value["html"]}),
        );
    }
    let body = host::text(value, "body")?;
    if body.len() > 64 * 1024 {
        return Err("Card body exceeds 64 KiB".into());
    }
    let html = match value.get("html") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.as_str()),
        _ => return Err("Card HTML must be a string or null".into()),
    };
    if html.is_some_and(|s| s.len() > 64 * 1024) {
        return Err("Card HTML exceeds 64 KiB".into());
    }
    let panel_id = match value.get("panelId") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.as_str()),
        _ => return Err("Card panelId must be a string or null".into()),
    };
    if let Some(id) = panel_id {
        host::validate_page_id(id)?;
    }
    Ok(json!({"id":id,"title":title,"body":body,"html":html,"panelId":panel_id}))
}
fn parse(saved: Value, revision: &str) -> Result<Value, String> {
    if saved["revision"].as_str() != Some(revision) {
        return Ok(json!({"revision":revision,"panels":[],"cards":[]}));
    }
    let mut result = json!({"revision":revision});
    for (kind, limit) in [("panels", 16), ("cards", 64)] {
        let entries = saved[kind]
            .as_array()
            .ok_or("Invalid saved plugin chat workspace")?;
        if entries.len() > limit {
            return Err("Plugin chat workspace limit exceeded".into());
        }
        let mut ids = std::collections::HashSet::new();
        result[kind] = Value::Array(
            entries
                .iter()
                .map(|v| {
                    let entry = validate_entry(v, kind == "panels")?;
                    if !ids.insert(entry["id"].as_str().unwrap().to_owned()) {
                        return Err(
                            "Invalid duplicate plugin contribution id; existing data was preserved"
                                .into(),
                        );
                    }
                    Ok(entry)
                })
                .collect::<Result<Vec<_>, String>>()?,
        );
    }
    let panel_ids: std::collections::HashSet<_> = result["panels"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["id"].as_str())
        .collect();
    if result["cards"].as_array().unwrap().iter().any(|c| {
        c["panelId"]
            .as_str()
            .is_some_and(|id| !panel_ids.contains(id))
    }) {
        return Err("Invalid saved card panel reference; existing data was preserved".into());
    }
    Ok(result)
}
fn storage_key(session: &str) -> String {
    format!("__host_chat_{:x}", Sha256::digest(session.as_bytes()))
}
fn load(
    state: &GuiState,
    id: &str,
    workspace: &std::path::Path,
    session: &str,
    revision: &str,
) -> Result<Value, String> {
    parse(
        host::storage::execute(
            state,
            id,
            workspace,
            "storage.get",
            &json!({"key":storage_key(session)}),
        )?,
        revision,
    )
}
pub(super) fn execute(
    state: &GuiState,
    plugin_id: &str,
    workspace: &std::path::Path,
    revision: &str,
    method: &str,
    params: &Value,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    // Keep the correlation ID in the outer scheduler/authorization envelope;
    // strict contribution validation and persistence receive business fields only.
    let params = business_params(method, params)?;
    let _lock = LOCK
        .lock()
        .map_err(|_| "Plugin chat workspace lock poisoned")?;
    let session = host::text(&params, "sessionId")?;
    host::check_session(state, &session, workspace)?;
    for _ in 0..8 {
        check()?;
        let versioned = host::storage::execute(
            state,
            plugin_id,
            workspace,
            "storage.readVersioned",
            &json!({"key":storage_key(&session)}),
        )?;
        let mut saved = parse(versioned["value"].clone(), revision)?;
        let panels = method.starts_with("workspace.panels.");
        let kind = if panels { "panels" } else { "cards" };
        let op = method.split('.').next_back().unwrap_or("");
        if op == "list" {
            return Ok(saved[kind].clone());
        }
        let mut result = mutate(&mut saved, panels, op, &params)?;
        if op != "open" {
            let (current, context) = host::plugin(state, plugin_id)?;
            host::ensure_enabled(&current, &context)?;
            if host::fingerprint(&current, &context) != revision {
                return Err("Plugin contribution revision changed before commit".into());
            }
            poem_plugins::host_contract::request_encoded_size(&saved, 1024 * 1024).map_err(
                |_| "Chat contribution encoded budget exceeded; existing data was preserved",
            )?;
            let outcome = host::storage::execute_checked(
                state,
                plugin_id,
                workspace,
                "storage.compareAndSet",
                &json!({"key":storage_key(&session),"expectedRevision":versioned["revision"],"value":saved}),
                &check,
            )?;
            if outcome["applied"].as_bool() != Some(true) {
                continue;
            }
            let _ = state.app_handle.emit(
                "plugin-chat-workspace-changed",
                json!({"pluginId":plugin_id,"sessionId":session}),
            );
        }
        result["pluginId"] = json!(plugin_id);
        result["sessionId"] = json!(session);
        result["workspace"] = json!(workspace);
        result["revision"] = json!(revision);
        return Ok(result);
    }
    Err("Plugin chat contributions changed repeatedly; retry this operation".into())
}

fn mutate(saved: &mut Value, panels: bool, op: &str, params: &Value) -> Result<Value, String> {
    let kind = if panels { "panels" } else { "cards" };
    let id = host::text(params, "id")?;
    host::validate_page_id(&id)?;
    if op == "upsert" {
        if let Some(id) = params.get("panelId").and_then(Value::as_str) {
            if !saved["panels"]
                .as_array()
                .ok_or("Invalid plugin workspace")?
                .iter()
                .any(|p| p["id"] == id)
            {
                return Err("Create the referenced panel in this session first".into());
            }
        }
    }
    let entries = saved[kind]
        .as_array_mut()
        .ok_or("Invalid plugin workspace")?;
    let result = if op == "create" || op == "upsert" {
        let entry = validate_entry(params, panels)?;
        if !entries.iter().any(|e| e["id"] == id) && entries.len() >= if panels { 16 } else { 64 } {
            return Err("Plugin chat workspace limit exceeded".into());
        }
        if let Some(index) = entries.iter().position(|e| e["id"] == id) {
            entries[index] = entry.clone();
        } else {
            entries.push(entry.clone());
        }
        entry
    } else {
        let index = entries
            .iter()
            .position(|e| e["id"] == id)
            .ok_or("Plugin panel or card does not exist")?;
        if op == "remove" {
            entries.remove(index)
        } else if op == "rename" {
            let title = host::text(params, "title")?;
            if title.chars().count() > 100 {
                return Err("Title exceeds 100 characters".into());
            }
            entries[index]["title"] = json!(title);
            entries[index].clone()
        } else if op == "open" {
            entries[index].clone()
        } else {
            return Err("Unknown plugin workspace operation".into());
        }
    };
    // Referenced panels are owned by this plugin and this session only.
    if let Some(panel) = result.get("panelId").and_then(Value::as_str) {
        if op != "remove"
            && !saved["panels"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == panel)
        {
            return Err("Create the referenced panel in this session first".into());
        }
    }
    if panels && op == "remove" {
        for card in saved["cards"]
            .as_array_mut()
            .ok_or("Invalid plugin workspace")?
        {
            if card["panelId"] == id {
                card["panelId"] = Value::Null;
            }
        }
    }
    Ok(result)
}
/// Remove only host-owned sidecar data after canonical session deletion commits.
pub(crate) fn remove_session_data(state: &GuiState, session: &str) -> Result<(), String> {
    let _lock = LOCK
        .lock()
        .map_err(|_| "Plugin chat workspace lock poisoned")?;
    host::storage::remove_session_data(state, &storage_key(session))
}
/// Native UI restoration only: frames must use the authorized host bridge.
#[tauri::command(async)]
pub fn load_plugin_chat_workspace(
    plugin_id: String,
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<Value, String> {
    let (installed, context) = host::plugin(&state, &plugin_id)?;
    host::ensure_enabled(&installed, &context)?;
    host::check_session(&state, &session_id, &context.workspace_root)?;
    // Even plugins that do not declare chat contribution permissions must return
    // the same ownership envelope as contributing plugins. The UI uses the
    // revision to reject stale workspace data, so omitting it makes a valid
    // empty response look like an invalid contribution result.
    let revision = host::fingerprint(&installed, &context);
    let scopes =
        poem_plugins::host_contract::expand_declared_scopes(&installed.manifest.permissions);
    if !scopes.iter().any(|s| {
        s == "host.chat"
            || s == "host.chat.cards.read"
            || s == "host.chat.cards.write"
            || s == "host.workspace.contribute"
    }) {
        return Ok(
            json!({"pluginId":plugin_id,"workspace":context.workspace_root,"sessionId":session_id,"revision":revision,"panels":[],"cards":[]}),
        );
    }
    let mut result = load(
        &state,
        &plugin_id,
        &context.workspace_root,
        &session_id,
        &revision,
    )?;
    result["pluginId"] = json!(plugin_id);
    result["workspace"] = json!(context.workspace_root);
    result["sessionId"] = json!(session_id);
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_panel_envelope_preserves_session_and_transport_metadata() {
        let params = json!({"sessionId":"session","id":"deck","title":"Deck","html":"<h1>Deck</h1>","_requestId":"123:panel"});
        let (_, normalized) =
            host::normalize_component_request("workspace.panels.create".into(), params).unwrap();
        assert_eq!(normalized["sessionId"], "session");
        assert_eq!(normalized["_requestId"], "123:panel");
        let business = business_params("workspace.panels.create", &normalized).unwrap();
        assert!(business.get("_requestId").is_none());
        let mut data = parse(Value::Null, "r").unwrap();
        let entry = mutate(&mut data, true, "create", &business).unwrap();
        assert_eq!(
            entry,
            json!({"id":"deck","title":"Deck","html":"<h1>Deck</h1>"})
        );
        assert_eq!(parse(data, "r").unwrap()["panels"][0], entry);
    }
    #[test]
    fn contribution_business_boundary_accepts_transport_but_rejects_unknown_fields() {
        for (method, params) in [
            ("workspace.panels.list", json!({"sessionId":"session"})),
            (
                "workspace.panels.open",
                json!({"sessionId":"session","id":"deck"}),
            ),
            (
                "workspace.panels.remove",
                json!({"sessionId":"session","id":"deck"}),
            ),
            (
                "workspace.panels.rename",
                json!({"sessionId":"session","id":"deck","title":"Deck"}),
            ),
            (
                "workspace.panels.create",
                json!({"sessionId":"session","id":"deck","title":"Deck","html":"<p>Deck</p>"}),
            ),
            ("chat.cards.list", json!({"sessionId":"session"})),
            (
                "chat.cards.remove",
                json!({"sessionId":"session","id":"card"}),
            ),
            (
                "chat.cards.upsert",
                json!({"sessionId":"session","id":"card","title":"Card","body":"Body"}),
            ),
        ] {
            let mut envelope = params.clone();
            envelope["_requestId"] = json!("123:contribution");
            let (_, normalized) =
                host::normalize_component_request(method.into(), envelope).unwrap();
            assert_eq!(business_params(method, &normalized).unwrap(), params);
            let mut forged = normalized.clone();
            forged["pluginId"] = json!("another-plugin");
            assert!(business_params(method, &forged).is_err());
            let mut invalid = normalized;
            invalid["_requestId"] = json!(false);
            assert!(business_params(method, &invalid).is_err());
        }
    }
    #[test]
    fn restoration_rejects_duplicate_ids_broken_references_and_wrong_optional_types() {
        let panel = json!({"id":"deck","title":"Deck","html":"<p>Deck</p>"});
        let card = json!({"id":"card","title":"Card","body":"Body","panelId":"deck"});
        for data in [
            json!({"revision":"r","panels":[panel.clone(),panel.clone()],"cards":[]}),
            json!({"revision":"r","panels":[panel.clone()],"cards":[card.clone(),card.clone()]}),
            json!({"revision":"r","panels":[],"cards":[card.clone()]}),
        ] {
            let original = data.clone();
            assert!(parse(data.clone(), "r").is_err());
            assert_eq!(data, original);
        }
        for (key, value) in [("html", json!(1)), ("panelId", json!({}))] {
            let mut bad = card.clone();
            bad[key] = value;
            assert!(validate_entry(&bad, false).is_err());
        }
        assert!(parse(json!({"revision":"r","panels":[panel],"cards":[card]}), "r").is_ok());
    }
    #[test]
    fn panel_card_lifecycle_is_owned_and_idempotent() {
        let mut data = parse(Value::Null, "r").unwrap();
        let card = json!({"id":"card","title":"Summary","body":"Result","panelId":"deck"});
        assert!(mutate(&mut data, false, "upsert", &card).is_err());
        assert_eq!(data["cards"], json!([]));
        let panel = json!({"id":"deck","title":"Deck","html":"<h1>Deck</h1>"});
        mutate(&mut data, true, "create", &panel).unwrap();
        mutate(&mut data, true, "create", &panel).unwrap();
        assert_eq!(data["panels"].as_array().unwrap().len(), 1);
        mutate(&mut data, false, "upsert", &card).unwrap();
        mutate(&mut data, false, "upsert", &card).unwrap();
        assert_eq!(data["cards"].as_array().unwrap().len(), 1);
        assert_eq!(
            mutate(
                &mut data,
                true,
                "rename",
                &json!({"id":"deck","title":"Renamed"})
            )
            .unwrap()["title"],
            "Renamed"
        );
        assert_eq!(
            mutate(&mut data, true, "open", &json!({"id":"deck"})).unwrap()["html"],
            panel["html"]
        );
        mutate(&mut data, true, "remove", &json!({"id":"deck"})).unwrap();
        assert!(data["cards"][0]["panelId"].is_null());
        assert!(mutate(&mut data, true, "open", &json!({"id":"deck"})).is_err());
        mutate(&mut data, false, "remove", &json!({"id":"card"})).unwrap();
        assert_eq!(data["cards"], json!([]));
    }
    #[test]
    fn rejects_invalid_and_oversized_cards() {
        assert!(validate_entry(&json!({"id":"../escape","title":"x","body":"x"}), false).is_err());
        assert!(
            validate_entry(
                &json!({"id":"ok","title":"x","body":"x".repeat(65537)}),
                false
            )
            .is_err()
        );
        assert!(
            validate_entry(
                &json!({"id":"ok","title":"x","body":"x","panelId":"../x"}),
                false
            )
            .is_err()
        );
    }
    #[test]
    fn revision_changes_drop_stale_content() {
        let saved = json!({"revision":"old","panels":[{"html":"old"}],"cards":[]});
        assert_eq!(parse(saved, "new").unwrap()["panels"], json!([]));
    }
    #[test]
    fn validates_restored_panels_and_card_limits() {
        assert!(parse(json!({"revision":"r","panels":[{"id":"a","title":"A","html":"<h1>A</h1>"}],"cards":[]}),"r").is_ok());
        assert!(parse(json!({"revision":"r","panels":[],"cards":vec![json!({"id":"a","title":"A","body":"B"});65]}),"r").is_err());
        assert_ne!(storage_key("a"), storage_key("b"));
    }
}
