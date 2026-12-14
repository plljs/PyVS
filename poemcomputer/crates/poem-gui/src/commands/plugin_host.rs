//! Versioned, permission-scoped host API for sandboxed plugin pages.
use super::config;
use crate::GuiState;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
    sync::Mutex,
};
use tauri::{Emitter, Manager, State};
#[path = "plugin_chat_workspace.rs"]
pub mod chat_workspace;
#[path = "plugin_host_errors.rs"]
pub mod errors;
#[path = "plugin_execution_diagnostics.rs"]
pub mod execution_diagnostics;
#[path = "plugin_host_policy.rs"]
pub mod policy;
#[path = "plugin_request_scheduler.rs"]
pub mod scheduler;
#[path = "plugin_host_storage.rs"]
mod storage;
#[path = "plugin_storage_migrations.rs"]
mod storage_migrations;
#[path = "plugin_host_tasks.rs"]
mod tasks;
#[path = "plugin_workspace.rs"]
pub mod workspace;
const SCOPES: &[&str] = poem_plugins::host_contract::SCOPES;
static GRANT_LOCK: Mutex<()> = Mutex::new(());
#[derive(Default, Serialize, Deserialize)]
struct GrantStore {
    grants: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    policies: BTreeMap<String, Vec<policy::Rule>>,
    #[serde(default)]
    legacy_permissions: BTreeMap<String, Vec<String>>,
}
fn required_scope(method: &str) -> Option<&'static str> {
    poem_plugins::host_contract::required_scope(method)
}
/// Aliases must be normalized before authorization so they cannot bypass resource rules.
fn normalize_component_request(
    method: String,
    mut params: Value,
) -> Result<(String, Value), String> {
    if !poem_plugins::host_contract::method_registered(&method) {
        return Err("Unknown plugin host method".into());
    }
    if !params.is_object() {
        return Err("Plugin request params must be an object".into());
    }
    // The native envelope injects correlation metadata before normalization.
    // Validate only business parameters, then restore the unchanged task ID.
    let request_id = params
        .as_object_mut()
        .and_then(|map| map.remove("_requestId"));
    if let Some(id) = &request_id {
        poem_plugins::host_contract::validate_task_request_id(
            id.as_str().ok_or("invalid task requestId type")?,
        )?;
    }
    let validation = poem_plugins::host_contract::validate_settings_params(&method, &params)
        .and_then(|()| poem_plugins::host_contract::validate_extension_params(&method, &params))
        .and_then(|()| poem_plugins::host_contract::validate_task_params(&method, &params))
        .and_then(|()| poem_plugins::host_contract::validate_mcp_params(&method, &params))
        .and_then(|()| poem_plugins::host_contract::validate_tool_params(&method, &params))
        .and_then(|()| poem_plugins::host_contract::validate_storage_params(&method, &params))
        .and_then(|()| poem_plugins::host_contract::validate_page_params(&method, &params))
        .and_then(|()| poem_plugins::host_contract::validate_chat_params(&method, &params))
        .and_then(|()| {
            poem_plugins::host_contract::validate_chat_workspace_params(&method, &params)
        })
        .and_then(|()| workspace::validate_action_params(&method, &params))
        .and_then(|()| workspace::validate_resource_params(&method, &params))
        .and_then(|()| poem_cli::plugin_commands::validate_params(&method, &params))
        .and_then(|()| storage_migrations::validate_params(&method, &params));
    if let Some(request_id) = request_id {
        params["_requestId"] = request_id;
    }
    validation.map_err(|reason| format!("invalid host request: {reason}"))?;
    if method == "navigation.external"
        || (method == "navigation.open"
            && params.get("mode").and_then(Value::as_str) == Some("external"))
    {
        params["mode"] = json!("external");
        return Ok(("navigation.external".into(), params));
    }
    let canonical = match method.as_str() {
        "skills.install" | "mcp.install" => "extensions.install",
        "skills.remove" | "mcp.remove" => "extensions.remove",
        "skills.enable" | "mcp.enable" => "extensions.enable",
        _ => return Ok((method, params)),
    };
    params["kind"] = json!(if method.starts_with("skills.") {
        "skill"
    } else {
        "mcp"
    });
    Ok((canonical.into(), params))
}
fn normalize_execution_request(method: String, params: Value) -> Result<(String, Value), String> {
    let (method, mut business) = normalize_component_request(method, params)?;
    // The outer task ledger owns correlation metadata. Native endpoints and
    // their strict validators must never receive transport-only fields.
    business
        .as_object_mut()
        .ok_or("Plugin request params must be an object")?
        .remove("_requestId");
    Ok((method, business))
}
fn describe_settings(value: &Value, prefix: &str, out: &mut Vec<Value>) {
    if let Some(map) = value.as_object() {
        for (key, value) in map {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            describe_settings(value, &path, out);
        }
    } else if !prefix.is_empty() {
        out.push(json!({"path":prefix,"type":if value.is_array(){"array"}else if value.is_boolean(){"boolean"}else if value.is_number(){"number"}else if value.is_null(){"nullable"}else{"string"},"sensitive":prefix.split('.').any(sensitive)||contains_sensitive(value)||prefix=="api_profiles","securityManaged":security_setting(prefix),"requiredWriteScopes":setting_write_scopes(prefix,value),"scopes":if prefix.starts_with("default_work_directory")||prefix.starts_with("memory_local_services"){vec!["user"]}else{vec!["user","workspace"]},"application":if prefix.starts_with("memory_local_services"){"restart"}else{"next_query"}}));
    }
}
pub async fn cancel_plugin_tasks(id: &str, state: State<'_, GuiState>) -> Result<(), String> {
    let id = id.trim();
    policy::cancel_pending_owner(&state, id);
    scheduler::shared().cancel_plugin(id);
    let sessions = tasks::cancel_owner(id);
    if state
        .runtime
        .active_query_context()
        .is_some_and(|query| sessions.contains(&query.session_id))
    {
        super::core::cancel_query(state.clone(), state.app_handle.clone())
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn sensitive(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace(['_', '-', '.'], "");
    matches!(
        key.as_str(),
        "env"
            | "headers"
            | "proxyauth"
            | "apikey"
            | "privatekey"
            | "accesskey"
            | "secretkey"
            | "token"
            | "password"
            | "authorization"
            | "cookie"
            | "credentials"
    ) || [
        "apikey",
        "accesstoken",
        "refreshtoken",
        "authtoken",
        "password",
        "credential",
        "authorization",
        "cookie",
        "secret",
    ]
    .iter()
    .any(|part| key.contains(part))
}
#[cfg(test)]
fn authorize_scope(requested: &[String], granted: &[String], scope: &str) -> Result<(), String> {
    if requested.iter().any(|s| s == scope) && granted.iter().any(|s| s == scope) {
        Ok(())
    } else {
        Err(format!("Permission required: {scope}"))
    }
}
/// Inspection permissions expose lifecycle metadata, not connection configuration
/// or provider stderr. Configuration requires the settings permission path.
fn plugin_mcp_metadata(mut servers: Vec<config::McpServer>) -> Vec<config::McpServer> {
    for server in &mut servers {
        server.command = None;
        server.url = None;
        server.detail = None;
    }
    servers
}
fn redact(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if sensitive(key) {
                    *value = Value::Null;
                } else {
                    redact(value)
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        _ => {}
    }
}
/// Public values such as trust roots are security-sensitive writes, not secrets.
fn setting_write_scopes(path: &str, value: &Value) -> Vec<&'static str> {
    let mut scopes = vec!["host.settings.write"];
    if path.split('.').any(sensitive) || contains_sensitive(value) || path == "api_profiles" {
        scopes.push("host.settings.secrets");
    }
    if security_setting(path) {
        scopes.push("host.security.manage");
    }
    scopes
}
fn security_setting(path: &str) -> bool {
    let root = path
        .split('.')
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
        .replace(['_', '-'], "");
    matches!(
        root.as_str(),
        "sandbox"
            | "pluginmarketplaceurl"
            | "pluginmarketplacepublickey"
            | "autopersistalwaysallowterminalcommands"
            | "attachmentaccessrestricted"
            | "permissionresponsetimeoutsecs"
            | "defaultshell"
            | "runtimepreferences"
            | "memorylocalservices"
            | "memorymode"
            | "memoryreader"
            | "memoryembedding"
            | "memoryvector"
            | "memoryscheduler"
            | "memorycrosssession"
            | "memorysourcepreferences"
            | "memorypreferencededup"
            | "nativememoryenabled"
            | "nativememorydirectory"
            | "automemoryenabled"
            | "automemorydirectory"
            | "workingdirectory"
            | "defaultworkdirectory"
            | "baseurl"
            | "proxyurl"
            | "provider"
    )
}
/// Reject deterministic invalid patches before endpoint preparation can create
/// a memory store. The persistence endpoint still validates its locked target.
fn preflight_plugin_settings_patch(
    updates: &Value,
    scope: &str,
    current: &config::AppConfig,
) -> Result<(), String> {
    let fields = updates
        .as_object()
        .ok_or("settings updates must be an object")?;
    if !matches!(scope, "user" | "workspace") {
        return Err("scope must be user or workspace".into());
    }
    if fields.contains_key("memory_local_services") && fields.len() != 1 {
        return Err("memory_local_services must be patched separately".into());
    }
    if fields.contains_key("default_work_directory") && scope != "user" && fields.len() != 1 {
        return Err("default_work_directory must be patched separately or in user scope".into());
    }
    let inherited = serde_json::to_value(current).map_err(|error| error.to_string())?;
    let mut candidate = json!({});
    poem_config::settings_patch::apply_with_base(&mut candidate, updates, &inherited)?;
    let mut editable = inherited;
    poem_config::settings_patch::merge(
        &mut editable,
        &poem_config::settings_patch::extract(&candidate),
    );
    let config: config::AppConfig =
        serde_json::from_value(editable).map_err(|error| error.to_string())?;
    if fields.contains_key("sandbox") {
        config::validate_unified_settings_value(&config, &json!({"sandbox":config.sandbox}))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}
fn secondary_permissions(method: &str, params: &Value) -> Vec<(&'static str, Value)> {
    let mut required = Vec::new();
    if method == "tools.call"
        && params
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.eq_ignore_ascii_case("Skill"))
    {
        required.push(("host.extensions.read", params.clone()));
    }
    if method == "storage.migrations.snapshot" {
        required.push(("host.storage.read", params.clone()));
    }
    if matches!(
        method,
        "storage.migrations.commit"
            | "storage.migrations.recover"
            | "storage.migrations.restoreBackup"
    ) && storage_migrations::keys(method, params).is_ok_and(|keys| !keys.is_empty())
    {
        required.push(("host.storage.write", params.clone()));
    }
    if method == "storage.migrations.releaseBackup" {
        required.push(("host.storage.migrate", params.clone()));
    }
    if method == "settings.read"
        && params.get("includeSecrets").and_then(Value::as_bool) == Some(true)
    {
        required.push(("host.settings.secrets", params.clone()));
    }
    if method == "settings.patch" {
        if let Some(updates) = params.get("updates").and_then(Value::as_object) {
            for (scope, predicate) in [
                ("host.settings.secrets", false),
                ("host.security.manage", true),
            ] {
                let selected: serde_json::Map<String, Value> = updates
                    .iter()
                    .filter(|(key, value)| {
                        if predicate {
                            security_setting(key)
                        } else {
                            sensitive(key) || contains_sensitive(value)
                        }
                    })
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                if !selected.is_empty() {
                    let mut request = params.clone();
                    request["updates"] = Value::Object(selected);
                    if updates.contains_key("default_work_directory")
                        || updates.contains_key("memory_local_services")
                    {
                        request["scope"] = json!("user");
                    }
                    required.push((scope, request));
                }
            }
        }
    }
    required
}
fn contains_sensitive(value: &Value) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(key, value)| sensitive(key) || contains_sensitive(value)),
        Value::Array(items) => items.iter().any(contains_sensitive),
        _ => false,
    }
}
fn text(params: &Value, key: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty() && s.len() <= 1_000_000)
        .map(str::to_owned)
        .ok_or_else(|| format!("Missing or invalid {key}"))
}
#[cfg(test)]
fn validate_mcp_read_request(method: &str, params: &Value) -> Result<(), String> {
    poem_plugins::host_contract::validate_mcp_params(method, params)
}
fn session_title(params: &Value, required: bool) -> Result<Option<String>, String> {
    match params.get("title") {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(title)) if !title.trim().is_empty() && title.chars().count() <= 200 => {
            Ok(Some(title.clone()))
        }
        _ => Err("Session title must be a non-empty string of at most 200 characters".into()),
    }
}
pub(super) fn plugin(
    state: &GuiState,
    id: &str,
) -> Result<(poem_plugins::DiscoveredPlugin, poem_cli::CliContext), String> {
    let config = config::active_config(state)?;
    let context = config::cli_context_for_app_config(&config)?;
    if poem_cli::plugin::plugin_recovery_pending(&context) {
        return Err(
            "Plugin store has an interrupted transaction; recover it before calling plugins".into(),
        );
    }
    let plugin = poem_cli::runtime::discover_plugins_for_runtime(&context)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.manifest.id == id)
        .ok_or("Plugin is not installed in this workspace")?;
    plugin
        .manifest
        .validate_host_compatibility(poem_cli::plugin::plugin_host_version())
        .map_err(|e| e.to_string())?;
    let installed =
        poem_cli::runtime::discover_plugins_for_runtime(&context).map_err(|e| e.to_string())?;
    poem_cli::runtime::validate_plugin_activation(&context, &installed, id)
        .map_err(|e| e.to_string())?;
    poem_plugins::service::validate_package_assets(&plugin).map_err(|e| e.to_string())?;
    Ok((plugin, context))
}
fn fingerprint(plugin: &poem_plugins::DiscoveredPlugin, context: &poem_cli::CliContext) -> String {
    format!(
        "{:x}",
        Sha256::digest(
            format!(
                "{}\0{}\0{:?}\0{}",
                poem_plugins::identity::workspace_key(&context.workspace_root)
                    .unwrap_or_else(|_| format!("unresolved:{}", uuid::Uuid::new_v4())),
                plugin.root_dir.display(),
                plugin.manifest,
                poem_cli::plugin::plugin_content_fingerprint(&plugin.root_dir)
                    .unwrap_or_else(|_| format!("unreadable:{}", uuid::Uuid::new_v4()))
            )
            .as_bytes()
        )
    )
}
fn requested(plugin: &poem_plugins::DiscoveredPlugin) -> Vec<String> {
    poem_plugins::host_contract::expand_declared_scopes(&plugin.manifest.permissions)
}
fn grant_path(state: &GuiState) -> Result<std::path::PathBuf, String> {
    Ok(state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("plugin-host-grants.json"))
}
fn read_grants(path: &Path) -> Result<GrantStore, String> {
    if !path.exists() {
        return Ok(GrantStore::default());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("Plugin grant store is too large".into());
    }
    let mut store: GrantStore = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    policy::normalize_store(&mut store);
    Ok(store)
}
fn granted(state: &GuiState, key: &str) -> Result<Vec<String>, String> {
    let _guard = GRANT_LOCK
        .lock()
        .map_err(|_| "Plugin grant lock poisoned")?;
    Ok(read_grants(&grant_path(state)?)?
        .grants
        .remove(key)
        .unwrap_or_default())
}
pub(super) fn permission_summary(
    state: &GuiState,
    plugin_id: &str,
) -> Result<(usize, usize, usize), String> {
    let (plugin, context) = plugin(state, plugin_id)?;
    let key = fingerprint(&plugin, &context);
    let _guard = GRANT_LOCK
        .lock()
        .map_err(|_| "Plugin grant lock poisoned")?;
    let store = read_grants(&grant_path(state)?)?;
    let declared = requested(&plugin).len();
    let granted = store.grants.get(&key).map_or(0, Vec::len);
    let rules = store.policies.get(&key).map_or(0, Vec::len);
    Ok((declared, granted, rules))
}
pub(super) fn ensure_enabled(
    plugin: &poem_plugins::DiscoveredPlugin,
    context: &poem_cli::CliContext,
) -> Result<(), String> {
    let source = plugin
        .root_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if context
        .runtime_config
        .project
        .enabled_plugins
        .iter()
        .any(|id| id == &plugin.manifest.id || id == source)
    {
        Ok(())
    } else {
        Err("Plugin is disabled".into())
    }
}
fn same_workspace(directory: Option<&str>, root: &Path) -> bool {
    directory.is_some_and(|directory| {
        let path = std::path::PathBuf::from(directory);
        path.canonicalize().unwrap_or(path)
            == root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
    })
}
fn check_session(state: &GuiState, id: &str, root: &Path) -> Result<(), String> {
    let session = state
        .runtime
        .session_handler
        .get_session(id)
        .ok_or("Session not found")?;
    if !same_workspace(session.working_directory.as_deref(), root) {
        return Err("Session belongs to another workspace".into());
    }
    Ok(())
}
#[tauri::command(async)]
pub fn describe_plugin_host(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Value, String> {
    let (plugin, context) = plugin(&state, &plugin_id)?;
    let key = fingerprint(&plugin, &context);
    Ok(
        json!({"apiVersion":1,"buildId":poem_cli::plugin::plugin_host_build_id(),"storageLimits":poem_plugins::storage::limits(),"pageLimits":{"maxPages":poem_plugins::host_contract::MAX_PLUGIN_PAGES,"maxHtmlUtf8Bytes":poem_plugins::host_contract::MAX_PLUGIN_PAGE_HTML_BYTES,"maxTitleCharacters":poem_plugins::host_contract::MAX_PLUGIN_PAGE_TITLE_CHARS,"maxCombinedEncodedBytes":1024*1024,"sharedWithPluginStorageQuota":true},"storageSchemaVersion":plugin.manifest.storage_schema_version,"taskAdmission":{"persistent":true,"windowMs":poem_plugins::task_ledger::WINDOW_MS,"requestIdFormat":"unix_ms:unique_nonce","payloadsPersisted":false,"maxActivePrincipals":poem_plugins::task_ledger::MAX_ACTIVE_PRINCIPALS,"maxGlobalShards":poem_plugins::task_ledger::MAX_GLOBAL_SHARDS,"maxGlobalReservedBytes":poem_plugins::task_ledger::MAX_GLOBAL_RESERVED_BYTES,"quotaScope":"app_data","reclamation":"expired_shards_on_admission_pressure"},"hostVersion":poem_cli::plugin::plugin_host_version(),"runtimeSecurity":{"page":"sandboxed_iframe","nativeProcesses":"host_user_processes","osSandbox":false,"stdioProcessLifetime":poem_mcp::stdio_process_lifetime(),"nativeStartup":"workspace_trust_and_live_stdio_execution_policy"},"supportedMcpProtocols":poem_mcp::SUPPORTED_PROTOCOLS,"mcpCatalogLimits":poem_mcp::catalog_pagination_limits(),"pluginId":plugin_id,"requested":requested(&plugin),"unsupportedPermissions":plugin.manifest.permissions.iter().filter(|scope|scope.starts_with("host.")&&!SCOPES.contains(&scope.as_str())&&!poem_plugins::host_contract::LEGACY_SCOPES.contains(&scope.as_str())).collect::<Vec<_>>(),"granted":granted(&state,&key)?,"methods":poem_plugins::host_contract::method_names(),"hostCapabilities":poem_plugins::host_contract::capabilities(),"workspace":context.workspace_root,"revision":key,"rules":policy::rules(&state,&key)?,"permissionMigration":policy::migration(&state,&key,&plugin.manifest.permissions)?,"permissionSessionId":policy::session_id(),"permissionLeases":{"maxDurationSeconds":2592000,"expiry":"cancels_cooperative_tasks_and_blocks_result_delivery","session":"current_application_process"},"permissionCatalog":policy::catalog()}),
    )
}
/// Called only by the trusted host permission editor, never exposed by the frame broker.
#[tauri::command(async)]
pub fn set_plugin_host_grants(
    plugin_id: String,
    scopes: Vec<String>,
    revision: Option<String>,
    expected_scopes: Option<Vec<String>>,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    let (plugin, context) = plugin(&state, &plugin_id)?;
    let requested = requested(&plugin);
    if scopes.len() > SCOPES.len() {
        return Err("Too many plugin permission scopes".into());
    }
    if scopes.iter().any(|scope| !requested.contains(scope)) {
        return Err("Plugin must declare each requested host permission in its manifest".into());
    }
    let _guard = GRANT_LOCK
        .lock()
        .map_err(|_| "Plugin grant lock poisoned")?;
    let path = grant_path(&state)?;
    let _disk_lock = poem_plugins::persistence::exclusive_lock(&path.with_extension("lock"))?;
    let mut store = read_grants(&path)?;
    let key = fingerprint(&plugin, &context);
    if revision.is_some_and(|r| r != key) {
        return Err("Plugin or workspace changed; reload permissions".into());
    }
    let previous = store.grants.get(&key).cloned().unwrap_or_default();
    if expected_scopes.is_some_and(|value| value != previous) {
        return Err("权限已被其他窗口修改，请重新加载后再保存".into());
    }
    let revoked = previous.iter().any(|scope| !scopes.contains(scope));
    store.grants.insert(key.clone(), scopes);
    if revoked {
        poem_plugins::persistence::revoke(&path, &key)?;
    }
    policy::write_store(&path, &store)?;
    drop(_disk_lock);
    drop(_guard);
    if revoked {
        policy::invalidate(&state, &plugin_id, &key);
    }
    let _ = state.app_handle.emit(
        "plugin-host-grants-changed",
        json!({"pluginId":plugin_id,"revoked":revoked}),
    );
    Ok(())
}
#[tauri::command]
pub async fn plugin_host_request(
    plugin_id: String,
    method: String,
    mut params: Option<Value>,
    expected_revision: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Value, errors::HostError> {
    let request_id = params
        .as_ref()
        .and_then(|p| p.get("_requestId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "{}:{}",
                poem_plugins::task_ledger::now_ms().unwrap_or_default(),
                uuid::Uuid::new_v4()
            )
        });
    let value = params.get_or_insert_with(|| json!({}));
    if let Some(map) = value.as_object_mut() {
        map.entry("_requestId").or_insert_with(|| json!(request_id));
    }
    let diagnostics = std::sync::Arc::new(Mutex::new(None::<(std::path::PathBuf, String, String)>));
    let started_ms = poem_plugins::task_ledger::now_ms().unwrap_or_default();
    let started = std::time::Instant::now();
    let execution_started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let error_method = method.clone();
    let error_request_id = request_id.clone();
    let mut result = plugin_host_request_inner(
        plugin_id,
        method,
        params,
        expected_revision,
        state,
        diagnostics.clone(),
        execution_started.clone(),
    )
    .await;
    if error_method == "tasks.status" {
        if let Ok(receipt) = &mut result {
            errors::sanitize_task_receipt(receipt);
        }
    }
    let context = diagnostics.lock().ok().and_then(|mut slot| slot.take());
    if let Some((root, principal, method)) = context {
        // Conservative unknown for failed mutations: authorization failure is also
        // possible, but this history must never encourage replaying side effects.
        let outcome = if result.is_ok() {
            poem_plugins::execution_diagnostics::Outcome::Succeeded
        } else if poem_plugins::host_contract::tracks_task(&method)
            && execution_started.load(std::sync::atomic::Ordering::Acquire)
        {
            poem_plugins::execution_diagnostics::Outcome::OutcomeUnknown
        } else if result
            .as_ref()
            .err()
            .is_some_and(|reason| reason.to_ascii_lowercase().contains("cancel"))
        {
            poem_plugins::execution_diagnostics::Outcome::Cancelled
        } else {
            poem_plugins::execution_diagnostics::Outcome::Failed
        };
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        static SLOTS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        if let Ok(permit) = SLOTS
            .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)))
            .clone()
            .try_acquire_owned()
        {
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if poem_plugins::execution_diagnostics::record(
                    &root,
                    &principal,
                    &request_id,
                    &method,
                    started_ms,
                    duration_ms,
                    outcome,
                )
                .is_err()
                {
                    eprintln!("Plugin diagnostics unavailable; operation result preserved");
                }
            });
        }
    }
    result.map_err(|reason| {
        errors::from_reason(
            &reason,
            &error_method,
            &error_request_id,
            execution_started.load(std::sync::atomic::Ordering::Acquire),
        )
    })
}
async fn plugin_host_request_inner(
    plugin_id: String,
    method: String,
    params: Option<Value>,
    expected_revision: Option<String>,
    state: State<'_, GuiState>,
    diagnostics: std::sync::Arc<Mutex<Option<(std::path::PathBuf, String, String)>>>,
    execution_started: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Value, String> {
    if method.len() > 80 {
        return Err("Invalid plugin method name length".into());
    }
    let (method, mut normalized) =
        normalize_component_request(method, params.unwrap_or_else(|| json!({})))?;
    if normalized.get("_requestId").is_none() {
        normalized["_requestId"] = json!(format!(
            "{}:{}",
            poem_plugins::task_ledger::now_ms()?,
            uuid::Uuid::new_v4()
        ));
    }
    // Restarted status reauthorization may carry the original migration payload.
    let max_request_bytes = if matches!(
        method.as_str(),
        "storage.migrations.commit" | "tasks.status"
    ) {
        8 * 1024 * 1024
    } else {
        2 * 1024 * 1024
    };
    let request_bytes =
        poem_plugins::host_contract::request_encoded_size(&normalized, max_request_bytes)?;
    let params = Some(normalized);
    let (installed, context) = plugin(&state, &plugin_id)?;
    if method != "tasks.cancel" {
        ensure_enabled(&installed, &context)?;
    }
    let identity = fingerprint(&installed, &context);
    validate_expected_revision(expected_revision.as_deref(), &identity)?;
    let value = params.clone().unwrap_or_else(|| json!({}));
    let ledger_root = state
        .app_handle
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("plugin-task-ledger");
    let principal = poem_plugins::identity::principal(&context.workspace_root, &plugin_id)?;
    if let Ok(mut slot) = diagnostics.lock() {
        *slot = Some((
            state
                .app_handle
                .path()
                .app_data_dir()
                .map_err(|e| e.to_string())?
                .join("plugin-execution-diagnostics"),
            principal.clone(),
            method.clone(),
        ));
    }

    let queued_generation = policy::generation(&state, &identity)?;
    let class = match method.as_str() {
        "tasks.cancel" | "chat.cancel" => scheduler::Class::Cancel,
        "tasks.status" => scheduler::Class::Status,
        _ => scheduler::Class::Execution,
    };
    let schedule_request = value
        .get("_requestId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let _execution_slot = scheduler::shared()
        .acquire_scoped(
            principal.clone(),
            schedule_request,
            class,
            request_bytes,
            method.clone(),
            scheduler::Scope {
                plugin_id: plugin_id.clone(),
                revocation_key: identity.clone(),
            },
        )
        .await?;
    scheduler::shared().ensure_execution_allowed(&plugin_id)?;
    let (current, current_context) = plugin(&state, &plugin_id)?;
    if fingerprint(&current, &current_context) != identity
        || policy::generation(&state, &identity).as_ref() != Ok(&queued_generation)
    {
        return Err(
            "Plugin context or permissions changed while queued; no operation was started".into(),
        );
    }
    if method != "tasks.cancel" {
        ensure_enabled(&current, &current_context)?;
    }
    if matches!(method.as_str(), "tasks.status" | "tasks.cancel") {
        let request_id = text(&value, "requestId")?;
        if method == "tasks.cancel" && scheduler::shared().cancel_queued(&principal, &request_id) {
            return Ok(
                json!({"requestId":request_id,"status":"cancelled_before_start","persistent":false}),
            );
        }
        if method == "tasks.status" {
            if let Some(queued_method) = scheduler::shared().queued_method(&principal, &request_id)
            {
                return Ok(
                    json!({"requestId":request_id,"method":queued_method,"status":"queued","persistent":false,"resultAvailable":false}),
                );
            }
        }
        if method == "tasks.status" {
            match tasks::authorization(&identity, &request_id) {
                Ok((original, params)) => {
                    authorize_receipt(&state, &plugin_id, &identity, &original, &params).await?
                }
                Err(_) => {
                    let record =
                        poem_plugins::task_ledger::lookup(&ledger_root, &principal, &request_id)?
                            .ok_or("Task not found in this workspace")?;
                    let original=value.get("originalRequest").ok_or("Persistent task metadata found; provide originalRequest {method,params} to reauthorize status; never automatically retry unknown outcomes")?;
                    let (original_method, mut original_params) = normalize_component_request(
                        text(original, "method")?,
                        original.get("params").cloned().unwrap_or_else(|| json!({})),
                    )?;
                    original_params["_requestId"] = json!(request_id);
                    let hash = poem_plugins::task_ledger::request_hash(&original_params)?;
                    if record.revision != format!("{:x}", Sha256::digest(identity.as_bytes()))
                        || record.method != original_method
                        || record.input_hash != hash
                    {
                        return Err("Task belongs to another revision or original request parameters do not match".into());
                    }
                    authorize_receipt(
                        &state,
                        &plugin_id,
                        &identity,
                        &original_method,
                        &original_params,
                    )
                    .await?;
                    let status = match record.status {
                        poem_plugins::task_ledger::Status::Succeeded => {
                            "completed_result_unavailable"
                        }
                        poem_plugins::task_ledger::Status::Failed => "failed_result_unavailable",
                        _ => "outcome_unknown",
                    };
                    return Ok(
                        json!({"requestId":request_id,"method":original_method,"status":status,"persistent":true,"resultAvailable":false,"outcomeUnknown":status!="completed_result_unavailable"}),
                    );
                }
            }
        }
        if method == "tasks.cancel" {
            execution_started.store(true, std::sync::atomic::Ordering::Release);
        }
        let receipt = tasks::inspect(
            &identity,
            &text(&value, "requestId")?,
            method == "tasks.cancel",
        )?;
        if method == "tasks.cancel" && should_cancel_chat_task(&receipt) {
            if let Some(session) = receipt["sessionId"].as_str() {
                if state
                    .runtime
                    .active_query_context()
                    .is_some_and(|query| query.session_id == session)
                {
                    super::core::cancel_query(state.clone(), state.app_handle.clone())
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        return Ok(if method == "tasks.cancel" {
            json!({"requestId":request_id,"status":receipt["status"]})
        } else {
            receipt
        });
    }
    let tracked = poem_plugins::host_contract::tracks_task(&method);
    let request_id = value
        .get("_requestId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let control = if tracked {
        let (control, previous) = tasks::begin_persisted(
            &plugin_id,
            &identity,
            &request_id,
            &method,
            &value,
            &ledger_root,
            &principal,
        )?;
        if let Some(previous) = previous {
            authorize_receipt(&state, &plugin_id, &identity, &method, &value).await?;
            execution_started.store(true, std::sync::atomic::Ordering::Release);
            return previous;
        }
        control
    } else {
        poem_tools::ToolExecutionControl::new()
    };
    let generation = policy::generation(&state, &identity)?;
    let authorities = std::sync::Arc::new(Mutex::new(Vec::<policy::Authorization>::new()));
    let execution = execute_request(
        plugin_id.clone(),
        method.clone(),
        params,
        state.clone(),
        control.clone(),
        identity.clone(),
        authorities.clone(),
        execution_started.clone(),
    );
    let mut result = tokio::select! {
        result=execution=>result,
        _=async {loop {if control.is_cancelled(){break;}if authorities.lock().map(|items|items.iter().any(|item|item.check().is_err())).unwrap_or(true){control.cancel();break;}if policy::generation(&state,&identity).as_ref()!=Ok(&generation){policy::invalidate(&state,&plugin_id,&identity);control.cancel();break;}tokio::time::sleep(std::time::Duration::from_millis(50)).await;}}=>Err("Cancellation requested; a started non-cooperative operation may have an unknown outcome; inspect state before retrying".into()),
        _=tokio::time::sleep(std::time::Duration::from_secs(600))=>{control.timeout();Err("Task deadline exceeded; cancellation requested; inspect state before retrying".into())},
    };
    let execution_succeeded = result.is_ok();
    if result.is_ok() {
        if let Err(error) = check_authorities(&authorities) {
            result = Err(format!(
                "{error}; a completed operation may have an unknown outcome; inspect state before retrying"
            ));
        }
    }
    // Revalidate before delivering asynchronous reads, even when a plugin was disabled
    // outside the permission editor. Self-removal/disable must retain their commit result.
    if result.is_ok() && !matches!(method.as_str(), "extensions.remove" | "extensions.enable") {
        if policy::generation(&state, &identity).as_ref() != Ok(&generation) {
            result = Err("Plugin permissions changed before result delivery".into());
        } else {
            if let Some(scope) = required_scope(&method) {
                if let Err(error) =
                    policy::recheck(&state, &plugin_id, &identity, scope, &method, &value)
                {
                    result = Err(error);
                }
            }
        }
    }
    if tracked {
        if let Err(error) = tasks::finish_persisted(
            &identity,
            &request_id,
            &result,
            execution_succeeded && result.is_err(),
        ) {
            result = Err(error);
        }
    }
    result
}
fn should_cancel_chat_task(receipt: &Value) -> bool {
    receipt["method"] == "chat.send" && receipt["status"] == "cancellation_requested"
}
fn validate_expected_revision(expected: Option<&str>, actual: &str) -> Result<(), String> {
    if expected.is_some_and(|revision| revision != actual) {
        return Err("Plugin page context changed; reopen the current plugin page before calling host methods".into());
    }
    Ok(())
}
#[cfg(test)]
mod page_revision_tests {
    #[test]
    fn stale_page_revision_is_rejected_before_admission() {
        assert!(super::validate_expected_revision(Some("old"), "current").is_err());
        assert!(super::validate_expected_revision(Some(""), "current").is_err());
        super::validate_expected_revision(Some("current"), "current").unwrap();
        super::validate_expected_revision(None, "current").unwrap();
    }
}
fn check_authorities(authorities: &Mutex<Vec<policy::Authorization>>) -> Result<(), String> {
    for item in authorities
        .lock()
        .map_err(|_| "Permission lease lock poisoned")?
        .iter()
    {
        item.check()?;
    }
    Ok(())
}
async fn authorize_receipt(
    state: &GuiState,
    id: &str,
    identity: &str,
    method: &str,
    params: &Value,
) -> Result<(), String> {
    let generation = policy::generation(state, identity)?;
    let mut authorities = vec![
        policy::authorize(
            state,
            id,
            required_scope(method).ok_or("Unknown task scope")?,
            method,
            params,
        )
        .await?,
    ];
    let secondary = secondary_permissions(method, params);
    for (scope, request) in &secondary {
        authorities.push(policy::authorize(state, id, scope, method, request).await?);
    }
    for (scope, request) in &secondary {
        policy::recheck(state, id, identity, scope, method, request)?;
    }
    policy::recheck(
        state,
        id,
        identity,
        required_scope(method).ok_or("Unknown task scope")?,
        method,
        params,
    )?;
    for authority in authorities {
        authority.check()?;
    }
    if policy::generation(state, identity)? != generation {
        return Err("Plugin permissions changed while authorizing receipt".into());
    }
    Ok(())
}
async fn execute_request(
    plugin_id: String,
    method: String,
    params: Option<Value>,
    state: State<'_, GuiState>,
    control: poem_tools::ToolExecutionControl,
    expected_identity: String,
    authorities: std::sync::Arc<Mutex<Vec<policy::Authorization>>>,
    execution_started: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Value, String> {
    if control.is_cancelled() {
        return Err("Plugin request cancelled before authorization".into());
    }
    let (method, mut params) =
        normalize_execution_request(method, params.unwrap_or_else(|| json!({})))?;
    let scope = required_scope(&method).ok_or("Unknown plugin host method")?;
    let (installed, mut context) = plugin(&state, &plugin_id)?;
    ensure_enabled(&installed, &context)?;
    if method == "documents.open" {
        if params
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| !matches!(kind, "pdf" | "file"))
        {
            return Err("Unknown document preview kind".into());
        }
        let path = workspace::document_path(&text(&params, "path")?, &context.workspace_root)?;
        params["path"] = json!(path.display().to_string());
        if params.get("sessionId").is_none_or(Value::is_null) {
            params["sessionId"] = json!(
                state
                    .runtime
                    .session_handler
                    .get_current_session()
                    .ok_or("Open a chat session first")?
                    .id
            );
        }
        check_session(
            &state,
            &text(&params, "sessionId")?,
            &context.workspace_root,
        )?;
    }
    if matches!(method.as_str(), "navigation.open" | "navigation.external") {
        params = workspace::navigation(&params)?;
    }
    if method == "workspace.actions.register" {
        workspace::action(&params)?;
    }
    if params.to_string().len() > 2 * 1024 * 1024 {
        return Err("Plugin request is too large".into());
    }
    if method == "pages.create" {
        validate_page(&params)?;
    }
    if method.starts_with("storage.migrations.") {
        storage_migrations::prepare(
            &state,
            &plugin_id,
            &context.workspace_root,
            installed.manifest.storage_schema_version,
            &method,
            &params,
        )?;
    }
    let initial_key = fingerprint(&installed, &context);
    if initial_key != expected_identity {
        return Err("Plugin or workspace changed before authorization".into());
    }
    for (extra_scope, _) in secondary_permissions(&method, &params) {
        if !requested(&installed)
            .iter()
            .any(|scope| scope == extra_scope)
        {
            return Err(format!(
                "Plugin manifest must declare {extra_scope} before changing protected settings"
            ));
        }
    }
    let permission_generation = policy::generation(&state, &initial_key)?;
    let authority = policy::authorize(&state, &plugin_id, scope, &method, &params).await?;
    authorities
        .lock()
        .map_err(|_| "Permission lease lock poisoned")?
        .push(authority);
    let (plugin, context_after) = plugin(&state, &plugin_id)?;
    ensure_enabled(&plugin, &context_after)?;
    if fingerprint(&plugin, &context_after) != initial_key {
        return Err("Plugin or workspace changed during permission request".into());
    }
    for (extra_scope, request) in secondary_permissions(&method, &params) {
        let authority =
            policy::authorize(&state, &plugin_id, extra_scope, &method, &request).await?;
        authorities
            .lock()
            .map_err(|_| "Permission lease lock poisoned")?
            .push(authority);
    }
    policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)?;
    for (extra_scope, request) in secondary_permissions(&method, &params) {
        policy::recheck(
            &state,
            &plugin_id,
            &initial_key,
            extra_scope,
            &method,
            &request,
        )?;
    }
    check_authorities(&authorities)?;
    if control.is_cancelled() {
        return Err("Plugin request cancelled before execution".into());
    }
    let config = config::active_config(&state)?;
    if method == "settings.patch" {
        preflight_plugin_settings_patch(
            params.get("updates").ok_or("updates must be an object")?,
            params
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("workspace"),
            &config,
        )?;
    }
    execution_started.store(true, std::sync::atomic::Ordering::Release);
    if method.starts_with("storage.migrations.") {
        return storage_migrations::execute(
            &state,
            &plugin_id,
            &context.workspace_root,
            installed.manifest.storage_schema_version,
            &method,
            &params,
            || {
                if control.is_cancelled() {
                    return Err("Plugin migration cancelled before commit".into());
                }
                check_authorities(&authorities)?;
                if policy::generation(&state, &initial_key)? != permission_generation {
                    return Err("Plugin permissions changed during migration approval".into());
                }
                policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)?;
                for (extra_scope, request) in secondary_permissions(&method, &params) {
                    policy::recheck(
                        &state,
                        &plugin_id,
                        &initial_key,
                        extra_scope,
                        &method,
                        &request,
                    )?;
                }
                Ok(())
            },
        );
    }
    if method.starts_with("workspace.panels.") || method.starts_with("chat.cards.") {
        return chat_workspace::execute(
            &state,
            &plugin_id,
            &context.workspace_root,
            &initial_key,
            &method,
            &params,
            || {
                if control.is_cancelled() {
                    return Err("Plugin contribution cancelled before commit".into());
                }
                check_authorities(&authorities)?;
                if policy::generation(&state, &initial_key)? != permission_generation {
                    return Err("Plugin permissions changed before contribution commit".into());
                }
                let (current, current_context) = self::plugin(&state, &plugin_id)?;
                ensure_enabled(&current, &current_context)?;
                if fingerprint(&current, &current_context) != initial_key {
                    return Err("Plugin or workspace changed before contribution commit".into());
                }
                policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)
            },
        );
    }
    match method.as_str() {
        "commands.register" | "commands.list" | "commands.remove" => {
            let result = poem_cli::plugin_commands::execute_checked(
                &context_after,
                &plugin,
                &method,
                &params,
                || {
                    if control.is_cancelled() {
                        return Err("Plugin command cancelled before commit".into());
                    }
                    check_authorities(&authorities)?;
                    if policy::generation(&state, &initial_key)? != permission_generation {
                        return Err("Plugin permissions changed before command commit".into());
                    }
                    let (current, current_context) = self::plugin(&state, &plugin_id)?;
                    ensure_enabled(&current, &current_context)?;
                    if fingerprint(&current, &current_context) != initial_key {
                        return Err("Plugin or workspace changed before command commit".into());
                    }
                    policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)?;
                    Ok(())
                },
            )?;
            if method != "commands.list" {
                super::plugin_catalog::notify_catalog_changed(&state).await?;
            }
            Ok(result)
        }
        "chat.exportMarkdown" | "chat.copy" => {
            let id = text(&params, "sessionId")?;
            check_session(&state, &id, &context.workspace_root)?;
            let messages = super::session::get_session_messages_by_id_blocking(
                &state.runtime.session_handler,
                &id,
            )
            .map_err(|e| e.to_string())?;
            let markdown = messages
                .iter()
                .map(|message| format!("## {}\n\n{}", message.role, message.content))
                .collect::<Vec<_>>()
                .join("\n\n");
            if markdown.len() > 4 * 1024 * 1024 {
                return Err("Chat export exceeds 4 MiB".into());
            }
            Ok(json!({"markdown":markdown}))
        }
        "chat.delete" => {
            let id = text(&params, "sessionId")?;
            check_session(&state, &id, &context.workspace_root)?;
            if state
                .runtime
                .active_query_context()
                .is_some_and(|q| q.session_id == id)
            {
                return Err("Cancel the running chat before deleting this session".into());
            }
            super::session::delete_session(id, state.clone(), state.app_handle.clone())
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "workspace.actions.register"
        | "workspace.actions.resolve"
        | "workspace.actions.list"
        | "workspace.actions.remove" => {
            if method == "workspace.actions.resolve"
                && params.get("revision").and_then(Value::as_str) != Some(initial_key.as_str())
            {
                return Err("Plugin changed; register this workspace action again".into());
            }
            workspace::execute_actions_checked(
                &state,
                &plugin_id,
                &context.workspace_root,
                &initial_key,
                &method,
                &params,
                || {
                    if control.is_cancelled() {
                        return Err("Plugin action cancelled before commit".into());
                    }
                    check_authorities(&authorities)?;
                    if policy::generation(&state, &initial_key)? != permission_generation {
                        return Err("Plugin permissions changed before action commit".into());
                    }
                    let (current, current_context) = self::plugin(&state, &plugin_id)?;
                    ensure_enabled(&current, &current_context)?;
                    if fingerprint(&current, &current_context) != initial_key {
                        return Err("Plugin or workspace changed before action commit".into());
                    }
                    policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)
                },
            )
        }
        "documents.open" => {
            let path = workspace::document_path(&text(&params, "path")?, &context.workspace_root)?;
            if params.get("kind").and_then(Value::as_str) == Some("pdf")
                && !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            {
                return Err("PDF preview requires a .pdf file".into());
            }
            let document = tauri::async_runtime::spawn_blocking(move || {
                super::file_actions::read_plugin_document(&path)
            })
            .await
            .map_err(|e| e.to_string())??;
            let mut preview = serde_json::to_value(document).map_err(|e| e.to_string())?;
            preview["sessionId"] = json!(text(&params, "sessionId")?);
            preview["workspace"] = json!(context.workspace_root);
            Ok(preview)
        }
        "navigation.open" | "navigation.external" => {
            let mut target = workspace::navigation(&params)?;
            target["workspace"] = json!(context.workspace_root);
            if target["mode"] == "external" {
                super::file_actions::open_web_link(
                    state.app_handle.clone(),
                    target["url"].as_str().unwrap().into(),
                )?;
            }
            Ok(target)
        }
        "pages.create" | "pages.list" | "pages.open" | "pages.remove" => execute_pages(
            &state,
            &plugin_id,
            &context,
            &initial_key,
            &method,
            &params,
            || {
                if control.is_cancelled() {
                    return Err("Plugin page cancelled before commit".into());
                }
                check_authorities(&authorities)?;
                if policy::generation(&state, &initial_key)? != permission_generation {
                    return Err("Plugin permissions changed before page commit".into());
                }
                let (current, current_context) = self::plugin(&state, &plugin_id)?;
                ensure_enabled(&current, &current_context)?;
                if fingerprint(&current, &current_context) != initial_key {
                    return Err("Plugin or workspace changed before page commit".into());
                }
                policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)
            },
        ),
        // A plugin reads and writes only its own settings file; the plugin id comes from the
        // page bridge, never from request parameters, so one plugin cannot reach another's.
        "pluginSettings.read" => {
            let values = poem_plugins::plugin_settings::read(&plugin_id)?;
            Ok(json!({"values":values}))
        }
        "pluginSettings.write" => {
            check_authorities(&authorities)?;
            if control.is_cancelled() {
                return Err("Plugin settings write cancelled before commit".into());
            }
            let values = params
                .get("values")
                .and_then(Value::as_object)
                .ok_or("values must be an object")?;
            let merged = poem_plugins::plugin_settings::write_from_plugin(&plugin_id, values)?;
            Ok(json!({"values":merged,"application":"restart"}))
        }
        "ui.settings" => {
            state
                .app_handle
                .emit("open-settings-modal", json!({"tab": text(&params,"tab")?}))
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "storage.get"
        | "storage.set"
        | "storage.remove"
        | "storage.readVersioned"
        | "storage.compareAndSet" => {
            storage::validate_public_key(&params)?;
            storage::execute_public_checked(
                &state,
                &plugin_id,
                &context.workspace_root,
                &method,
                &params,
                installed.manifest.storage_schema_version,
                || {
                    if control.is_cancelled() {
                        return Err("Plugin storage request cancelled before commit".into());
                    }
                    check_authorities(&authorities)?;
                    if policy::generation(&state, &initial_key)? != permission_generation {
                        return Err("Plugin permissions changed before storage commit".into());
                    }
                    let (current, current_context) = self::plugin(&state, &plugin_id)?;
                    ensure_enabled(&current, &current_context)?;
                    if fingerprint(&current, &current_context) != initial_key {
                        return Err("Plugin or workspace changed before storage commit".into());
                    }
                    policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)
                },
            )
        }
        "settings.describe" => {
            let snapshot = config::get_settings_config(
                Some(context.workspace_root.display().to_string()),
                state.clone(),
            )?;
            let value = serde_json::to_value(snapshot).map_err(|e| e.to_string())?;
            let selected = policy::select_settings(value, &params)?;
            let mut fields = Vec::new();
            describe_settings(
                selected.get("config").unwrap_or(&Value::Null),
                "",
                &mut fields,
            );
            Ok(
                json!({"fields":fields,"actions":["settings.read","settings.patch","ui.settings"],"arrayUpdates":"replace","runtimeApplication":"next_query","nativeProcessSandbox":"not_os_isolated"}),
            )
        }
        "settings.read" => {
            let mut result = serde_json::to_value(config::get_settings_config(
                Some(context.workspace_root.display().to_string()),
                state.clone(),
            )?)
            .map_err(|e| e.to_string())?;
            if params.get("includeSecrets").and_then(Value::as_bool) != Some(true) {
                redact(&mut result)
            }
            policy::select_settings(result, &params)
        }
        "settings.patch" => {
            let updates = params
                .get("updates")
                .filter(|v| v.is_object())
                .ok_or("updates must be an object")?
                .clone();
            let result = config::patch_settings(
                updates,
                params
                    .get("scope")
                    .and_then(Value::as_str)
                    .unwrap_or("workspace")
                    .into(),
                context.workspace_root.display().to_string(),
                state.clone(),
            )?;
            serde_json::to_value(result).map_err(|e| e.to_string())
        }
        "extensions.list" => {
            serde_json::to_value(super::plugin_catalog::list_plugin_catalog(state.clone()).await?)
                .map_err(|e| e.to_string())
        }
        "skills.list" => {
            serde_json::to_value(config::list_skills(state.clone())?).map_err(|e| e.to_string())
        }
        "skills.load" => {
            let id = text(&params, "id")?;
            let skill = load_checked_extension_skill(&state, &id)?;
            Ok(json!({"id":skill.name,"content":skill.injection,"source":skill.source_file}))
        }
        "extensions.install" => {
            let authority_app = state.app_handle.clone();
            let authority_id = plugin_id.clone();
            let authority_key = initial_key.clone();
            let authority_params = params.clone();
            let authority_method = method.clone();
            let authority_control = control.clone();
            let authority_leases = authorities.clone();
            let result = install_extension_component_checked(
                params
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("plugin")
                    .into(),
                text(&params, "source")?,
                params
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                state.clone(),
                move || {
                    let state = authority_app.state::<GuiState>();
                    if authority_control.is_cancelled() {
                        return Err("Plugin installation cancelled before commit".into());
                    }
                    check_authorities(&authority_leases)?;
                    if policy::generation(&state, &authority_key)? != permission_generation {
                        return Err("Plugin permissions changed before installation commit".into());
                    }
                    let (current, current_context) = self::plugin(&state, &authority_id)?;
                    ensure_enabled(&current, &current_context)?;
                    if fingerprint(&current, &current_context) != authority_key {
                        return Err("Plugin or workspace changed before installation commit".into());
                    }
                    policy::recheck(
                        &state,
                        &authority_id,
                        &authority_key,
                        scope,
                        &authority_method,
                        &authority_params,
                    )
                },
            )
            .await?;
            let package_id = result
                .lines()
                .find_map(|line| line.strip_prefix("id="))
                .map(str::to_owned);
            let catalog = super::plugin_catalog::list_plugin_catalog(state.clone()).await?;
            let package = catalog
                .items
                .into_iter()
                .find(|item| Some(item.id.as_str()) == package_id.as_deref());
            Ok(
                json!({"result":result,"packageId":package_id,"ownerPackageId":package_id,"package":package,"applyBoundary":"next_query"}),
            )
        }
        "extensions.remove" => {
            let authority_app = state.app_handle.clone();
            manage_extension_component_checked(
                text(&params, "kind")?,
                text(&params, "id")?,
                state.clone(),
                move || {
                    let state = authority_app.state::<GuiState>();
                    if control.is_cancelled() {
                        return Err("Plugin removal cancelled before commit".into());
                    }
                    check_authorities(&authorities)?;
                    if policy::generation(&state, &initial_key)? != permission_generation {
                        return Err("Plugin permissions changed before removal commit".into());
                    }
                    let (current, current_context) = self::plugin(&state, &plugin_id)?;
                    ensure_enabled(&current, &current_context)?;
                    if fingerprint(&current, &current_context) != initial_key {
                        return Err("Plugin or workspace changed before removal commit".into());
                    }
                    policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)
                },
            )
            .await
        }
        "extensions.enable" => {
            let authority_app = state.app_handle.clone();
            super::plugin_catalog::set_plugin_enabled_checked(
                text(&params, "kind")?,
                text(&params, "id")?,
                params
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or("enabled must be boolean")?,
                state.clone(),
                move || {
                    let state = authority_app.state::<GuiState>();
                    if control.is_cancelled() {
                        return Err("Plugin toggle cancelled before commit".into());
                    }
                    check_authorities(&authorities)?;
                    if policy::generation(&state, &initial_key)? != permission_generation {
                        return Err("Plugin permissions changed before toggle commit".into());
                    }
                    let (current, current_context) = self::plugin(&state, &plugin_id)?;
                    ensure_enabled(&current, &current_context)?;
                    if fingerprint(&current, &current_context) != initial_key {
                        return Err("Plugin or workspace changed before toggle commit".into());
                    }
                    policy::recheck(&state, &plugin_id, &initial_key, scope, &method, &params)
                },
            )
            .await?;
            Ok(Value::Null)
        }
        "mcp.list" => serde_json::to_value(plugin_mcp_metadata(
            super::mcp_runtime::current_mcp_status_for_context(&state, &context)?,
        ))
        .map_err(|e| e.to_string()),
        "mcp.connect" | "mcp.reconnect" => {
            let id = text(&params, "id")?;
            let reconnect = method == "mcp.reconnect";
            let runtime = state.runtime.mcp_runtime_for_context(&context)?;
            context.mcp_runtime = runtime.clone();
            let status_context = context.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if control.is_cancelled() {
                    return Err("Plugin request cancelled before MCP connection".into());
                }
                {
                    let mut owner = runtime.lock().map_err(|_| "MCP runtime lock poisoned")?;
                    if control.is_cancelled() {
                        return Err("Plugin request cancelled before MCP connection".into());
                    }
                    owner.sync_without_startup(&context);
                    if reconnect {
                        owner
                            .disconnect_for_context(&context, &id)
                            .map_err(|error| error.to_string())?;
                    }
                }
                poem_cli::mcp_runtime_controller::McpRuntimeController::connect_shared_provider(
                    &runtime,
                    &context,
                    &id,
                    &control.mcp_request_control(),
                )
                .map_err(|e| e.to_string())?;
                Ok::<_, String>(())
            })
            .await
            .map_err(|e| e.to_string())??;
            serde_json::to_value(plugin_mcp_metadata(
                super::mcp_runtime::current_mcp_status_for_context(&state, &status_context)?,
            ))
            .map_err(|e| e.to_string())
        }
        "mcp.disconnect" => {
            let id = text(&params, "id")?;
            let runtime = state.runtime.mcp_runtime_for_context(&context)?;
            let status_context = context.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let mut owner = runtime.lock().map_err(|_| "MCP runtime lock poisoned")?;
                if control.is_cancelled() {
                    return Err("Plugin request cancelled before MCP disconnection".into());
                }
                owner
                    .disconnect_for_context(&context, &id)
                    .map_err(|error| error.to_string())?;
                Ok::<_, String>(())
            })
            .await
            .map_err(|e| e.to_string())??;
            serde_json::to_value(plugin_mcp_metadata(
                super::mcp_runtime::current_mcp_status_for_context(&state, &status_context)?,
            ))
            .map_err(|e| e.to_string())
        }
        "agents.list" => serde_json::to_value(config::list_agent_configs(None, state.clone())?)
            .map_err(|e| e.to_string()),
        "chat.list" => serde_json::to_value(
            super::session::list_sessions_blocking(&state.runtime.session_handler)
                .into_iter()
                .filter(|session| {
                    same_workspace(
                        session.working_directory.as_deref(),
                        &context.workspace_root,
                    )
                })
                .collect::<Vec<_>>(),
        )
        .map_err(|e| e.to_string()),
        "workspace.current" => {
            let session = state
                .runtime
                .session_handler
                .get_current_session()
                .filter(|session| {
                    same_workspace(
                        session.working_directory.as_deref(),
                        &context.workspace_root,
                    )
                });
            Ok(
                json!({"directory":context.workspace_root,"sessionId":session.map(|session|session.id)}),
            )
        }
        "chat.get" => {
            let id = text(&params, "sessionId")?;
            check_session(&state, &id, &context.workspace_root)?;
            serde_json::to_value(
                super::session::list_sessions_blocking(&state.runtime.session_handler)
                    .into_iter()
                    .find(|session| session.id == id)
                    .ok_or("Session not found")?,
            )
            .map_err(|e| e.to_string())
        }
        "chat.rename" => {
            let id = text(&params, "sessionId")?;
            check_session(&state, &id, &context.workspace_root)?;
            let title = session_title(&params, true)?.ok_or("Missing session title")?;
            super::session::update_session_title(id, title, state.clone())
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "workspace.open" => {
            let id = text(&params, "sessionId")?;
            check_session(&state, &id, &context.workspace_root)?;
            Ok(json!({"id":id}))
        }
        "chat.messages" => {
            let id = text(&params, "sessionId")?;
            check_session(&state, &id, &context.workspace_root)?;
            serde_json::to_value(
                super::session::get_session_messages_by_id_blocking(
                    &state.runtime.session_handler,
                    &id,
                )
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
        }
        "chat.create" => serde_json::to_value(
            super::session::create_session(
                session_title(&params, false)?,
                None,
                Some(config.working_directory),
                state.clone(),
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string()),
        "chat.send" => {
            check_session(
                &state,
                &text(&params, "sessionId")?,
                &context.workspace_root,
            )?;
            let result = super::core::process_query(
                text(&params, "prompt")?,
                None,
                Some(text(&params, "sessionId")?),
                None,
                None,
                params
                    .get("apiProfileId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                params
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                state.clone(),
                state.app_handle.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;
            Ok(
                json!({"content":result,"sessionId":text(&params,"sessionId")?,"status":"completed"}),
            )
        }
        "chat.update" => {
            let session_id = text(&params, "sessionId")?;
            check_session(&state, &session_id, &context.workspace_root)?;
            let message_id = text(&params, "messageId")?;
            let body = text(&params, "text")?;
            let done = params.get("done").and_then(Value::as_bool).unwrap_or(true);
            let tool_uses = params.get("tools").and_then(Value::as_array).map(|tools| {
                tools
                    .iter()
                    .enumerate()
                    .map(|(index, tool)| {
                        let success = tool.get("success").and_then(Value::as_bool).unwrap_or(true);
                        poem_gui_core::session::ToolResultData {
                            tool_use_id: Some(format!("{message_id}-t{index}")),
                            tool_name: tool
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            result: tool.get("result").cloned().unwrap_or(Value::Null),
                            success,
                            error: None,
                            status: Some(if success { "completed" } else { "failed" }.into()),
                            input: tool.get("input").cloned(),
                            progress: Vec::new(),
                            images: Vec::new(),
                        }
                    })
                    .collect::<Vec<_>>()
            });
            // Check "written by this plugin" and change the message in one locked step, so a message
            // removed or changed meanwhile is never resurrected or overwritten with a stale copy.
            let changed = state.runtime.session_handler.update_message_in_session(
                &session_id,
                &message_id,
                |message| message.source.as_deref() == Some(plugin_id.as_str()),
                |message| {
                    message.content = body.clone();
                    message.content_blocks =
                        vec![poem_protocol::ContentBlock::Text { text: body.clone() }];
                    message.status = if done { "complete" } else { "streaming" }.into();
                    if let Some(tool_uses) = tool_uses {
                        message.process_items = tool_uses
                            .iter()
                            .cloned()
                            .map(|tool| poem_gui_core::session::ProcessItemData::Tool { tool })
                            .collect();
                        message.tool_use = tool_uses.last().cloned();
                        message.tool_uses = tool_uses;
                    }
                },
            )?;
            if !changed {
                return Err("Message not found or not written by this plugin".into());
            }
            // A plugin that stops mid-stream (crash, or it never sends done) must not leave a message
            // "typing" forever: each update bumps a version, and the delayed settle acts only if no
            // newer update arrived.
            let version = bump_stream_version(&session_id, &message_id, done);
            if !done {
                let (settle_session, settle_id, settle_handler, settle_app) = (
                    session_id.clone(),
                    message_id.clone(),
                    state.runtime.session_handler.clone(),
                    state.app_handle.clone(),
                );
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                    if current_stream_version(&settle_session, &settle_id) != Some(version) {
                        return;
                    }
                    let _ = settle_handler.update_message_in_session(
                        &settle_session,
                        &settle_id,
                        |message| message.status == "streaming",
                        |message| message.status = "complete".into(),
                    );
                    forget_stream_version(&settle_session, &settle_id);
                    let _ = settle_app.emit(
                        "session-messages-changed",
                        json!({"sessionId": settle_session}),
                    );
                });
            }
            let _ = state
                .app_handle
                .emit("session-messages-changed", json!({"sessionId": session_id}));
            Ok(json!({"messageId": message_id, "sessionId": session_id}))
        }
        "chat.append" => {
            let session_id = text(&params, "sessionId")?;
            check_session(&state, &session_id, &context.workspace_root)?;
            let body = text(&params, "text")?;
            // Never write into a turn the model is producing: ordering would interleave.
            // The exception is a turn this very plugin has claimed: that turn is waiting for the
            // plugin's own reply, so its writes are the point rather than an interleaving.
            let claimed_by_this_plugin =
                super::plugin_chat_takeover::is_claimed_by(&session_id, &plugin_id);
            if !claimed_by_this_plugin
                && state
                    .runtime
                    .active_query_context()
                    .is_some_and(|q| q.session_id == session_id)
            {
                return Err(
                    "A reply is being generated in this session; try again when it finishes".into(),
                );
            }
            let now = chrono::Utc::now().timestamp_millis();
            let message_id = uuid::Uuid::new_v4().to_string();
            let tools = params
                .get("tools")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let tool_uses = tools
                .iter()
                .enumerate()
                .map(|(index, tool)| {
                    let success = tool.get("success").and_then(Value::as_bool).unwrap_or(true);
                    poem_gui_core::session::ToolResultData {
                        tool_use_id: Some(format!("{message_id}-t{index}")),
                        tool_name: tool
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        result: tool.get("result").cloned().unwrap_or(Value::Null),
                        success,
                        error: None,
                        status: Some(if success { "completed" } else { "failed" }.into()),
                        input: tool.get("input").cloned(),
                        progress: Vec::new(),
                        images: Vec::new(),
                    }
                })
                .collect::<Vec<_>>();
            let message = poem_gui_core::session::MessageData {
                // Shown in the chat only: the model's own history comes from its context snapshot, so
                // a plugin's words are never replayed to the model as something it said.
                is_meta: false,
                skill_context: Vec::new(),
                id: message_id.clone(),
                role: "assistant".into(),
                content: body.clone(),
                content_blocks: vec![poem_protocol::ContentBlock::Text { text: body }],
                timestamp: now,
                status: "complete".into(),
                thinking: None,
                process_items: tool_uses
                    .iter()
                    .cloned()
                    .map(|tool| poem_gui_core::session::ProcessItemData::Tool { tool })
                    .collect(),
                tool_use: tool_uses.last().cloned(),
                tool_uses,
                source: Some(plugin_id.clone()),
            };
            state
                .runtime
                .session_handler
                .add_message_to_session(&session_id, message)?;
            let _ = state
                .app_handle
                .emit("session-messages-changed", json!({"sessionId": session_id}));
            Ok(json!({"messageId": message_id, "sessionId": session_id}))
        }
        "chat.cancel" => {
            let id = text(&params, "sessionId")?;
            check_session(&state, &id, &context.workspace_root)?;
            if state
                .runtime
                .active_query_context()
                .is_some_and(|query| query.session_id == id)
            {
                super::core::cancel_query(state.clone(), state.app_handle.clone())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok(Value::Null)
        }
        "tools.describe" => {
            let servers = plugin_mcp_metadata(super::mcp_runtime::current_mcp_status_for_context(
                &state, &context,
            )?);
            let complete = servers
                .iter()
                .all(|server| server.disabled || server.status == "connected");
            Ok(
                json!({"complete":complete,"discoveryState":if complete {"connected_catalog"} else {"on_demand_servers_not_discovered"},"servers":servers,"listMethod":"tools.list","discoverMethod":"mcp.connect"}),
            )
        }
        "mcp.resources.list"
        | "mcp.resources.read"
        | "mcp.resources.templates"
        | "mcp.prompts.list"
        | "mcp.prompts.get" => {
            // normalize_component_request validated these parameters before
            // permission prompts and again before execution. Do not allocate a
            // second cloned argument map merely to repeat that validation.
            let id = text(&params, "id")?;
            context.mcp_runtime = state.runtime.mcp_runtime_for_context(&context)?;
            tauri::async_runtime::spawn_blocking(move|| {
                let runtime=context.mcp_runtime.clone();
                {runtime.lock().map_err(|_|"MCP runtime lock poisoned")?.sync_without_startup(&context);}
                let provider=poem_cli::mcp_runtime_controller::McpRuntimeController::connect_shared_provider(&runtime,&context,&id,&control.mcp_request_control()).map_err(|e|e.to_string())?;
                match method.as_str() {
                    "mcp.resources.list"=>Ok(json!(provider.list_resources_with_control(&control.mcp_request_control()).map_err(|e|e.to_string())?.into_iter().map(|r|json!({"uri":r.uri,"name":r.name,"mimeType":r.mime_type,"description":r.description})).collect::<Vec<_>>())),
                    "mcp.resources.templates"=>Ok(json!(provider.list_resource_templates_with_control(&control.mcp_request_control()).map_err(|e|e.to_string())?.into_iter().map(|r|json!({"uriTemplate":r.uri_template,"name":r.name,"mimeType":r.mime_type,"description":r.description})).collect::<Vec<_>>())),
                    "mcp.resources.read"=>Ok(json!(provider.read_resource_contents_with_control(&text(&params,"uri")?,&control.mcp_request_control()).map_err(|e|e.to_string())?.into_iter().map(|r|json!({"uri":r.uri,"mimeType":r.mime_type,"text":r.text,"blob":r.blob})).collect::<Vec<_>>())),
                    "mcp.prompts.list"=>Ok(json!(provider.list_prompts_metadata_with_control(&control.mcp_request_control()).map_err(|e|e.to_string())?.into_iter().map(|r|json!({"name":r.name,"description":r.description,"arguments":r.arguments.into_iter().map(|a|json!({"name":a.name,"description":a.description,"required":a.required})).collect::<Vec<_>>()})).collect::<Vec<_>>())),
                    "mcp.prompts.get"=>{let args=serde_json::from_value(params.get("arguments").cloned().unwrap_or_else(||json!({}))).map_err(|e|e.to_string())?;let result=provider.get_prompt_result_with_control(&text(&params,"name")?,&args,&control.mcp_request_control()).map_err(|e|e.to_string())?;poem_mcp::registry::validate_prompt_result(&result).map_err(|e|e.to_string())?;Ok(result)},
                    _=>Err("Unknown MCP operation".into())
                }
            }).await.map_err(|e|e.to_string())?
        }
        "tools.list" => {
            context.mcp_runtime = state.runtime.mcp_runtime_for_context(&context)?;
            context.mcp_inspection_only = true;
            // Catalog inspection belongs to the captured workspace, not the
            // independently changing foreground chat selection.
            let session =
                poem_protocol::SessionId::new("plugin-host-catalog").map_err(|e| e.to_string())?;
            tauri::async_runtime::spawn_blocking(move || {
                poem_cli::runtime::plugin_host_tool_schemas(&context, &session)
                    .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        }
        "tools.call" => {
            let session_id = text(&params, "sessionId")?;
            check_session(&state, &session_id, &context.workspace_root)?;
            let session =
                poem_protocol::SessionId::new(session_id.clone()).map_err(|e| e.to_string())?;
            context.mcp_runtime = state.runtime.mcp_runtime_for_context(&context)?;
            context.agent_worker_name = Some(format!("plugin:{plugin_id}"));
            let callback = super::core::gui_permission_callback(
                state.app_handle.clone(),
                state.runtime.clone(),
                session_id,
                config.working_directory,
                config.permission_response_timeout_secs,
                Default::default(),
            );
            poem_gui_core::query::install_gui_permission_resolvers(
                &mut context,
                &state.runtime,
                &session,
                Some(callback),
            );
            let name = text(&params, "name")?;
            let input = params.get("input").cloned().unwrap_or_else(|| json!({}));
            tauri::async_runtime::spawn_blocking(move || {
                poem_cli::runtime::execute_plugin_host_tool_with_control(
                    &context, &session, &name, input, &control,
                )
                .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        }
        _ => Err("Unknown plugin host method".into()),
    }
}
/// Latest `chat.update` version per (session, message), so a stalled stream can be settled. Versions
/// come from one process-wide counter, so a version is never reused after an entry is evicted.
fn stream_versions() -> &'static Mutex<std::collections::HashMap<(String, String), u64>> {
    static VERSIONS: std::sync::OnceLock<Mutex<std::collections::HashMap<(String, String), u64>>> =
        std::sync::OnceLock::new();
    VERSIONS.get_or_init(Mutex::default)
}
fn bump_stream_version(session: &str, message: &str, done: bool) -> u64 {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let mut map = stream_versions().lock().unwrap_or_else(|e| e.into_inner());
    let key = (session.to_owned(), message.to_owned());
    if done {
        map.remove(&key);
        return 0;
    }
    let version = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Bounded: drop the oldest entries (smallest version) rather than everything, so live streams of
    // other plugins keep their settle timers.
    while map.len() >= 256 {
        let Some(oldest) = map.iter().min_by_key(|(_, v)| **v).map(|(k, _)| k.clone()) else {
            break;
        };
        map.remove(&oldest);
    }
    map.insert(key, version);
    version
}
fn current_stream_version(session: &str, message: &str) -> Option<u64> {
    stream_versions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(session.to_owned(), message.to_owned()))
        .copied()
}
fn forget_stream_version(session: &str, message: &str) {
    stream_versions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(session.to_owned(), message.to_owned()));
}
fn saved_pages(
    state: &GuiState,
    id: &str,
    context: &poem_cli::CliContext,
    revision: &str,
) -> Result<Vec<Value>, String> {
    let saved = storage::execute(
        state,
        id,
        &context.workspace_root,
        "storage.get",
        &json!({"key":"__host_pages"}),
    )?;
    parse_saved_pages(&saved, revision)
}
fn parse_saved_pages(saved: &Value, revision: &str) -> Result<Vec<Value>, String> {
    if saved.get("revision").and_then(Value::as_str) != Some(revision) {
        return Ok(vec![]);
    }
    let pages = saved
        .get("pages")
        .and_then(Value::as_array)
        .ok_or("Invalid stored plugin page list; existing data was preserved")?;
    if pages.len() > poem_plugins::host_contract::MAX_PLUGIN_PAGES {
        return Err("Stored plugin page limit exceeded".into());
    }
    let mut ids = std::collections::HashSet::new();
    pages
        .iter()
        .map(|page| {
            let page = validate_page(page)?;
            if !ids.insert(page["id"].as_str().unwrap().to_owned()) {
                return Err(
                    "Invalid duplicate stored plugin page id; existing data was preserved".into(),
                );
            }
            Ok(page)
        })
        .collect()
}
fn execute_pages(
    state: &GuiState,
    id: &str,
    context: &poem_cli::CliContext,
    revision: &str,
    method: &str,
    params: &Value,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    for _ in 0..8 {
        check()?;
        let snapshot = storage::execute(
            state,
            id,
            &context.workspace_root,
            "storage.readVersioned",
            &json!({"key":"__host_pages"}),
        )?;
        let mut pages = parse_saved_pages(&snapshot["value"], revision)?;
        if method == "pages.list" {
            return Ok(json!(pages));
        }
        let page_id = text(params, "id")?;
        validate_page_id(&page_id)?;
        let result = if method == "pages.create" {
            let page = validate_page(params)?;
            pages.retain(|page| page["id"] != page_id);
            if pages.len() >= poem_plugins::host_contract::MAX_PLUGIN_PAGES {
                return Err("A plugin may persist at most 16 pages".into());
            }
            pages.push(page.clone());
            page
        } else {
            let page = pages
                .iter()
                .find(|page| page["id"] == page_id)
                .cloned()
                .ok_or("Plugin page does not exist")?;
            if method == "pages.open" {
                return Ok(page);
            }
            if method != "pages.remove" {
                return Err("Unknown page operation".into());
            }
            pages.retain(|page| page["id"] != page_id);
            page
        };
        let (installed, current) = plugin(state, id)?;
        ensure_enabled(&installed, &current)?;
        if fingerprint(&installed, &current) != revision {
            return Err("Plugin contribution revision changed before commit".into());
        }
        let next = json!({"revision":revision,"pages":pages});
        // All pages share one atomic record. Account for JSON escaping and the
        // revision envelope before attempting to replace existing data.
        poem_plugins::host_contract::request_encoded_size(&next,1024*1024).map_err(|_|"Combined saved page data exceeds the 1 MiB encoded page budget; existing pages were preserved")?;
        let outcome = storage::execute_checked(
            state,
            id,
            &context.workspace_root,
            "storage.compareAndSet",
            &json!({"key":"__host_pages","expectedRevision":snapshot["revision"],"value":next}),
            &check,
        )?;
        if outcome["applied"].as_bool() == Some(true) {
            let _=state.app_handle.emit("plugin-pages-changed",json!({"pluginId":id,"workspace":context.workspace_root,"revision":revision,"method":method,"pageId":page_id}));
            return Ok(result);
        }
    }
    Err("Plugin pages changed repeatedly; retry this operation".into())
}
/// Trusted workbench restoration. Frames cannot invoke native commands directly.
#[tauri::command(async)]
pub fn load_plugin_saved_pages(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<Value>, String> {
    let (installed, context) = plugin(&state, &plugin_id)?;
    ensure_enabled(&installed, &context)?;
    if !requested(&installed)
        .iter()
        .any(|scope| scope == "host.pages")
    {
        return Ok(vec![]);
    }
    saved_pages(
        &state,
        &plugin_id,
        &context,
        &fingerprint(&installed, &context),
    )
}
fn validate_page_id(id: &str) -> Result<(), String> {
    poem_plugins::host_contract::validate_page_id(id)
}
fn validate_page(params: &Value) -> Result<Value, String> {
    poem_plugins::host_contract::validate_page_params("pages.create", params)?;
    Ok(json!({"id":params["id"],"title":params["title"],"html":params["html"]}))
}
pub(super) fn editable_mcp_source(path: &Path, workspace: &Path) -> bool {
    let mut allowed = poem_config::loader::editable_settings_files(workspace);
    allowed.extend([
        workspace.join(".mcp.json"),
        workspace.join(".poem/mcp.json"),
    ]);
    if let Some(home) = config::get_config_path().parent() {
        allowed.push(home.join("mcp.json"));
        allowed.push(home.join(".mcp.json"));
    }
    allowed
        .into_iter()
        .any(|candidate| candidate.canonicalize().ok().as_deref() == Some(path))
}
fn remove_mcp_document(bytes: &[u8], id: &str) -> Result<Value, String> {
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("MCP source exceeds 2 MiB".into());
    }
    let mut value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let servers = value
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or("MCP source is not a writable mcpServers document")?;
    if servers.remove(id).is_none() {
        return Err(
            "MCP entry is inherited or managed elsewhere; remove it from its owning source".into(),
        );
    }
    Ok(value)
}

/// Use the same lock and activation revisions as every cooperative settings
/// writer. A separate read/write could otherwise discard concurrent edits or
/// restore an old MCP lease after a remove/re-add of identical configuration.
#[cfg(test)]
fn remove_mcp_source_atomic(path: &Path, id: &str, backup: &Path) -> Result<(), String> {
    remove_mcp_source_atomic_checked(path, id, backup, || Ok(()))
}
fn remove_mcp_source_atomic_checked(
    path: &Path,
    id: &str,
    backup: &Path,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    check()?;
    poem_config::commands::mutate_json_config_atomic(path, |root| {
        let invalid = |reason: String| poem_config::ConfigError::InvalidField {
            field: "mcpServers".into(),
            reason,
        };
        check().map_err(invalid)?;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes))
            .map_err(|error| invalid(error.to_string()))?;
        let mut next = remove_mcp_document(&bytes, id).map_err(invalid)?;
        let mut expected = Value::Object(root.clone());
        let expected_servers = expected
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| invalid("MCP source is not a writable mcpServers document".into()))?;
        if expected_servers.remove(id).is_none() || expected != next {
            return Err(invalid(
                "MCP source changed while preparing removal; reload it before retrying".into(),
            ));
        }
        check().map_err(invalid)?;
        poem_config::private_file::write_atomic(backup, &bytes)
            .map_err(|error| invalid(error.to_string()))?;
        *root = next.as_object_mut().expect("validated MCP root").clone();
        Ok(())
    })
    .map_err(|error| error.to_string())
}
/// Remove a standalone contribution without deleting other package contents.
#[tauri::command]
pub async fn manage_extension_component(
    kind: String,
    id: String,
    state: State<'_, GuiState>,
) -> Result<Value, String> {
    manage_extension_component_checked(kind, id, state, || Ok(())).await
}
async fn manage_extension_component_checked(
    kind: String,
    id: String,
    state: State<'_, GuiState>,
    check: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<Value, String> {
    check()?;
    let catalog = super::plugin_catalog::list_plugin_catalog(state.clone()).await?;
    check()?;
    if let Some(owner) = catalog.items.iter().find(|owner| {
        owner
            .children
            .iter()
            .any(|child| child.kind == kind && child.id == id)
    }) {
        return Err(format!(
            "Component is owned by package '{}'; manage that package with extensions.remove('plugin', packageId) instead",
            owner.id
        ));
    }
    let item = catalog
        .items
        .into_iter()
        .find(|i| i.kind == kind && i.id == id)
        .ok_or("Extension is not a standalone installed component")?;
    if kind == "plugin" {
        if !item.manage_supported {
            return Err("Import an external package before removing it".into());
        }
        return Ok(
            json!({"result":config::manage_plugin_checked("remove".into(),Some(id),None,state.clone(),check).await?}),
        );
    }
    if item.origin != "third_party" || !item.toggle_supported {
        return Err("Bundled or package-owned contributions must be managed by their owner".into());
    }
    let source = item.source.ok_or("Extension source is unavailable")?;
    let path = Path::new(&source)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err("Extension source is not a file".into());
    }
    let backup = path.with_file_name(format!(
        "{}.poem-backup-{}",
        path.file_name().unwrap().to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    if kind == "skill" {
        let config = config::active_config(&state)?;
        let skill = config::discover_runtime_poem_skills(&config)?
            .into_iter()
            .find(|skill| skill.name == item.runtime_id)
            .ok_or("Skill not found")?;
        if matches!(
            skill.scope,
            poem_skills::SkillScope::System | poem_skills::SkillScope::Admin
        ) || matches!(
            skill.loaded_from,
            poem_skills::SkillLoadedFrom::Plugin | poem_skills::SkillLoadedFrom::Mcp
        ) {
            return Err("This skill is managed by its owning source".into());
        }
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            return Err("Unsupported skill source".into());
        }
        remove_skill_source_checked(&path, &backup, &check)?;
    } else if kind == "mcp" {
        let active = config::active_config(&state)?;
        if !editable_mcp_source(&path, Path::new(&active.working_directory)) {
            return Err("MCP source is managed or external; manage its owning source or import a local package".into());
        }
        remove_mcp_source_atomic_checked(&path, &item.runtime_id, &backup, &check)?;
        let config = config::active_config(&state)?;
        let context = config::cli_context_for_app_config(&config)?;
        state
            .runtime
            .mcp_runtime_for_context(&context)?
            .lock()
            .map_err(|_| "MCP runtime lock poisoned")?
            .sync_without_startup(&context);
    } else {
        return Err("Unsupported component kind".into());
    }
    super::plugin_catalog::notify_catalog_changed(&state).await?;
    Ok(json!({"removed":id,"backup":backup}))
}
fn remove_skill_source_checked(
    path: &Path,
    backup: &Path,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    check()?;
    std::fs::rename(path, backup).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revoked_component_removal_preserves_skill_and_mcp_sources() {
        let temp = tempfile::tempdir().unwrap();
        let skill = temp.path().join("skill.md");
        let skill_backup = temp.path().join("skill.backup");
        std::fs::write(&skill, "# Skill").unwrap();
        assert!(
            remove_skill_source_checked(&skill, &skill_backup, || Err("permission expired".into()))
                .unwrap_err()
                .contains("expired")
        );
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), "# Skill");
        assert!(!skill_backup.exists());
        let path = temp.path().join("mcp.json");
        let backup = temp.path().join("mcp.backup");
        let original =
            json!({"mcpServers":{"target":{"command":"node"},"other":{"command":"python"}}})
                .to_string();
        std::fs::write(&path, &original).unwrap();
        let checks = std::cell::Cell::new(0);
        let result = remove_mcp_source_atomic_checked(&path, "target", &backup, || {
            checks.set(checks.get() + 1);
            if checks.get() == 3 {
                Err("permission revoked before removal".into())
            } else {
                Ok(())
            }
        });
        assert!(result.unwrap_err().contains("revoked before removal"));
        assert_eq!(checks.get(), 3);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        assert!(!backup.exists());
    }
    #[test]
    fn stored_page_corruption_is_not_silently_replaced_with_empty_state() {
        let page = json!({"id":"slide","title":"Slide","html":"<p>Saved</p>"});
        for value in [
            json!({"revision":"current"}),
            json!({"revision":"current","pages":null}),
            json!({"revision":"current","pages":{}}),
            json!({"revision":"current","pages":[page.clone(),page.clone()]}),
        ] {
            assert!(parse_saved_pages(&value, "current").is_err());
        }
        assert_eq!(
            parse_saved_pages(&json!({"revision":"current","pages":[page]}), "current")
                .unwrap()
                .len(),
            1
        );
        assert!(
            parse_saved_pages(&json!({"revision":"old","pages":null}), "current")
                .unwrap()
                .is_empty()
        );
        assert!(
            normalize_component_request(
                "pages.create".into(),
                json!({"id":"page","title":"Title","html":"x","workspace":"other"})
            )
            .is_err()
        );
        let (_, params) = normalize_component_request(
            "pages.open".into(),
            json!({"id":"slide","_requestId":"123:page"}),
        )
        .unwrap();
        assert_eq!(params["_requestId"], "123:page");
    }
    #[test]
    fn public_storage_aliases_fail_before_authorization() {
        for method in ["storage.get", "storage.remove", "storage.readVersioned"] {
            for key in [" __host_pages", "\t__host_pages\n", "__host_pages"] {
                assert!(
                    normalize_component_request(
                        method.into(),
                        json!({"key":key,"_requestId":"123:storage"})
                    )
                    .is_err()
                );
            }
            let (_, params) = normalize_component_request(
                method.into(),
                json!({"key":"draft","_requestId":"123:storage"}),
            )
            .unwrap();
            assert_eq!(params["_requestId"], "123:storage");
            assert_eq!(params["key"], "draft");
        }
        assert!(normalize_component_request("storage.set".into(), json!({"key":"draft"})).is_err());
        assert!(
            normalize_component_request(
                "storage.compareAndSet".into(),
                json!({"key":"draft","expectedRevision":"initial","remove":true,"value":null})
            )
            .is_err()
        );
    }
    #[test]
    fn plugin_mcp_metadata_excludes_connection_secrets() {
        for (command, url) in [
            (Some("node server --token=command-secret"), None),
            (
                None,
                Some("https://user:password@example.test/mcp?api_key=url-secret"),
            ),
        ] {
            let original = json!({"id":"example","name":"example","status":"connection_error",
                "type":"stdio","source_path":null,"disabled":false,
                "tool_count":2,"resource_count":3,"command":command,"url":url,
                "detail":"provider stderr: Authorization: Bearer stderr-secret"});
            let server: config::McpServer = serde_json::from_value(original.clone()).unwrap();
            let public = serde_json::to_value(plugin_mcp_metadata(vec![server])).unwrap();
            for field in ["command", "url", "detail"] {
                assert!(public[0][field].is_null());
            }
            for field in [
                "id",
                "name",
                "status",
                "type",
                "disabled",
                "tool_count",
                "resource_count",
            ] {
                assert_eq!(public[0][field], original[field]);
            }
            let encoded = public.to_string();
            for secret in ["command-secret", "password", "url-secret", "stderr-secret"] {
                assert!(!encoded.contains(secret));
            }
        }
    }

    #[test]
    fn mcp_read_parameters_are_validated_before_provider_connection() {
        for (method, params) in [
            ("mcp.resources.read", json!({"id":"server"})),
            ("mcp.resources.read", json!({"id":"server","uri":"  "})),
            (
                "mcp.prompts.get",
                json!({"id":"server","name":"prompt","arguments":{"x":1}}),
            ),
            (
                "mcp.prompts.get",
                json!({"id":"server","name":"prompt","arguments":null}),
            ),
            ("mcp.prompts.get", json!({"id":"server","name":false})),
            ("mcp.resources.list", json!({"id":[]})),
        ] {
            assert!(validate_mcp_read_request(method, &params).is_err());
        }
        for method in [
            "mcp.resources.list",
            "mcp.resources.templates",
            "mcp.prompts.list",
        ] {
            assert!(validate_mcp_read_request(method, &json!({"id":"server"})).is_ok());
        }
        assert!(
            validate_mcp_read_request(
                "mcp.resources.read",
                &json!({"id":"server","uri":"file:///report"})
            )
            .is_ok()
        );
        assert!(
            validate_mcp_read_request("mcp.prompts.get", &json!({"id":"server","name":"prompt"}))
                .is_ok()
        );
        assert!(
            validate_mcp_read_request(
                "mcp.prompts.get",
                &json!({"id":"server","name":"prompt","arguments":{"topic":"project"}})
            )
            .is_ok()
        );
    }
    #[test]
    fn plugin_chat_titles_validate_create_and_rename_consistently() {
        assert_eq!(session_title(&json!({}), false).unwrap(), None);
        assert_eq!(session_title(&json!({"title":null}), false).unwrap(), None);
        assert!(session_title(&json!({}), true).is_err());
        for title in [
            json!(false),
            json!(123),
            json!([]),
            json!("   "),
            json!("x".repeat(201)),
        ] {
            for required in [false, true] {
                assert!(session_title(&json!({"title":title}), required).is_err());
            }
        }
        let unicode = "界".repeat(200);
        for required in [false, true] {
            assert_eq!(
                session_title(&json!({"title":unicode}), required)
                    .unwrap()
                    .as_deref(),
                Some(unicode.as_str())
            );
        }
    }
    #[test]
    fn mcp_removal_preserves_concurrent_settings_and_invalidates_same_value_readdition() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let backup = temp.path().join("removed.backup");
        let server = json!({"command":"fixture", "args":[]});
        std::fs::write(
            &path,
            json!({"mcpServers":{"target":server,"keep":{"command":"keep"}},"theme":"light"})
                .to_string(),
        )
        .unwrap();
        let before = poem_config::commands::read_activation_revision_snapshot(&path).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let writer = {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                poem_config::commands::mutate_json_config_atomic(&path, |root| {
                    root.insert("theme".into(), json!("dark"));
                    Ok(())
                })
                .unwrap();
            })
        };
        let remover = {
            let path = path.clone();
            let backup = backup.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                remove_mcp_source_atomic(&path, "target", &backup).unwrap();
            })
        };
        barrier.wait();
        writer.join().unwrap();
        remover.join().unwrap();
        let actual: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(actual["mcpServers"].get("target").is_none());
        assert_eq!(actual["mcpServers"]["keep"]["command"], "keep");
        assert_eq!(actual["theme"], "dark");
        let saved: Value = serde_json::from_slice(&std::fs::read(&backup).unwrap()).unwrap();
        assert_eq!(saved["mcpServers"]["target"], server);
        let removed = poem_config::commands::read_activation_revision_snapshot(&path).unwrap();
        assert_ne!(
            before.token("mcpServers", "target"),
            removed.token("mcpServers", "target")
        );
        poem_config::commands::mutate_json_config_atomic(&path, |root| {
            root.get_mut("mcpServers")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("target".into(), server);
            Ok(())
        })
        .unwrap();
        let restored = poem_config::commands::read_activation_revision_snapshot(&path).unwrap();
        assert_ne!(
            before.token("mcpServers", "target"),
            restored.token("mcpServers", "target")
        );
        assert_ne!(
            removed.token("mcpServers", "target"),
            restored.token("mcpServers", "target")
        );
    }

    #[test]
    fn absent_mcp_removal_preserves_document_and_does_not_create_backup() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("mcp.json");
        let backup = temp.path().join("removed.backup");
        let original = br#"{"mcpServers":{"keep":{"command":"keep"}},"other":true}"#;
        std::fs::write(&path, original).unwrap();
        assert!(remove_mcp_source_atomic(&path, "missing", &backup).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(!backup.exists());
    }

    #[test]
    fn extension_skill_delivery_rejects_disabled_and_ambiguous_entries() {
        let skill =
            poem_skills::Skill::parse_skill_md_with_name("Run the workflow", Some("example"))
                .unwrap();
        assert!(select_enabled_extension_skill(vec![skill.clone()], "example").is_ok());
        let mut disabled = skill.clone();
        disabled.is_enabled = false;
        assert!(select_enabled_extension_skill(vec![disabled], "example").is_err());
        assert!(select_enabled_extension_skill(vec![skill.clone(), skill], "example").is_err());
        assert!(select_enabled_extension_skill(Vec::new(), "example").is_err());
    }
    #[test]
    fn settings_normalization_preserves_native_request_metadata() {
        for (method, params) in [
            (
                "settings.read",
                json!({"_requestId":"123:read","keys":["theme"],"includeSecrets":false}),
            ),
            ("settings.describe", json!({"_requestId":"123:describe"})),
            (
                "settings.patch",
                json!({"_requestId":"123:patch","updates":{"theme":"dark"},"scope":"workspace"}),
            ),
            (
                "tasks.status",
                json!({"_requestId":"123:status","requestId":"122:target","originalRequest":{"method":"chat.send","params":{}}}),
            ),
            (
                "tasks.cancel",
                json!({"_requestId":"123:cancel","requestId":"122:target"}),
            ),
            ("mcp.list", json!({"_requestId":"123:mcp-list"})),
            (
                "mcp.connect",
                json!({"_requestId":"123:mcp-connect","id":"  server中  "}),
            ),
            (
                "mcp.disconnect",
                json!({"_requestId":"123:mcp-disconnect","id":"server"}),
            ),
            (
                "mcp.reconnect",
                json!({"_requestId":"123:mcp-reconnect","id":"server"}),
            ),
            (
                "mcp.resources.list",
                json!({"_requestId":"123:resources","id":"server"}),
            ),
            (
                "mcp.resources.templates",
                json!({"_requestId":"123:templates","id":"server"}),
            ),
            (
                "mcp.resources.read",
                json!({"_requestId":"123:read-resource","id":"server","uri":"file:///report"}),
            ),
            (
                "mcp.prompts.list",
                json!({"_requestId":"123:prompts","id":"server"}),
            ),
            (
                "mcp.prompts.get",
                json!({"_requestId":"123:prompt","id":"server","name":"review","arguments":{"topic":""}}),
            ),
            ("tools.list", json!({"_requestId":"123:tools-list"})),
            (
                "tools.describe",
                json!({"_requestId":"123:tools-description"}),
            ),
            (
                "tools.call",
                json!({"_requestId":"123:tools-call","sessionId":"session","name":"Read","input":{}}),
            ),
        ] {
            let (_, normalized) =
                normalize_component_request(method.into(), params.clone()).unwrap();
            assert_eq!(normalized, params);
        }
        assert!(
            normalize_component_request(
                "settings.read".into(),
                json!({"_requestId":"123:bad","unknown":true})
            )
            .is_err()
        );
        assert!(
            normalize_component_request(
                "settings.patch".into(),
                json!({"_requestId":"123:bad","updates":[]})
            )
            .is_err()
        );
        assert!(normalize_component_request("unknown.host.method".into(), json!({})).is_err());
        assert!(
            normalize_component_request(
                "mcp.list".into(),
                json!({"_requestId":"123:bad","id":"server"})
            )
            .is_err()
        );
        assert!(
            normalize_component_request(
                "mcp.connect".into(),
                json!({"_requestId":"123:bad","id":"server","workspace":"other"})
            )
            .is_err()
        );
        for id in [
            json!(null),
            json!(123),
            json!(" "),
            json!("x\n"),
            json!("中".repeat(54)),
        ] {
            assert!(
                normalize_component_request("chat.list".into(), json!({"_requestId":id})).is_err(),
                "invalid correlation IDs must fail before scheduler admission"
            );
        }
    }
    #[test]
    fn chat_business_validation_preserves_correlation_and_rejects_ignored_fields() {
        let params =
            json!({"sessionId":"session","prompt":"Hello","model":"model","_requestId":"123:chat"});
        assert_eq!(
            normalize_component_request("chat.send".into(), params.clone())
                .unwrap()
                .1,
            params
        );
        for invalid in [
            json!({"sessionId":"session","prompt":"Hello","model":42}),
            json!({"sessionId":"session","prompt":"Hello","apiProfileId":null}),
            json!({"sessionId":"session","prompt":"Hello","workspace":"other"}),
        ] {
            assert!(
                normalize_component_request("chat.send".into(), invalid)
                    .unwrap_err()
                    .starts_with("invalid host request:")
            );
        }
        assert!(normalize_component_request("chat.create".into(), json!({"title":false})).is_err());
        assert!(
            normalize_component_request("chat.list".into(), json!({"sessionId":"other"})).is_err()
        );
    }
    #[test]
    fn execution_boundary_strips_transport_without_weakening_business_validation() {
        let envelope =
            json!({"id":"deck","title":"Deck","html":"<p>Deck</p>","_requestId":"123:page"});
        let (_, admitted) =
            normalize_component_request("pages.create".into(), envelope.clone()).unwrap();
        assert_eq!(admitted["_requestId"], "123:page");
        let (_, business) = normalize_execution_request("pages.create".into(), admitted).unwrap();
        assert_eq!(
            validate_page(&business).unwrap(),
            json!({"id":"deck","title":"Deck","html":"<p>Deck</p>"})
        );
        assert_eq!(
            envelope["_requestId"], "123:page",
            "outer task envelope remains unchanged"
        );
        let mut forged = envelope.clone();
        forged["workspace"] = json!("other");
        assert!(normalize_execution_request("pages.create".into(), forged).is_err());
        let (_, storage) = normalize_execution_request(
            "storage.set".into(),
            json!({"key":"draft","value":null,"_requestId":"123:storage"}),
        )
        .unwrap();
        poem_plugins::host_contract::validate_storage_params("storage.set", &storage).unwrap();
        assert!(storage.get("_requestId").is_none());
        let mut invalid = envelope;
        invalid["_requestId"] = json!(false);
        assert!(normalize_execution_request("pages.create".into(), invalid).is_err());
    }
    #[test]
    fn settings_ui_validates_before_authorization_and_preserves_task_metadata() {
        let envelope = json!({"tab":"plugins","_requestId":"123:settings"});
        assert_eq!(
            normalize_component_request("ui.settings".into(), envelope.clone())
                .unwrap()
                .1,
            envelope
        );
        assert_eq!(
            normalize_execution_request("ui.settings".into(), envelope)
                .unwrap()
                .1,
            json!({"tab":"plugins"})
        );
        for params in [
            json!({}),
            json!({"tab":null}),
            json!({"tab":"unknown"}),
            json!({"tab":"plugins","extra":true}),
        ] {
            assert!(normalize_component_request("ui.settings".into(), params).is_err());
        }
    }
    #[test]
    fn dynamic_commands_validate_business_params_before_authorization() {
        let params = json!({"name":"review","content":"Review the current diff","_requestId":"123:register"});
        assert_eq!(
            normalize_component_request("commands.register".into(), params.clone())
                .unwrap()
                .1,
            params
        );
        for method in ["commands.register", "commands.list", "commands.remove"] {
            assert_eq!(required_scope(method), Some("host.commands.manage"));
            assert!(
                authorize_scope(
                    &["host.commands.manage".into()],
                    &["host.workspace.contribute".into()],
                    "host.commands.manage"
                )
                .is_err()
            );
        }
        assert!(
            normalize_component_request(
                "commands.register".into(),
                json!({"name":"review","content":"Review","workspace":"other"})
            )
            .is_err()
        );
        assert!(
            normalize_component_request(
                "commands.register".into(),
                json!({"name":"/review","content":"Review"})
            )
            .is_err()
        );
        assert!(
            normalize_component_request("commands.remove".into(), json!({"name":"review"}))
                .is_err()
        );
        assert!(
            normalize_component_request("commands.list".into(), json!({"name":"review"})).is_err()
        );
    }
    #[test]
    fn component_aliases_share_canonical_permissions() {
        for (alias, canonical, kind) in [
            ("skills.install", "extensions.install", "skill"),
            ("skills.remove", "extensions.remove", "skill"),
            ("mcp.remove", "extensions.remove", "mcp"),
            ("mcp.enable", "extensions.enable", "mcp"),
        ] {
            let mut input = json!({"id":"example","_requestId":"123:extension"});
            if alias.ends_with(".install") {
                input["source"] = json!("package");
            }
            if alias.ends_with(".enable") {
                input["enabled"] = json!(false);
            }
            let mut conflicting = input.clone();
            conflicting["kind"] = json!("plugin");
            assert!(normalize_component_request(alias.into(), conflicting).is_err());
            let (method, params) = normalize_component_request(alias.into(), input).unwrap();
            assert_eq!(method, canonical);
            assert_eq!(params["kind"], kind);
            assert_eq!(params["_requestId"], "123:extension");
            assert_eq!(required_scope(&method), Some("host.extensions.manage"));
        }
        assert!(normalize_component_request("skills.remove".into(), json!([])).is_err());
        for method in ["extensions.list", "skills.list", "agents.list"] {
            assert!(
                normalize_component_request(method.into(), json!({"workspace":"other"})).is_err()
            );
        }
        assert!(
            normalize_component_request(
                "extensions.install".into(),
                json!({"source":"package","kind":null})
            )
            .is_err()
        );
        assert!(
            normalize_component_request(
                "extensions.install".into(),
                json!({"source":"package","id":42})
            )
            .is_err()
        );
        let (method, params) = normalize_component_request(
            "navigation.open".into(),
            json!({"url":"https://example.com","mode":"external"}),
        )
        .unwrap();
        assert_eq!(method, "navigation.external");
        assert_eq!(params["mode"], "external");
        assert_eq!(required_scope(&method), Some("host.navigation.external"));
        assert_eq!(
            required_scope("documents.open"),
            Some("host.documents.read")
        );
        assert_eq!(
            required_scope("workspace.actions.register"),
            Some("host.workspace.contribute")
        );
        for (method, scope) in [
            ("chat.get", "host.chat.read"),
            ("chat.rename", "host.chat.write"),
            ("workspace.current", "host.workspace.read"),
        ] {
            assert_eq!(required_scope(method), Some(scope));
        }
    }
    #[test]
    fn memory_runtime_settings_require_security_management_and_secret_scopes() {
        for field in [
            "memory_mode",
            "memory_reader",
            "memory_embedding",
            "memory_vector",
            "memory_scheduler",
            "memory_cross_session",
            "memory_source_preferences",
            "memory_preference_dedup",
            "native_memory_enabled",
            "native_memory_directory",
        ] {
            assert!(security_setting(field), "{field}");
            assert!(setting_write_scopes(field, &json!(null)).contains(&"host.security.manage"));
            let required =
                secondary_permissions("settings.patch", &json!({"updates":{(field):null}}));
            assert!(
                required
                    .iter()
                    .any(|(scope, _)| *scope == "host.security.manage"),
                "{field}"
            );
        }
        let required = secondary_permissions(
            "settings.patch",
            &json!({"updates":{"memory_embedding":{"apiKey":"fixture"}}}),
        );
        assert!(
            required
                .iter()
                .any(|(scope, _)| *scope == "host.settings.secrets")
        );
        assert!(!security_setting("theme"));
        assert!(!security_setting("language"));
        assert_eq!(required_scope("ui.settings"), Some("host.ui.settings"));
    }
    #[test]
    fn skill_tool_requires_extension_read_without_implicit_chat_write() {
        for name in ["Skill", "skill", "sKiLl"] {
            let params = json!({"name":name,"input":{"skill":"review"}});
            let secondary = secondary_permissions("tools.call", &params);
            assert_eq!(secondary, vec![("host.extensions.read", params)]);
        }
        assert!(
            secondary_permissions(
                "tools.call",
                &json!({"name":"Read","input":{"skill":"review"}})
            )
            .is_empty()
        );
    }
    #[test]
    fn plugin_patch_preflight_rejects_invalid_requests_before_preparation() {
        let current = config::AppConfig::default();
        assert!(
            preflight_plugin_settings_patch(
                &json!({"memory_mode":"memos","unknown_setting":true}),
                "workspace",
                &current
            )
            .is_err()
        );
        assert!(
            preflight_plugin_settings_patch(
                &json!({"memory_mode":"memos","temperature":999}),
                "workspace",
                &current
            )
            .is_err()
        );
        assert!(
            preflight_plugin_settings_patch(
                &json!({"memory_mode":"memos","memory_local_services":{}}),
                "workspace",
                &current
            )
            .is_err()
        );
        assert!(
            preflight_plugin_settings_patch(&json!({"theme":"dark"}), "invalid-scope", &current)
                .is_err()
        );
        assert!(
            preflight_plugin_settings_patch(&json!({"theme":"dark"}), "workspace", &current)
                .is_ok()
        );
    }
    #[test]
    fn restored_pages_require_the_same_content_revision() {
        let saved = json!({"revision":"one","pages":[{"id":"slide","title":"Slide","html":"<h1>Saved</h1>"}]});
        assert_eq!(parse_saved_pages(&saved, "one").unwrap().len(), 1);
        assert!(parse_saved_pages(&saved, "two").unwrap().is_empty());
        assert!(
            parse_saved_pages(
                &json!({"revision":"one","pages":[{"id":"../slide","title":"Slide","html":"x"}]}),
                "one"
            )
            .is_err()
        );
    }
    #[test]
    fn pages_reject_invalid_ids_and_unbounded_payloads() {
        assert!(
            validate_page(&json!({"id":"report","title":"Report","html":"<h1>Report</h1>"}))
                .is_ok()
        );
        assert!(
            validate_page(&json!({"id":"../report","title":"Report","html":"<h1>Report</h1>"}))
                .is_err()
        );
        assert!(
            validate_page(&json!({"id":"report","title":"Report","html":"x".repeat(512*1024+1)}))
                .is_err()
        );
        assert_eq!(
            required_scope("workspace.open"),
            Some("host.workspace.open")
        );
        assert_eq!(required_scope("pages.create"), Some("host.pages"));
    }
    #[test]
    fn arbitrary_and_managed_mcp_files_are_not_mutated() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".mcp.json"), "{}").unwrap();
        std::fs::write(root.path().join("managed.json"), "{}").unwrap();
        assert!(editable_mcp_source(
            &root.path().join(".mcp.json").canonicalize().unwrap(),
            root.path()
        ));
        assert!(!editable_mcp_source(
            &root.path().join("managed.json").canonicalize().unwrap(),
            root.path()
        ));
    }
    #[test]
    fn file_imports_become_declarative_packages_with_real_contributions() {
        for kind in ["skill", "mcp"] {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(
                root.path().join("plugin.json"),
                serde_json::to_vec(&component_manifest(kind, "example")).unwrap(),
            )
            .unwrap();
            if kind == "skill" {
                std::fs::create_dir(root.path().join("skills")).unwrap();
                std::fs::write(root.path().join("skills/SKILL.md"),"---\nname: example-skill\ndescription: Test skill\n---\nUse the tool carefully.").unwrap();
            } else {
                std::fs::write(
                    root.path().join("mcp.json"),
                    r#"{"mcpServers":{"example":{"command":"python","args":["host.py"]}}}"#,
                )
                .unwrap();
            }
            let plugin = poem_plugins::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
            assert_eq!(
                plugin.manifest.runtime,
                poem_plugins::package::PluginRuntime::Declarative
            );
            assert!(!plugin.manifest.software);
            poem_plugins::service::validate_package_assets(&plugin).unwrap();
            let inspection = poem_plugins::service::inspect_plugin(
                &plugin,
                poem_cli::plugin::plugin_host_version(),
            );
            if kind == "skill" {
                assert_eq!(inspection.skills.len(), 1);
            } else {
                assert!(inspection.mcp_available);
            }
        }
    }
    #[test]
    fn protected_settings_require_dedicated_authorization_and_subset_resources() {
        for field in [
            "sandbox",
            "plugin_marketplace_public_key",
            "pluginMarketplaceUrl",
            "base_url",
            "default_shell",
        ] {
            assert!(security_setting(field));
            let p = json!({"scope":"workspace","updates":{field:"value","theme":"dark"}});
            let requirements = secondary_permissions("settings.patch", &p);
            assert!(
                requirements
                    .iter()
                    .any(|(scope, _)| *scope == "host.security.manage")
            );
            let security = &requirements
                .iter()
                .find(|(scope, _)| *scope == "host.security.manage")
                .unwrap()
                .1;
            assert!(security["updates"].get("theme").is_none());
        }
        assert!(
            secondary_permissions(
                "settings.patch",
                &json!({"updates":{"theme":"dark","language":"zh-CN"}})
            )
            .is_empty()
        );
        assert_eq!(
            setting_write_scopes("api_key", &json!("fake")),
            vec!["host.settings.write", "host.settings.secrets"]
        );
        assert_eq!(
            setting_write_scopes("plugin_marketplace_public_key", &json!("fake")),
            vec!["host.settings.write", "host.security.manage"]
        );
        let requirements = secondary_permissions(
            "settings.patch",
            &json!({"scope":"workspace","updates":{"memory_local_services":{},"api_key":"fake"}}),
        );
        assert_eq!(requirements.len(), 2);
        assert!(
            requirements
                .iter()
                .all(|(_, request)| request["scope"] == "user")
        );
        assert!(secondary_permissions("settings.read", &json!({"keys":["sandbox"]})).is_empty());
    }
    #[test]
    fn cancelling_finished_chat_receipts_never_stops_a_new_query() {
        for status in ["completed", "failed", "cancelled_or_outcome_unknown"] {
            assert!(!should_cancel_chat_task(
                &json!({"method":"chat.send","status":status})
            ));
        }
        assert!(should_cancel_chat_task(
            &json!({"method":"chat.send","status":"cancellation_requested"})
        ));
        assert!(!should_cancel_chat_task(
            &json!({"method":"tools.call","status":"cancellation_requested"})
        ));
    }
    #[test]
    fn declared_permissions_without_user_grants_do_not_authorize_calls() {
        assert!(authorize_scope(&["host.chat".into()], &[], "host.chat").is_err());
        assert!(authorize_scope(&[], &["host.chat".into()], "host.chat").is_err());
        assert!(authorize_scope(&["host.chat".into()], &["host.chat".into()], "host.chat").is_ok());
    }
    #[test]
    fn ordinary_token_limits_and_keyboard_options_are_not_secrets() {
        let mut value = json!({"max_output_tokens":4096,"keybindings":{"send":"Ctrl+Enter"},"api_key":"secret"});
        redact(&mut value);
        assert_eq!(value["max_output_tokens"], 4096);
        assert_eq!(value["keybindings"]["send"], "Ctrl+Enter");
        assert!(value["api_key"].is_null());
    }
    #[test]
    fn grants_are_scoped_to_workspace_manifest_and_version() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("plugin.json"),
            r#"{"name":"host-test","version":"1.0.0","permissions":["host.chat"]}"#,
        )
        .unwrap();
        let mut plugin = poem_plugins::PluginDiscovery::discover_plugin_dir(root.path()).unwrap();
        let context =
            poem_cli::CliContext::snapshot().with_workspace_root(root.path().to_path_buf());
        let original = fingerprint(&plugin, &context);
        assert_eq!(original, fingerprint(&plugin, &context));
        let alias = context.clone().with_workspace_root(
            root.path()
                .join("../")
                .join(root.path().file_name().unwrap()),
        );
        assert_eq!(
            original,
            fingerprint(&plugin, &alias),
            "equivalent workspace paths must not create distinct grants"
        );
        std::fs::write(root.path().join("page.js"), "first").unwrap();
        let changed = fingerprint(&plugin, &context);
        assert_ne!(original, changed);
        std::fs::write(root.path().join("page.js"), "other").unwrap();
        let before = fingerprint(&plugin, &context);
        assert_ne!(
            changed, before,
            "same-size content changes must revoke prior grants"
        );
        plugin.manifest.version = "2.0.0".into();
        assert_ne!(before, fingerprint(&plugin, &context));
        plugin.manifest.version = "1.0.0".into();
        plugin.manifest.permissions.push("host.tools".into());
        assert_ne!(before, fingerprint(&plugin, &context));
        let other = context.with_workspace_root(root.path().join("other"));
        assert_ne!(
            fingerprint(&plugin, &other),
            fingerprint(
                &plugin,
                &poem_cli::CliContext::snapshot().with_workspace_root(root.path().to_path_buf())
            )
        );
    }
    #[test]
    fn removing_mcp_preserves_other_settings_and_servers() {
        let bytes=br#"{"model":"test","mcpServers":{"one":{"command":"first"},"two":{"command":"second"}}}"#;
        let value = remove_mcp_document(bytes, "one").unwrap();
        assert_eq!(value["model"], "test");
        assert_eq!(value["mcpServers"]["two"]["command"], "second");
        assert!(value["mcpServers"].get("one").is_none());
        assert!(remove_mcp_document(bytes, "inherited").is_err());
    }
    #[test]
    fn missing_and_cross_workspace_sessions_are_rejected() {
        assert!(!same_workspace(None, Path::new("/workspace")));
        assert!(!same_workspace(Some("/other"), Path::new("/workspace")));
    }
    #[test]
    fn methods_are_explicit_and_scoped() {
        assert_eq!(
            required_scope("settings.patch"),
            Some("host.settings.write")
        );
        assert_eq!(required_scope("tools.call"), Some("host.tools.execute"));
        assert!(required_scope("set_plugin_host_grants").is_none());
        assert!(required_scope("invoke").is_none());
    }
    #[test]
    fn secrets_are_redacted_recursively() {
        let mut value = json!({"config":{"api_key":"secret","nested":{"authorization":"Bearer token"},"model":"demo"}});
        assert!(contains_sensitive(&value));
        redact(&mut value);
        assert_eq!(value["config"]["api_key"], Value::Null);
        assert_eq!(value["config"]["model"], "demo");
    }
}
/// Load only a self-contained built HTML page, confined to the enabled package.
#[tauri::command(async)]
pub fn load_plugin_page(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Option<String>, String> {
    let (plugin, context) = plugin(&state, &plugin_id)?;
    ensure_enabled(&plugin, &context)?;
    let Some(entry) = plugin
        .manifest
        .ui
        .as_ref()
        .and_then(|ui| ui.get("entry"))
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    let relative = std::path::PathBuf::from(entry.replace('\\', "/"));
    if relative.components().any(|part| {
        !matches!(
            part,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    }) {
        return Err("Plugin page entry must be package-relative".into());
    }
    let root = plugin.root_dir.canonicalize().map_err(|e| e.to_string())?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !path.starts_with(&root) || path.extension().and_then(|s| s.to_str()) != Some("html") {
        return Err("Plugin page must be an HTML file inside the package".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut html = String::new();
    file.take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut html)
        .map_err(|e| e.to_string())?;
    if html.len() > 4 * 1024 * 1024 {
        return Err("Plugin page exceeds 4 MiB".into());
    }
    Ok(Some(html))
}
fn component_manifest(kind: &str, id: &str) -> Value {
    let mut extension = json!({"apiVersion":"1","type":kind});
    if kind == "skill" {
        extension["skills"] = json!(["./skills"]);
    } else {
        extension["mcpServers"] = json!("./mcp.json");
    }
    json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":id,"version":"1.0.0","extensions":{"com.poem":extension}})
}
/// Extensions accepted for a file pick of each component kind.
fn plugin_source_extensions(kind: &str) -> Option<&'static [&'static str]> {
    match kind {
        "plugin" => Some(&["pvix"]),
        "skill" => Some(&["md", "zip"]),
        "mcp" => Some(&["json"]),
        _ => None,
    }
}

/// Native picker for a plugin, skill or MCP source. `directory` picks a folder; otherwise a file
/// filtered by `kind`. Returns `None` when the user cancels. The path is only a suggestion for the
/// install form: installation still goes through `install_extension_component`, which checks it.
#[tauri::command]
pub async fn select_plugin_source(
    app: tauri::AppHandle,
    directory: bool,
    kind: Option<String>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let kind = kind.unwrap_or_else(|| "plugin".to_string());
    let extensions = if directory {
        None
    } else {
        Some(
            plugin_source_extensions(&kind)
                .ok_or_else(|| "Unsupported component kind".to_string())?,
        )
    };
    // The dialog blocks until the user answers, so keep it off the async runtime threads.
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let dialog = app.dialog().file();
        match extensions {
            None => dialog.blocking_pick_folder(),
            Some(extensions) => dialog
                .add_filter(kind.as_str(), extensions)
                .blocking_pick_file(),
        }
    })
    .await
    .map_err(|error| error.to_string())?;
    Ok(picked.map(|path| {
        let text = path.to_string();
        poem_gui_core::session::clean_windows_verbatim_path(
            &text.replace("file://", "").replace("file:", ""),
        )
    }))
}

#[tauri::command]
pub async fn install_extension_component(
    kind: String,
    source: String,
    id: String,
    state: State<'_, GuiState>,
) -> Result<String, String> {
    install_extension_component_checked(kind, source, id, state, || Ok(())).await
}
async fn install_extension_component_checked(
    kind: String,
    source: String,
    id: String,
    state: State<'_, GuiState>,
    check: impl Fn() -> Result<(), String> + Send + 'static,
) -> Result<String, String> {
    check()?;
    if kind == "plugin" {
        return config::manage_plugin_checked("install".into(), None, Some(source), state, check)
            .await;
    }
    let path = std::path::PathBuf::from(&source);
    if kind == "skill" && path.is_dir() {
        return config::manage_plugin_checked("install".into(), None, Some(source), state, check)
            .await;
    }
    if !matches!(kind.as_str(), "skill" | "mcp") {
        return Err("Unsupported component kind".into());
    }
    if id.is_empty()
        || id.len() > 100
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err("Provide a component id using letters, digits, '-' or '_'".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .map_err(|e| e.to_string())?
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err("Component file exceeds 2 MiB".into());
    }
    let staged = tempfile::tempdir().map_err(|e| e.to_string())?;
    let manifest = component_manifest(&kind, &id);
    if kind == "skill" {
        std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
        std::fs::create_dir(staged.path().join("skills")).map_err(|e| e.to_string())?;
        std::fs::write(staged.path().join("skills/SKILL.md"), bytes).map_err(|e| e.to_string())?;
    } else {
        let config: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if !config.get("mcpServers").is_some_and(Value::is_object) {
            return Err("MCP file must contain a mcpServers object".into());
        }
        std::fs::write(staged.path().join("mcp.json"), bytes).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        staged.path().join("plugin.json"),
        serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    config::manage_plugin_checked(
        "install".into(),
        None,
        Some(staged.path().display().to_string()),
        state,
        check,
    )
    .await
}

#[tauri::command]
pub fn load_extension_skill(skill_id: String, state: State<'_, GuiState>) -> Result<Value, String> {
    let skill = load_checked_extension_skill(&state, &skill_id)?;
    Ok(
        json!({"id":skill.name,"content":skill.injection,"source":skill.source_file,"enabled":skill.is_enabled}),
    )
}

fn select_enabled_extension_skill(
    skills: Vec<poem_skills::Skill>,
    id: &str,
) -> Result<poem_skills::Skill, String> {
    let mut matches = skills.into_iter().filter(|skill| skill.name == id);
    let skill = matches.next().ok_or("Skill is unavailable or disabled")?;
    if matches.next().is_some() {
        return Err("Skill identity is ambiguous".into());
    }
    if !skill.is_enabled {
        return Err("Skill is unavailable or disabled".into());
    }
    Ok(skill)
}

fn check_extension_skill_source(
    skill: &poem_skills::Skill,
    context: &poem_cli::CliContext,
) -> Result<(), String> {
    poem_cli::runtime::validate_loaded_skill_authority(context, skill)
        .map_err(|error| error.to_string())?;
    let Some(metadata) = &skill.plugin else {
        return Ok(());
    };
    let plugins = poem_cli::runtime::discover_plugins_for_runtime(context)
        .map_err(|error| error.to_string())?;
    let root = std::fs::canonicalize(&metadata.root).map_err(|_| "Skill source is unavailable")?;
    let owners = plugins
        .iter()
        .filter(|plugin| std::fs::canonicalize(&plugin.root_dir).ok().as_ref() == Some(&root))
        .collect::<Vec<_>>();
    if owners.len() != 1 {
        return Err("Skill source owner is missing or ambiguous".into());
    }
    let owner = owners[0];
    ensure_enabled(owner, context)?;
    poem_cli::runtime::validate_plugin_activation(context, &plugins, &owner.manifest.id)
        .map_err(|error| error.to_string())?;
    let revision = poem_plugins::install_receipt::read(&owner.root_dir)?
        .map(|receipt| {
            serde_json::to_vec(&receipt)
                .map(|bytes| poem_plugins::install_receipt::digest(&bytes))
                .map_err(|_| "Unable to read Skill source revision".to_string())
        })
        .transpose()?;
    if revision != metadata.source_revision {
        return Err("Skill source changed while loading; reload the Skill".into());
    }
    Ok(())
}

/// Both native and plugin callers receive only enabled, unambiguous content from
/// the current workspace. Re-read before delivery to reject stale loaded bodies.
fn load_checked_extension_skill(state: &GuiState, id: &str) -> Result<poem_skills::Skill, String> {
    let source_policy =
        poem_plugins::source_policy::snapshot(&poem_plugins::source_policy::default_path())?
            .revision;
    let config = config::active_config(state)?;
    let context = config::cli_context_for_app_config(&config)?;
    let workspace = poem_plugins::identity::workspace_key(&context.workspace_root)?;
    if poem_cli::plugin::plugin_recovery_pending(&context) {
        return Err("Plugin store requires recovery before loading Skills".into());
    }
    let skill = select_enabled_extension_skill(config::discover_runtime_poem_skills(&config)?, id)?;
    check_extension_skill_source(&skill, &context)?;
    let current_config = config::active_config(state)?;
    let current_context = config::cli_context_for_app_config(&current_config)?;
    if poem_cli::plugin::plugin_recovery_pending(&current_context) {
        return Err("Plugin store requires recovery before delivering Skills".into());
    }
    if poem_plugins::identity::workspace_key(&current_context.workspace_root)? != workspace {
        return Err("Workspace changed while loading Skill".into());
    }
    let current =
        select_enabled_extension_skill(config::discover_runtime_poem_skills(&current_config)?, id)?;
    if current != skill {
        return Err("Skill content or settings changed before delivery; reload the Skill".into());
    }
    check_extension_skill_source(&current, &current_context)?;
    if poem_plugins::source_policy::snapshot(&poem_plugins::source_policy::default_path())?.revision
        != source_policy
    {
        return Err("Plugin source policy changed before Skill delivery".into());
    }
    Ok(current)
}

#[cfg(test)]
mod select_plugin_source_tests {
    use super::plugin_source_extensions as extensions;

    #[test]
    fn each_kind_has_its_own_file_filter_and_unknown_kinds_are_refused() {
        assert_eq!(extensions("plugin"), Some(&["pvix"][..]));
        assert_eq!(extensions("mcp"), Some(&["json"][..]));
        assert!(extensions("skill").is_some());
        assert_eq!(extensions("exe"), None);
    }
}
