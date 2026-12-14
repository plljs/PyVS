//! Validated, declarative extension points for the trusted chat workspace.
use super::text;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn document_path(path: &str, root: &Path) -> Result<PathBuf, String> {
    let input = Path::new(path);
    let path = if input.is_absolute() {
        input.to_path_buf()
    } else {
        root.join(input)
    };
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("Document must be a file inside the authorized workspace".into());
    }
    Ok(path)
}
pub fn document_resource(path: &str) -> String {
    let value = path.replace('\\', "/");
    if let Some(rest) = value.strip_prefix("//?/UNC/") {
        return format!("//{rest}");
    }
    value.strip_prefix("//?/").unwrap_or(&value).to_owned()
}
pub fn navigation(params: &Value) -> Result<Value, String> {
    let raw = text(params, "url")?;
    if raw.len() > 4096 {
        return Err("URL exceeds 4096 bytes".into());
    }
    let url = url::Url::parse(&raw).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Only HTTP(S) links without embedded credentials are supported".into());
    }
    let mode = match params.get("mode") {
        None => "workspace",
        Some(Value::String(mode)) => mode.as_str(),
        _ => return Err("Navigation mode must be a string".into()),
    };
    if !matches!(mode, "workspace" | "external") {
        return Err("Unknown navigation mode".into());
    }
    Ok(json!({"url":url.as_str(),"mode":mode}))
}
fn only_fields(params: &Value, allowed: &[&str]) -> Result<(), String> {
    let fields = params
        .as_object()
        .ok_or("Workspace params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("Unknown workspace request field".into());
    }
    Ok(())
}
pub fn validate_resource_params(method: &str, params: &Value) -> Result<(), String> {
    match method {
        "navigation.open" | "navigation.external" => {
            only_fields(params, &["url", "mode"])?;
            navigation(params).map(|_| ())
        }
        "documents.open" => {
            only_fields(params, &["path", "kind", "sessionId"])?;
            text(params, "path")?;
            if let Some(kind) = params.get("kind") {
                if !matches!(kind.as_str(), Some("pdf" | "file")) {
                    return Err("Unknown document preview kind".into());
                }
            }
            if params
                .get("sessionId")
                .is_some_and(|value| !value.is_null())
            {
                text(params, "sessionId")?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}
pub fn validate_action_params(method: &str, params: &Value) -> Result<(), String> {
    match method {
        "workspace.actions.list" => only_fields(params, &[]),
        "workspace.actions.remove" | "workspace.actions.resolve" => {
            only_fields(
                params,
                if method.ends_with("resolve") {
                    &["id", "revision"]
                } else {
                    &["id"]
                },
            )?;
            let id = text(params, "id")?;
            super::validate_page_id(&id)?;
            if id.len() > 64 {
                return Err("Invalid workspace action id".into());
            }
            if method.ends_with("resolve") {
                text(params, "revision")?;
            }
            Ok(())
        }
        "workspace.actions.register" => action(params).map(|_| ()),
        _ => Ok(()),
    }
}
pub fn action(params: &Value) -> Result<Value, String> {
    only_fields(
        params,
        &["id", "title", "description", "target", "_requestId"],
    )?;
    let id = text(params, "id")?;
    if id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err("Invalid workspace action id".into());
    }
    let title = text(params, "title")?;
    if title.chars().count() > 80 {
        return Err("Action title exceeds 80 characters".into());
    }
    let target = params
        .get("target")
        .filter(|v| v.is_object())
        .ok_or("Action target must be an object")?;
    let kind = text(target, "type")?;
    let target_fields: &[&str] = match kind.as_str() {
        "pdf" | "file" => &["type", "path"],
        "url" => &["type", "url", "mode"],
        "chat" => &["type", "sessionId"],
        "tool" => &["type", "name", "input"],
        "settings" => &["type", "tab"],
        "plugin" => &["type"],
        _ => return Err("Unsupported workspace action target".into()),
    };
    only_fields(target, target_fields)?;
    match kind.as_str() {
        "pdf" | "file" => {
            text(target, "path")?;
        }
        "url" => {
            navigation(target)?;
        }
        "chat" => {
            text(target, "sessionId")?;
        }
        "tool" => {
            text(target, "name")?;
            if !target.get("input").is_some_and(Value::is_object) {
                return Err("Tool input must be an object".into());
            }
        }
        "settings" => {
            let tab = text(target, "tab")?;
            if !poem_plugins::host_contract::SETTINGS_TABS.contains(&tab.as_str()) {
                return Err("Unknown settings tab".into());
            }
        }
        "plugin" => {}
        _ => return Err("Unsupported workspace action target".into()),
    }
    let description = match params.get("description") {
        None => "",
        Some(Value::String(value)) => value.as_str(),
        _ => return Err("Action description must be a string".into()),
    };
    let entry = json!({"id":id,"title":title,"description":description,"target":target});
    if description.chars().count() > 300
        || poem_plugins::host_contract::request_encoded_size(&entry, 64 * 1024).is_err()
    {
        return Err("Workspace action exceeds size limit".into());
    }
    Ok(entry)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restoration_isolates_unavailable_plugins_without_exposing_raw_errors() {
        let mut actions = vec![];
        let mut diagnostics = vec![];
        collect_restored_actions(
            "healthy",
            Ok(json!([{"id":"open"}])),
            &mut actions,
            &mut diagnostics,
        );
        collect_restored_actions(
            "broken",
            Err("private/path credential=secret".into()),
            &mut actions,
            &mut diagnostics,
        );
        collect_restored_actions("malformed", Ok(Value::Null), &mut actions, &mut diagnostics);
        collect_restored_actions(
            "healthy-two",
            Ok(json!([{"id":"review"}])),
            &mut actions,
            &mut diagnostics,
        );
        assert_eq!(
            actions,
            json!([{"id":"open"},{"id":"review"}])
                .as_array()
                .unwrap()
                .clone()
        );
        assert_eq!(diagnostics.len(), 2);
        assert_eq!(
            diagnostics[0],
            json!({"pluginId":"broken","method":"workspace.actions.list","code":"plugin.contribution_unavailable"})
        );
        assert!(!json!(diagnostics).to_string().contains("secret"));
        for _ in 0..200 {
            collect_restored_actions(
                "broken",
                Err("error".into()),
                &mut actions,
                &mut diagnostics,
            );
        }
        assert_eq!(diagnostics.len(), 128);
    }
    #[test]
    fn resource_shapes_fail_before_authorization_and_keep_valid_metadata() {
        for params in [
            json!({"path":"file.md","kind":1}),
            json!({"path":"file.md","kind":null}),
            json!({"path":"file.md","sessionId":false}),
            json!({"path":"file.md","extra":true}),
        ] {
            assert!(
                super::super::normalize_component_request("documents.open".into(), params).is_err()
            );
        }
        for params in [
            json!({"url":"https://example.test","mode":1}),
            json!({"url":"https://example.test","target":"other"}),
            json!({"url":"file:///private"}),
        ] {
            assert!(
                super::super::normalize_component_request("navigation.open".into(), params)
                    .is_err()
            );
        }
        for params in [
            json!({"path":"file.md"}),
            json!({"path":"file.md","kind":"file","sessionId":null}),
            json!({"path":"file.md","sessionId":"session","_requestId":"123:document"}),
        ] {
            assert!(
                super::super::normalize_component_request("documents.open".into(), params).is_ok()
            );
        }
        let (method, params) = super::super::normalize_component_request(
            "navigation.open".into(),
            json!({"url":"https://example.test","mode":"external","_requestId":"123:url"}),
        )
        .unwrap();
        assert_eq!(method, "navigation.external");
        assert_eq!(params["_requestId"], "123:url");
    }
    #[test]
    fn action_admission_rejects_silent_defaults_and_unknown_target_fields() {
        let original = json!({"id":"preview","title":"Preview","target":{"type":"plugin"}});
        for (field, value) in [("description", json!(1)), ("sessionId", json!("other"))] {
            let mut value_to_check = original.clone();
            value_to_check[field] = value;
            assert!(
                super::super::normalize_component_request(
                    "workspace.actions.register".into(),
                    value_to_check
                )
                .is_err()
            );
        }
        for target in [
            json!({"type":"plugin","script":"evil"}),
            json!({"type":"url","url":"https://example.test","mode":false}),
            json!({"type":"tool","name":"Read","input":{},"sessionId":"other"}),
        ] {
            let mut value = original.clone();
            value["target"] = target;
            assert!(action(&value).is_err());
        }
        let mut request = original;
        request["_requestId"] = json!("123:action");
        assert!(
            super::super::normalize_component_request("workspace.actions.register".into(), request)
                .is_ok()
        );
        assert!(
            validate_action_params("workspace.actions.list", &json!({"id":"unexpected"})).is_err()
        );
        assert!(
            validate_action_params("workspace.actions.resolve", &json!({"id":"preview"})).is_err()
        );
        assert!(
            validate_action_params(
                "workspace.actions.resolve",
                &json!({"id":"preview","revision":"r"})
            )
            .is_ok()
        );
    }
    #[test]
    fn restored_actions_preserve_corruption_instead_of_replacing_with_empty() {
        let entry = json!({"id":"preview","title":"Preview","description":"","target":{"type":"plugin"},"pluginId":"old","workspace":"old","revision":"old"});
        for value in [
            json!({"revision":"r"}),
            json!({"revision":"r","actions":null}),
            json!({"revision":"r","actions":[entry.clone(),entry.clone()]}),
        ] {
            assert!(parse_actions(&value, "owner", Path::new("workspace"), "r").is_err());
        }
        let parsed = parse_actions(
            &json!({"revision":"r","actions":[entry]}),
            "owner",
            Path::new("workspace"),
            "r",
        )
        .unwrap();
        assert_eq!(parsed[0]["pluginId"], "owner");
        assert_eq!(parsed[0]["revision"], "r");
        assert!(
            parse_actions(
                &json!({"revision":"old","actions":null}),
                "owner",
                Path::new("workspace"),
                "r"
            )
            .unwrap()
            .is_empty()
        );
    }
    #[test]
    fn actions_reject_scripts_and_invalid_targets() {
        assert!(action(&json!({"id":"preview","title":"Preview","target":{"type":"pdf","path":"result.pdf"}})).is_ok());
        assert!(action(&json!({"id":"../bad","title":"Bad","target":{"type":"plugin"}})).is_err());
        assert!(action(&json!({"id":"bad","title":"Bad","target":{"type":"url","url":"javascript:alert(1)"}})).is_err());
        assert!(
            action(
                &json!({"id":"bad","title":"Bad","target":{"type":"tool","name":"Bash","input":[]}})
            )
            .is_err()
        );
        assert!(navigation(&json!({"url":"https://user:secret@example.com"})).is_err());
        assert!(navigation(&json!({"url":"file:///C:/secret.pdf"})).is_err());
    }
    #[test]
    fn documents_cannot_escape_workspace() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(root.path().join("report.pdf"), b"%PDF-1.4").unwrap();
        assert!(document_path("report.pdf", root.path()).is_ok());
        assert!(document_path(&outside.path().display().to_string(), root.path()).is_err());
        assert!(document_path("..", root.path()).is_err());
        assert_eq!(
            document_resource(r"\\?\D:\work\report.pdf"),
            "D:/work/report.pdf"
        );
    }
}

// Native contribution management. These commands are intentionally unavailable
// through the plugin bridge: plugins cannot inspect or erase another principal.
use crate::GuiState;
use sha2::{Digest, Sha256};
use tauri::{Emitter, State};
static CONTRIBUTION_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
const ACTIONS_KEY: &str = "__host_actions";

fn parse_actions(
    raw: &Value,
    id: &str,
    workspace: &Path,
    revision: &str,
) -> Result<Vec<Value>, String> {
    if raw["revision"].as_str() != Some(revision) {
        return Ok(vec![]);
    }
    let entries = raw["actions"]
        .as_array()
        .ok_or("Invalid saved workspace actions; existing data was preserved")?;
    if entries.len() > 32 {
        return Err("Stored workspace action limit exceeded".into());
    }
    let mut ids = std::collections::HashSet::new();
    entries
        .iter()
        .map(|entry| {
            let mut body =
                json!({"id":entry["id"],"title":entry["title"],"target":entry["target"]});
            if let Some(description) = entry.get("description") {
                body["description"] = description.clone();
            }
            let mut validated = action(&body)?;
            if !ids.insert(validated["id"].as_str().unwrap().to_owned()) {
                return Err(
                    "Invalid duplicate workspace action id; existing data was preserved".into(),
                );
            }
            validated["pluginId"] = json!(id);
            validated["workspace"] = json!(workspace);
            validated["revision"] = json!(revision);
            Ok(validated)
        })
        .collect()
}
pub(super) fn execute_actions_checked(
    state: &GuiState,
    id: &str,
    workspace: &Path,
    revision: &str,
    method: &str,
    params: &Value,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    check()?;
    let _guard = CONTRIBUTION_LOCK
        .lock()
        .map_err(|_| "Contribution lock poisoned")?;
    for _ in 0..8 {
        check()?;
        let versioned = super::storage::execute(
            state,
            id,
            workspace,
            "storage.readVersioned",
            &json!({"key":ACTIONS_KEY}),
        )?;
        let raw = &versioned["value"];
        let mut entries = parse_actions(raw, id, workspace, revision)?;
        if method == "workspace.actions.list" {
            return Ok(json!(entries));
        }
        let action_id = text(params, "id")?;
        super::validate_page_id(&action_id)?;
        if method == "workspace.actions.resolve" {
            return entries
                .into_iter()
                .find(|entry| entry["id"] == action_id)
                .ok_or("Workspace action is no longer registered".into());
        }
        let result = if method == "workspace.actions.register" {
            let mut entry = action(params)?;
            entry["pluginId"] = json!(id);
            entry["workspace"] = json!(workspace);
            entry["revision"] = json!(revision);
            entries.retain(|item| item["id"] != action_id);
            if entries.len() >= 32 {
                return Err("Workspace action limit reached".into());
            }
            entries.push(entry.clone());
            entry
        } else if method == "workspace.actions.remove" {
            entries.retain(|item| item["id"] != action_id);
            Value::Null
        } else {
            return Err("Unknown action operation".into());
        };
        let (current, context) = super::plugin(state, id)?;
        super::ensure_enabled(&current, &context)?;
        if super::fingerprint(&current, &context) != revision {
            return Err("Plugin contribution revision changed before commit".into());
        }
        let next = json!({"revision":revision,"actions":entries});
        poem_plugins::host_contract::request_encoded_size(&next, 1024 * 1024)
            .map_err(|_| "Workspace action encoded budget exceeded; existing data was preserved")?;
        let outcome = super::storage::execute_checked(
            state,
            id,
            workspace,
            "storage.compareAndSet",
            &json!({"key":ACTIONS_KEY,"expectedRevision":versioned["revision"],"value":next}),
            &check,
        )?;
        if outcome["applied"].as_bool() == Some(true) {
            let _ = state.app_handle.emit(
                "plugin-workspace-actions-changed",
                json!({"pluginId":id,"workspace":workspace}),
            );
            return Ok(result);
        }
    }
    Err("Workspace actions changed repeatedly; retry this operation".into())
}
pub(super) fn management_context(
    state: &GuiState,
    id: &str,
) -> Result<(poem_cli::CliContext, Option<poem_plugins::DiscoveredPlugin>), String> {
    poem_plugins::validate_plugin_name(id).map_err(|error| error.to_string())?;
    let parsed = poem_plugins::parse_plugin_identifier(id);
    if id.len() > 512
        || parsed.name.is_empty()
        || parsed
            .name
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')))
    {
        return Err("Invalid manifest plugin identity".into());
    }
    let config = super::config::active_config(state)?;
    let context = super::config::cli_context_for_app_config(&config)?;
    let installed = poem_cli::runtime::discover_plugins_for_runtime(&context)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|plugin| plugin.manifest.id == id);
    Ok((context, installed))
}
fn contribution_values(
    state: State<'_, GuiState>,
    id: &str,
    context: &poem_cli::CliContext,
) -> Result<Vec<(String, Option<String>, Value, String)>, String> {
    let mut result = vec![];
    for key in ["__host_pages", ACTIONS_KEY] {
        let versioned = super::storage::execute(
            &state,
            id,
            &context.workspace_root,
            "storage.readVersioned",
            &json!({"key":key}),
        )?;
        let value = versioned["value"].clone();
        if !value.is_null() {
            result.push((
                key.into(),
                None,
                value,
                versioned["revision"]
                    .as_str()
                    .ok_or("Missing contribution storage revision")?
                    .into(),
            ));
        }
    }
    let sessions = super::super::session::list_sessions_blocking(&state.runtime.session_handler);
    if sessions.len() > 10000 {
        return Err("Session inventory exceeds contribution inspection budget".into());
    }
    for session in sessions.into_iter().filter(|session| {
        super::same_workspace(
            session.working_directory.as_deref(),
            &context.workspace_root,
        )
    }) {
        let key = format!("__host_chat_{:x}", Sha256::digest(session.id.as_bytes()));
        // Missing sessions should not repeatedly load the global revision sidecar.
        let present = super::storage::execute(
            &state,
            id,
            &context.workspace_root,
            "storage.get",
            &json!({"key":key}),
        )?;
        if present.is_null() {
            continue;
        }
        let versioned = super::storage::execute(
            &state,
            id,
            &context.workspace_root,
            "storage.readVersioned",
            &json!({"key":key}),
        )?;
        let value = versioned["value"].clone();
        if !value.is_null() {
            result.push((
                key,
                Some(session.id),
                value,
                versioned["revision"]
                    .as_str()
                    .ok_or("Missing contribution storage revision")?
                    .into(),
            ));
        }
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(result)
}
fn inventory_token(
    workspace: &Path,
    plugin_id: &str,
    values: &[(String, Option<String>, Value, String)],
) -> Result<String, String> {
    let principal = poem_plugins::identity::principal(workspace, plugin_id)?;
    let bytes = serde_json::to_vec(&(principal, values)).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
#[tauri::command]
pub async fn inspect_plugin_contributions(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Value, String> {
    let _guard = CONTRIBUTION_LOCK
        .lock()
        .map_err(|_| "Contribution lock poisoned")?;
    let (context, installed) = management_context(&state, &plugin_id)?;
    let values = contribution_values(state.clone(), &plugin_id, &context)?;
    let revision = installed
        .as_ref()
        .map(|plugin| super::fingerprint(plugin, &context));
    let enabled = installed
        .as_ref()
        .is_some_and(|plugin| super::ensure_enabled(plugin, &context).is_ok());
    let mut counts = json!({"pages":0,"panels":0,"cards":0,"actions":0});
    let mut groups = vec![];
    for (key, session, value, _) in &values {
        let kinds: &[&str] = if key == "__host_pages" {
            &["pages"]
        } else if key == ACTIONS_KEY {
            &["actions"]
        } else {
            &["panels", "cards"]
        };
        for kind in kinds {
            let entries = value[*kind].as_array().cloned().unwrap_or_default();
            counts[*kind] = json!(counts[*kind].as_u64().unwrap_or(0) + entries.len() as u64);
            if !entries.is_empty() {
                groups.push(json!({"kind":kind,"sessionId":session,"revision":value["revision"],"currentRevision":revision.as_deref()==value["revision"].as_str(),"entries":entries.iter().map(|entry|json!({"id":entry["id"],"title":entry["title"]})).collect::<Vec<_>>()}));
            }
        }
    }
    Ok(
        json!({"pluginId":plugin_id,"workspace":context.workspace_root,"installed":installed.is_some(),"enabled":enabled,"revision":revision,"snapshotToken":inventory_token(&context.workspace_root,&plugin_id,&values)?,"counts":counts,"groups":groups,"uninstallPreservesData":true,"publicStoragePreserved":true,"sessionScope":"all_existing_sessions_in_current_workspace"}),
    )
}
#[tauri::command]
pub async fn clear_plugin_contributions(
    plugin_id: String,
    kinds: Vec<String>,
    snapshot_token: String,
    state: State<'_, GuiState>,
) -> Result<Value, String> {
    if kinds.is_empty()
        || kinds
            .iter()
            .any(|kind| !["pages", "panels", "cards", "actions"].contains(&kind.as_str()))
    {
        return Err("Explicitly select pages, panels, cards or actions to clear".into());
    }
    let (before_context, installed_before) = management_context(&state, &plugin_id)?;
    if !before_context.allow_write {
        return Err("Plugin management write access denied".into());
    }
    if installed_before
        .as_ref()
        .is_some_and(|plugin| super::ensure_enabled(plugin, &before_context).is_ok())
    {
        return Err("Disable this plugin before clearing its saved contributions".into());
    }
    let _management = super::scheduler::shared().begin_management(&plugin_id)?;
    super::cancel_plugin_tasks(&plugin_id, state.clone()).await?;
    let _guard = CONTRIBUTION_LOCK
        .lock()
        .map_err(|_| "Contribution lock poisoned")?;
    let _chat = super::chat_workspace::LOCK
        .lock()
        .map_err(|_| "Chat contribution lock poisoned")?;
    let (context, installed) = management_context(&state, &plugin_id)?;
    if !context.allow_write {
        return Err("Plugin management write access denied".into());
    }
    if installed
        .as_ref()
        .is_some_and(|plugin| super::ensure_enabled(plugin, &context).is_ok())
    {
        return Err("Disable this plugin before clearing its saved contributions".into());
    }
    let values = contribution_values(state.clone(), &plugin_id, &context)?;
    if inventory_token(&context.workspace_root, &plugin_id, &values)? != snapshot_token {
        return Err("Saved contributions changed; inspect them again before clearing".into());
    }
    let mut removed = json!({"pages":0,"panels":0,"cards":0,"actions":0});
    let mut failures = vec![];
    let mut modified = 0;
    for (key, session, mut value, storage_revision) in values {
        let mut local = vec![];
        for kind in &kinds {
            if let Some(entries) = value.get_mut(kind).and_then(Value::as_array_mut) {
                if !entries.is_empty() {
                    local.push((kind.clone(), entries.len()));
                    entries.clear();
                }
            }
        }
        let selected_record = kinds
            .iter()
            .any(|kind| value.get(kind).is_some_and(Value::is_array));
        if !selected_record {
            continue;
        }
        if kinds.iter().any(|kind| kind == "panels") {
            if let Some(cards) = value.get_mut("cards").and_then(Value::as_array_mut) {
                for card in cards {
                    card["panelId"] = Value::Null;
                }
            }
        }
        let empty = ["pages", "panels", "cards", "actions"].iter().all(|kind| {
            value
                .get(*kind)
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
        });
        if local.is_empty() && !empty {
            continue;
        }
        let params = if empty {
            json!({"key":key,"expectedRevision":storage_revision,"remove":true})
        } else {
            json!({"key":key,"expectedRevision":storage_revision,"value":value})
        };
        let result = super::storage::execute(
            &state,
            &plugin_id,
            &context.workspace_root,
            "storage.compareAndSet",
            &params,
        )
        .and_then(|outcome| {
            if outcome["applied"].as_bool() == Some(true) {
                Ok(outcome)
            } else {
                Err("Contribution changed during cleanup; preserved the newer content".into())
            }
        });
        match result {
            Ok(_) => {
                modified += 1;
                for (kind, count) in local {
                    removed[&kind] = json!(removed[&kind].as_u64().unwrap_or(0) + count as u64);
                }
            }
            Err(error) => failures.push(json!({"sessionId":session,"error":error})),
        }
    }
    let result = json!({"pluginId":plugin_id,"workspace":context.workspace_root,"selectedKinds":kinds,"removed":removed,"modifiedRecords":modified,"failures":failures,"complete":failures.is_empty(),"publicStoragePreserved":true});
    let _ = state
        .app_handle
        .emit("plugin-contributions-cleared", result.clone());
    Ok(result)
}
#[tauri::command]
pub async fn load_plugin_workspace_actions(state: State<'_, GuiState>) -> Result<Value, String> {
    let config = super::config::active_config(&state)?;
    let context = super::config::cli_context_for_app_config(&config)?;
    let mut all = vec![];
    let mut diagnostics = vec![];
    let plugins = match poem_cli::runtime::discover_plugins_for_runtime(&context) {
        Ok(plugins) => plugins,
        Err(_error) => {
            // A malformed or unavailable optional plugin must not make the
            // native workspace-action restore command fail as a whole. Keep
            // the failure structured so the UI can identify the failing
            // restore interface instead of falling back to a vague warning.
            diagnostics.push(json!({"pluginId":"plugin-discovery","method":"load_plugin_workspace_actions","code":"plugin.discovery_failed"}));
            return Ok(
                json!({"workspace":context.workspace_root,"actions":all,"diagnostics":diagnostics}),
            );
        }
    };
    for plugin in plugins {
        if super::ensure_enabled(&plugin, &context).is_err() {
            continue;
        }
        // Only plugins that explicitly contribute to the chat workspace may
        // own workspace actions. LSP-only, skill-only and other built-in
        // plugins must not be probed through workspace.actions.list.
        let scopes =
            poem_plugins::host_contract::expand_declared_scopes(&plugin.manifest.permissions);
        if !scopes
            .iter()
            .any(|scope| scope == "host.workspace.contribute")
        {
            continue;
        }
        let revision = super::fingerprint(&plugin, &context);
        // Trusted UI restoration reads persisted actions without granting a
        // frame permission. It still rejects a changed source after lock waits.
        let entries = execute_actions_checked(
            &state,
            &plugin.manifest.id,
            &context.workspace_root,
            &revision,
            "workspace.actions.list",
            &json!({}),
            || {
                let (current, current_context) = super::plugin(&state, &plugin.manifest.id)?;
                super::ensure_enabled(&current, &current_context)?;
                if super::fingerprint(&current, &current_context) != revision {
                    return Err("Plugin changed during action restoration".into());
                }
                Ok(())
            },
        );
        collect_restored_actions(&plugin.manifest.id, entries, &mut all, &mut diagnostics);
    }
    Ok(json!({"workspace":context.workspace_root,"actions":all,"diagnostics":diagnostics}))
}
fn collect_restored_actions(
    id: &str,
    result: Result<Value, String>,
    all: &mut Vec<Value>,
    diagnostics: &mut Vec<Value>,
) {
    match result {
        Ok(Value::Array(entries)) => all.extend(entries),
        // Do not expose raw filesystem/provider errors or erase saved content.
        _ => {
            if diagnostics.len() < 128 {
                diagnostics.push(json!({"pluginId":id,"method":"workspace.actions.list","code":"plugin.contribution_unavailable"}));
            }
        }
    }
}
