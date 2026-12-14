//! Public host method identities and admission capabilities. No authorization is granted here.
pub const SDK_VERSION: u32 = 1;
pub const MAX_SETTINGS_KEYS: usize = 128;
pub const MAX_SETTING_PATH_BYTES: usize = 512;
pub const MAX_TASK_REQUEST_ID_BYTES: usize = 160;
pub const MAX_MCP_SERVER_ID_BYTES: usize = 512;
pub const MAX_MCP_REQUEST_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_MCP_PROMPT_ARGUMENT_VALUE_BYTES: usize = 8 * 1024;
pub const MAX_MCP_PROMPT_ARGUMENTS: usize = 128;
pub const MAX_MCP_PROMPT_ARGUMENT_KEY_BYTES: usize = 512;
pub const MAX_TOOL_REQUEST_TEXT_BYTES: usize = 1000000;
pub const TASK_RECEIPT_STATUSES: &[&str] = &[
    "queued",
    "running",
    "cancellation_requested",
    "completed",
    "failed",
    "cancelled_or_outcome_unknown",
    "completed_result_unavailable",
    "failed_result_unavailable",
    "outcome_unknown",
];
pub const TASK_CANCEL_STATUSES: &[&str] = &[
    "cancelled_before_start",
    "cancellation_requested",
    "completed",
    "failed",
    "cancelled_or_outcome_unknown",
    "completed_result_unavailable",
];
pub fn method_registered(method: &str) -> bool {
    METHODS.iter().any(|(name, _)| *name == method)
        || CONTROL_METHODS.contains(&method)
        || METADATA_METHODS.contains(&method)
}
pub fn validate_task_request_id(id: &str) -> Result<(), String> {
    if id.trim().is_empty()
        || id.len() > MAX_TASK_REQUEST_ID_BYTES
        || id.chars().any(char::is_control)
    {
        return Err("invalid task requestId".into());
    }
    Ok(())
}
pub const MAX_PLUGIN_PAGES: usize = 16;
pub const MAX_PLUGIN_PAGE_HTML_BYTES: usize = 512 * 1024;
pub const MAX_PLUGIN_PAGE_TITLE_CHARS: usize = 100;
/// Upper bound of keys in one `pluginSettings.write`.
pub const MAX_PLUGIN_SETTING_KEYS: usize = 64;
pub const SETTINGS_TABS: &[&str] = &[
    "general",
    "appearance",
    "api",
    "language",
    "plugins",
    "permissions",
    "security",
    "agents",
    "prompts",
    "memory",
    "cache",
    "usage",
];
pub fn validate_extension_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "extensions.list" | "skills.list" | "agents.list" => &[],
        "skills.load" | "skills.remove" | "mcp.remove" => &["id"],
        "extensions.install" => &["source", "kind", "id"],
        "skills.install" | "mcp.install" => &["source", "id"],
        "extensions.remove" => &["kind", "id"],
        "extensions.enable" => &["kind", "id", "enabled"],
        "skills.enable" | "mcp.enable" => &["id", "enabled"],
        _ => return Ok(()),
    };
    let fields = params
        .as_object()
        .ok_or("Extension params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown extension request field".into());
    }
    for key in ["source", "id"] {
        if !allowed.contains(&key) {
            continue;
        }
        let optional = key == "id" && method.ends_with(".install");
        if optional && !fields.contains_key(key) {
            continue;
        }
        let value = params
            .get(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("Missing or invalid {key}"))?;
        if value.len() > MAX_TOOL_REQUEST_TEXT_BYTES || (!optional && value.trim().is_empty()) {
            return Err(format!("Missing or invalid {key}"));
        }
    }
    if allowed.contains(&"kind") && (method != "extensions.install" || fields.contains_key("kind"))
    {
        if !matches!(
            params.get("kind").and_then(serde_json::Value::as_str),
            Some("plugin" | "skill" | "mcp")
        ) {
            return Err("kind must be plugin, skill or mcp".into());
        }
    }
    if allowed.contains(&"enabled")
        && !params
            .get("enabled")
            .is_some_and(serde_json::Value::is_boolean)
    {
        return Err("enabled must be boolean".into());
    }
    Ok(())
}
/// Reject malformed chat calls before permission prompts and task admission.
pub fn validate_chat_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "chat.list" | "workspace.current" => &[],
        "chat.create" => &["title"],
        "chat.rename" => &["sessionId", "title"],
        "chat.send" => &["sessionId", "prompt", "apiProfileId", "model"],
        "chat.append" => &["sessionId", "text", "tools"],
        "chat.update" => &["sessionId", "messageId", "text", "tools", "done"],
        "chat.get"
        | "chat.messages"
        | "chat.cancel"
        | "chat.delete"
        | "chat.copy"
        | "chat.exportMarkdown"
        | "workspace.open" => &["sessionId"],
        _ => return Ok(()),
    };
    let fields = params.as_object().ok_or("Chat params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown chat request field".into());
    }
    let text = |key: &str| -> Result<(), String> {
        let value = params
            .get(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("Missing or invalid {key}"))?;
        if value.trim().is_empty() || value.len() > MAX_TOOL_REQUEST_TEXT_BYTES {
            return Err(format!("Missing or invalid {key}"));
        }
        Ok(())
    };
    if allowed.contains(&"sessionId") {
        text("sessionId")?;
    }
    if method == "chat.append" {
        text("text")?;
        validate_append_tools(params.get("tools"))?;
    }
    if method == "chat.update" {
        text("messageId")?;
        text("text")?;
        validate_append_tools(params.get("tools"))?;
        if params.get("done").is_some_and(|value| !value.is_boolean()) {
            return Err("done must be boolean".into());
        }
    }
    if method == "chat.send" {
        text("prompt")?;
        for key in ["model", "apiProfileId"] {
            if params.get(key).is_some() {
                text(key)?;
            }
        }
    }
    if method == "chat.rename" || method == "chat.create" {
        match params.get("title") {
            None | Some(serde_json::Value::Null) if method == "chat.create" => {}
            Some(serde_json::Value::String(title))
                if !title.trim().is_empty() && title.chars().count() <= 200 => {}
            _ => {
                return Err(
                    "Session title must be a non-empty string of at most 200 characters".into(),
                );
            }
        }
    }
    Ok(())
}
/// Tool records a plugin attaches to an appended message: `[{name, input?, result?, success?}]`.
pub const MAX_APPEND_TOOLS: usize = 32;
fn validate_append_tools(tools: Option<&serde_json::Value>) -> Result<(), String> {
    let Some(tools) = tools else { return Ok(()) };
    let tools = tools.as_array().ok_or("tools must be an array")?;
    if tools.len() > MAX_APPEND_TOOLS {
        return Err("Too many tool records".into());
    }
    for tool in tools {
        let tool = tool.as_object().ok_or("Tool record must be an object")?;
        if tool
            .keys()
            .any(|key| !matches!(key.as_str(), "name" | "input" | "result" | "success"))
        {
            return Err("unknown tool record field".into());
        }
        let name = tool
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err("Tool record requires a plain name".into());
        }
        if tool.get("success").is_some_and(|value| !value.is_boolean()) {
            return Err("Tool record success must be boolean".into());
        }
    }
    Ok(())
}
pub fn validate_page_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 80
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
    {
        return Err("Page id must use 1-80 letters, digits, '-' or '_'".into());
    }
    Ok(())
}
pub fn validate_chat_workspace_params(
    method: &str,
    params: &serde_json::Value,
) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "workspace.panels.list" | "chat.cards.list" => &["sessionId"],
        "workspace.panels.open" | "workspace.panels.remove" | "chat.cards.remove" => {
            &["sessionId", "id"]
        }
        "workspace.panels.rename" => &["sessionId", "id", "title"],
        "workspace.panels.create" => &["sessionId", "id", "title", "html"],
        "chat.cards.upsert" => &["sessionId", "id", "title", "body", "html", "panelId"],
        _ => return Ok(()),
    };
    let fields = params
        .as_object()
        .ok_or("Chat workspace params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown chat workspace request field".into());
    }
    let session = params
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .ok_or("Missing or invalid sessionId")?;
    if session.trim().is_empty() || session.len() > MAX_TOOL_REQUEST_TEXT_BYTES {
        return Err("Missing or invalid sessionId".into());
    }
    if !method.ends_with(".list") {
        validate_page_id(
            params
                .get("id")
                .and_then(serde_json::Value::as_str)
                .ok_or("Missing or invalid contribution id")?,
        )?;
    }
    if matches!(
        method,
        "workspace.panels.create" | "workspace.panels.rename" | "chat.cards.upsert"
    ) {
        let title = params
            .get("title")
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing or invalid title")?;
        if title.trim().is_empty() || title.chars().count() > MAX_PLUGIN_PAGE_TITLE_CHARS {
            return Err("Title must contain 1-100 nonblank characters".into());
        }
    }
    if method == "workspace.panels.create" {
        validate_page_params(
            "pages.create",
            &serde_json::json!({"id":params["id"],"title":params["title"],"html":params["html"]}),
        )?;
    }
    if method == "chat.cards.upsert" {
        let body = params
            .get("body")
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing or invalid card body")?;
        if body.trim().is_empty() || body.len() > 64 * 1024 {
            return Err("Card body must be nonblank and at most 64 KiB".into());
        }
        if let Some(html) = params.get("html").filter(|v| !v.is_null()) {
            let html = html.as_str().ok_or("Card HTML must be a string or null")?;
            if html.len() > 64 * 1024 {
                return Err("Card HTML exceeds 64 KiB".into());
            }
        }
        if let Some(id) = params.get("panelId").filter(|v| !v.is_null()) {
            validate_page_id(id.as_str().ok_or("Card panelId must be a string or null")?)?;
        }
    }
    Ok(())
}
pub fn validate_page_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "pages.list" => &[],
        "pages.open" | "pages.remove" => &["id"],
        "pages.create" => &["id", "title", "html"],
        _ => return Ok(()),
    };
    let fields = params.as_object().ok_or("Page params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown page request field".into());
    }
    if method != "pages.list" {
        validate_page_id(
            params
                .get("id")
                .and_then(serde_json::Value::as_str)
                .ok_or("Missing or invalid page id")?,
        )?;
    }
    if method == "pages.create" {
        let title = params
            .get("title")
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing or invalid page title")?;
        let html = params
            .get("html")
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing or invalid page HTML")?;
        if title.trim().is_empty() || title.chars().count() > MAX_PLUGIN_PAGE_TITLE_CHARS {
            return Err("Page title must contain 1-100 nonblank characters".into());
        }
        if html.trim().is_empty() || html.len() > MAX_PLUGIN_PAGE_HTML_BYTES {
            return Err("Page HTML must be nonblank and at most 512 KiB".into());
        }
    }
    Ok(())
}
/// Public plugin storage keys never alias the reserved host namespace.
pub fn validate_storage_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > 100
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return Err("Storage key must use 1-100 letters, digits, '.', '_' or '-'".into());
    }
    if key.starts_with("__host_") {
        return Err("Reserved host storage key".into());
    }
    Ok(())
}
pub fn validate_storage_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "storage.get" | "storage.readVersioned" | "storage.remove" => &["key"],
        "storage.set" => &["key", "value"],
        "storage.compareAndSet" => &["key", "expectedRevision", "value", "remove"],
        _ => return Ok(()),
    };
    let fields = params
        .as_object()
        .ok_or("Storage params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown storage request field".into());
    }
    validate_storage_key(
        params
            .get("key")
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing storage key")?,
    )?;
    let remove = if method == "storage.compareAndSet" {
        let revision = params
            .get("expectedRevision")
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing expectedRevision")?;
        if !crate::storage_revision::valid_token(revision) {
            return Err("Invalid expectedRevision".into());
        }
        if params.get("remove").is_some_and(|v| !v.is_boolean()) {
            return Err("remove must be a boolean".into());
        }
        params.get("remove") == Some(&serde_json::Value::Bool(true))
    } else {
        false
    };
    if remove && params.get("value").is_some() {
        return Err("Specify a value or remove=true, not both".into());
    }
    if method == "storage.set" || method == "storage.compareAndSet" && !remove {
        let value = params.get("value").ok_or("Missing storage value")?;
        request_encoded_size(value, 1024 * 1024)
            .map_err(|_| "Plugin storage value exceeds 1 MiB")?;
    }
    Ok(())
}
pub fn validate_tool_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "tools.list" | "tools.describe" => &[],
        "tools.call" => &["sessionId", "name", "input"],
        _ => return Ok(()),
    };
    let fields = params.as_object().ok_or("Tool params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown tool request field".into());
    }
    if method == "tools.call" {
        for key in ["sessionId", "name"] {
            let value = params
                .get(key)
                .and_then(serde_json::Value::as_str)
                .ok_or("Missing or invalid tool request text")?;
            if value.trim().is_empty() || value.len() > MAX_TOOL_REQUEST_TEXT_BYTES {
                return Err("Missing or invalid tool request text".into());
            }
        }
        if params.get("input").is_some_and(|input| !input.is_object()) {
            return Err("Plugin tool input must be a JSON object".into());
        }
    }
    Ok(())
}
/// MCP management accepts exact server names, never trimmed or coerced IDs.
/// Validate before permissions, scheduling, connection or disconnection side effects.
pub fn validate_mcp_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "mcp.list" => &[],
        "mcp.connect" | "mcp.disconnect" | "mcp.reconnect" => &["id"],
        "mcp.resources.list" | "mcp.resources.templates" | "mcp.prompts.list" => &["id"],
        "mcp.resources.read" => &["id", "uri"],
        "mcp.prompts.get" => &["id", "name", "arguments"],
        _ => return Ok(()),
    };
    let fields = params.as_object().ok_or("MCP params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown MCP request field".into());
    }
    if method != "mcp.list" {
        let id = params
            .get("id")
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing or invalid id")?;
        if id.trim().is_empty() || id.len() > MAX_MCP_SERVER_ID_BYTES {
            return Err("Missing or invalid id".into());
        }
    }
    for key in match method {
        "mcp.resources.read" => &["uri"][..],
        "mcp.prompts.get" => &["name"][..],
        _ => &[][..],
    } {
        let value = params
            .get(*key)
            .and_then(serde_json::Value::as_str)
            .ok_or("Missing or invalid MCP request text")?;
        if value.trim().is_empty() || value.len() > MAX_MCP_REQUEST_TEXT_BYTES {
            return Err("Missing or invalid MCP request text".into());
        }
    }
    if method == "mcp.prompts.get" {
        if let Some(arguments) = params.get("arguments") {
            let arguments = arguments
                .as_object()
                .ok_or("MCP prompt arguments must be an object with string values")?;
            if arguments.len() > MAX_MCP_PROMPT_ARGUMENTS {
                return Err("Too many MCP prompt arguments".into());
            }
            for (key, value) in arguments {
                let value = value
                    .as_str()
                    .ok_or("MCP prompt arguments must be an object with string values")?;
                if key.len() > MAX_MCP_PROMPT_ARGUMENT_KEY_BYTES
                    || value.len() > MAX_MCP_PROMPT_ARGUMENT_VALUE_BYTES
                {
                    return Err("MCP prompt argument exceeds its UTF-8 limit".into());
                }
            }
        }
    }
    Ok(())
}
/// Validate task controls before scheduling, lookup or cancellation side effects.
pub fn validate_task_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    if !matches!(method, "tasks.status" | "tasks.cancel") {
        return Ok(());
    }
    let fields = params.as_object().ok_or("task params must be an object")?;
    let allowed: &[&str] = if method == "tasks.status" {
        &["requestId", "originalRequest"]
    } else {
        &["requestId"]
    };
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown task request field".into());
    }
    let id = params
        .get("requestId")
        .and_then(serde_json::Value::as_str)
        .ok_or("requestId must be a string")?;
    validate_task_request_id(id)?;
    if let Some(original) = params.get("originalRequest") {
        let original = original
            .as_object()
            .ok_or("originalRequest must be an object")?;
        if original
            .keys()
            .any(|key| !matches!(key.as_str(), "method" | "params"))
        {
            return Err("unknown originalRequest field".into());
        }
        let name = original
            .get("method")
            .and_then(serde_json::Value::as_str)
            .ok_or("originalRequest method is required")?;
        if !METHODS.iter().any(|(method, _)| *method == name) {
            return Err("originalRequest must name a registered business method".into());
        }
        if original.get("params").is_some_and(|p| !p.is_object()) {
            return Err("originalRequest params must be an object".into());
        }
    }
    Ok(())
}
/// Count the actual JSON wire size without allocating a second payload string.
pub fn request_encoded_size(value: &serde_json::Value, limit: usize) -> Result<usize, String> {
    struct Budget {
        bytes: usize,
        limit: usize,
    }
    impl std::io::Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.limit.saturating_sub(self.bytes) {
                return Err(std::io::Error::other("Plugin request is too large"));
            }
            self.bytes += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut budget = Budget { bytes: 0, limit };
    serde_json::to_writer(&mut budget, value).map_err(|error| error.to_string())?;
    Ok(budget.bytes)
}
pub fn settings_selection_keys(params: &serde_json::Value) -> Result<Vec<String>, String> {
    let Some(keys) = params.get("keys") else {
        return Ok(vec!["*".into()]);
    };
    let keys: Vec<String> = serde_json::from_value(keys.clone())
        .map_err(|_| "keys must be an array of setting paths")?;
    if keys.is_empty()
        || keys.len() > MAX_SETTINGS_KEYS
        || keys.iter().any(|key| {
            key.is_empty()
                || key.len() > MAX_SETTING_PATH_BYTES
                || key.contains('*')
                || key.split('.').any(str::is_empty)
        })
    {
        return Err(
            "keys must contain 1–128 concrete setting paths of at most 512 UTF-8 bytes".into(),
        );
    }
    Ok(keys)
}
/// Validate settings shapes before resource authorization or endpoint side effects.
pub fn validate_settings_params(method: &str, params: &serde_json::Value) -> Result<(), String> {
    let allowed: &[&str] = match method {
        "settings.read" => &["keys", "includeSecrets"],
        "settings.describe" => &["keys"],
        "settings.patch" => &["updates", "scope"],
        "ui.settings" => &["tab"],
        "pluginSettings.read" => &[],
        "pluginSettings.write" => &["values"],
        _ => return Ok(()),
    };
    let fields = params
        .as_object()
        .ok_or("settings params must be an object")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("unknown settings request field".into());
    }
    if method == "pluginSettings.read" {
        return Ok(());
    }
    if method == "pluginSettings.write" {
        let values = params
            .get("values")
            .and_then(serde_json::Value::as_object)
            .ok_or("values must be an object")?;
        if values.is_empty() || values.len() > MAX_PLUGIN_SETTING_KEYS {
            return Err("values must contain 1–64 settings".into());
        }
        if values.keys().any(|key| {
            key.is_empty()
                || key.len() > 64
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }) {
            return Err("plugin setting names must be 1–64 ASCII letters, digits, _ or -".into());
        }
        if values.values().any(|v| {
            !matches!(
                v,
                serde_json::Value::Bool(_)
                    | serde_json::Value::Number(_)
                    | serde_json::Value::String(_)
            )
        }) {
            return Err("plugin setting values must be boolean, number or string".into());
        }
        if serde_json::to_vec(values).map_or(true, |bytes| bytes.len() > 16 * 1024) {
            return Err("plugin settings exceed 16 KiB".into());
        }
        return Ok(());
    }
    if method == "ui.settings" {
        if !params
            .get("tab")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|tab| SETTINGS_TABS.contains(&tab))
        {
            return Err("Unknown settings tab".into());
        }
        return Ok(());
    }
    if method == "settings.patch" {
        if !params
            .get("updates")
            .is_some_and(serde_json::Value::is_object)
        {
            return Err("updates must be an object".into());
        }
        if let Some(scope) = params.get("scope") {
            if !matches!(scope.as_str(), Some("user" | "workspace")) {
                return Err("scope must be user or workspace".into());
            }
        }
    } else {
        settings_selection_keys(params)?;
        if params
            .get("includeSecrets")
            .is_some_and(|value| !value.is_boolean())
        {
            return Err("includeSecrets must be boolean".into());
        }
    }
    Ok(())
}
#[cfg(test)]
mod settings_param_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn chat_update_params_are_closed() {
        validate_chat_params(
            "chat.update",
            &json!({"sessionId":"s","messageId":"m","text":"hi","done":false}),
        )
        .unwrap();
        for bad in [
            json!({"sessionId":"s","text":"hi"}),
            json!({"sessionId":"s","messageId":"m"}),
            json!({"sessionId":"s","messageId":"m","text":"hi","done":"yes"}),
            json!({"sessionId":"s","messageId":"m","text":"hi","role":"user"}),
        ] {
            assert!(validate_chat_params("chat.update", &bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn chat_append_params_are_closed_and_bounded() {
        validate_chat_params("chat.append", &json!({"sessionId":"s","text":"hi"})).unwrap();
        validate_chat_params(
            "chat.append",
            &json!({"sessionId":"s","text":"hi","tools":[{"name":"Search","input":{"q":1},"result":"ok","success":true}]}),
        )
        .unwrap();
        for bad in [
            json!({"sessionId":"s"}),
            json!({"sessionId":"s","text":" "}),
            json!({"sessionId":"s","text":"hi","role":"user"}),
            json!({"sessionId":"s","text":"hi","tools":{}}),
            json!({"sessionId":"s","text":"hi","tools":[{"name":""}]}),
            json!({"sessionId":"s","text":"hi","tools":[{"name":"a","extra":1}]}),
            json!({"sessionId":"s","text":"hi","tools":[{"name":"a","success":"yes"}]}),
        ] {
            assert!(validate_chat_params("chat.append", &bad).is_err(), "{bad}");
        }
        let many = (0..=MAX_APPEND_TOOLS)
            .map(|_| json!({"name":"a"}))
            .collect::<Vec<_>>();
        assert!(
            validate_chat_params(
                "chat.append",
                &json!({"sessionId":"s","text":"hi","tools":many})
            )
            .is_err()
        );
    }
    #[test]
    fn extension_requests_reject_ignored_fields_and_malformed_defaults() {
        for method in ["extensions.list", "skills.list", "agents.list"] {
            validate_extension_params(method, &json!({})).unwrap();
            assert!(validate_extension_params(method, &json!({"id":"ignored"})).is_err());
        }
        for method in ["extensions.install", "skills.install", "mcp.install"] {
            validate_extension_params(method, &json!({"source":"plugin.pvix"})).unwrap();
            validate_extension_params(method, &json!({"source":"plugin.pvix","id":""})).unwrap();
            for key in ["id", "source"] {
                for value in [json!(null), json!(42), json!(false)] {
                    let mut params = json!({"source":"plugin.pvix"});
                    params[key] = value;
                    assert!(validate_extension_params(method, &params).is_err());
                }
            }
        }
        for kind in ["plugin", "skill", "mcp"] {
            validate_extension_params(
                "extensions.install",
                &json!({"source":"package","kind":kind}),
            )
            .unwrap();
        }
        for value in [json!(null), json!(42), json!("unknown")] {
            assert!(
                validate_extension_params(
                    "extensions.install",
                    &json!({"source":"package","kind":value})
                )
                .is_err()
            );
        }
        for method in ["skills.remove", "mcp.remove", "skills.load"] {
            validate_extension_params(method, &json!({"id":"component"})).unwrap();
            assert!(validate_extension_params(method, &json!({"id":" "})).is_err());
        }
        for method in ["skills.enable", "mcp.enable", "extensions.enable"] {
            let mut params = json!({"id":"component","enabled":true});
            if method.starts_with("extensions.") {
                params["kind"] = json!("plugin");
            }
            validate_extension_params(method, &params).unwrap();
            params["enabled"] = json!("false");
            assert!(validate_extension_params(method, &params).is_err());
        }
        for method in ["skills.install", "mcp.install"] {
            assert!(
                validate_extension_params(method, &json!({"source":"package","kind":"plugin"}))
                    .is_err()
            );
        }
    }
    #[test]
    fn settings_ui_requires_a_known_tab_and_closed_fields() {
        for tab in SETTINGS_TABS {
            validate_settings_params("ui.settings", &json!({"tab":tab})).unwrap();
        }
        for params in [
            json!({}),
            json!({"tab":null}),
            json!({"tab":42}),
            json!({"tab":"unknown"}),
            json!({"tab":" plugins "}),
            json!({"tab":"plugins","workspace":"other"}),
        ] {
            assert!(validate_settings_params("ui.settings", &params).is_err());
        }
    }
    #[test]
    fn chat_requests_are_closed_and_validate_optional_routing_before_admission() {
        for method in ["chat.list", "workspace.current"] {
            validate_chat_params(method, &json!({})).unwrap();
            assert!(validate_chat_params(method, &json!({"workspace":"other"})).is_err());
        }
        for method in [
            "chat.get",
            "chat.messages",
            "chat.cancel",
            "chat.delete",
            "chat.copy",
            "chat.exportMarkdown",
            "workspace.open",
        ] {
            validate_chat_params(method, &json!({"sessionId":"session"})).unwrap();
            for params in [
                json!({}),
                json!({"sessionId":null}),
                json!({"sessionId":" "}),
                json!({"sessionId":"session","extra":true}),
            ] {
                assert!(validate_chat_params(method, &params).is_err());
            }
        }
        validate_chat_params("chat.send",&json!({"sessionId":"session","prompt":"Hello","model":"model","apiProfileId":"profile"})).unwrap();
        for value in [
            json!(null),
            json!(1),
            json!(false),
            json!(" "),
            json!("x".repeat(MAX_TOOL_REQUEST_TEXT_BYTES + 1)),
        ] {
            for key in ["prompt", "sessionId", "model", "apiProfileId"] {
                let mut params = json!({"sessionId":"session","prompt":"Hello"});
                params[key] = value.clone();
                assert!(validate_chat_params("chat.send", &params).is_err(), "{key}");
            }
        }
        for params in [
            json!({}),
            json!({"title":null}),
            json!({"title":"会话".repeat(100)}),
        ] {
            validate_chat_params("chat.create", &params).unwrap();
        }
        assert!(
            validate_chat_params("chat.rename", &json!({"sessionId":"session","title":null}))
                .is_err()
        );
        assert!(validate_chat_params("chat.create", &json!({"title":"x".repeat(201)})).is_err());
    }
    #[test]
    fn chat_workspace_accepts_session_metadata_and_rejects_invalid_optional_values() {
        validate_chat_workspace_params(
            "workspace.panels.create",
            &json!({"sessionId":"session","id":"panel","title":"Panel","html":"<p>Panel</p>"}),
        )
        .unwrap();
        for optional in [
            json!({}),
            json!({"html":null,"panelId":null}),
            json!({"html":"","panelId":"panel"}),
        ] {
            let mut params =
                json!({"sessionId":"session","id":"card","title":"Card","body":"Body"});
            params
                .as_object_mut()
                .unwrap()
                .extend(optional.as_object().unwrap().clone());
            validate_chat_workspace_params("chat.cards.upsert", &params).unwrap();
        }
        for (field, value) in [
            ("html", json!(1)),
            ("panelId", json!(false)),
            ("extra", json!(true)),
        ] {
            let mut params =
                json!({"sessionId":"session","id":"card","title":"Card","body":"Body"});
            params[field] = value;
            assert!(validate_chat_workspace_params("chat.cards.upsert", &params).is_err());
        }
        assert!(
            validate_chat_workspace_params(
                "chat.cards.list",
                &json!({"sessionId":"session","id":"other"})
            )
            .is_err()
        );
        assert!(
            validate_chat_workspace_params(
                "workspace.panels.rename",
                &json!({"sessionId":"session","id":"panel","title":" "})
            )
            .is_err()
        );
    }
    #[test]
    fn page_params_are_closed_and_unicode_limits_match_native_storage() {
        validate_page_params("pages.list", &serde_json::json!({})).unwrap();
        for method in ["pages.open", "pages.remove"] {
            validate_page_params(method, &serde_json::json!({"id":"page_1"})).unwrap();
            for params in [
                serde_json::json!({"id":"../page"}),
                serde_json::json!({"id":"page","extra":true}),
            ] {
                assert!(validate_page_params(method, &params).is_err());
            }
        }
        validate_page_params(
            "pages.create",
            &serde_json::json!({"id":"page","title":"界".repeat(100),"html":"<p>Hi</p>"}),
        )
        .unwrap();
        for params in [
            serde_json::json!({"id":"page","title":"界".repeat(101),"html":"x"}),
            serde_json::json!({"id":"page","title":" ","html":"x"}),
            serde_json::json!({"id":"page","title":"Title","html":"界".repeat(MAX_PLUGIN_PAGE_HTML_BYTES/3+1)}),
            serde_json::json!({"id":"page","title":"Title","html":"x","sessionId":"other"}),
        ] {
            assert!(validate_page_params("pages.create", &params).is_err());
        }
        assert!(validate_page_params("pages.list", &serde_json::json!({"id":"page"})).is_err());
    }
    #[test]
    fn public_storage_admission_rejects_reserved_aliases_and_ambiguous_writes() {
        for key in [
            "__host_pages",
            " __host_pages",
            "\t__host_pages\n",
            "draft ",
            "../draft",
            "",
            "中文",
        ] {
            for method in [
                "storage.get",
                "storage.set",
                "storage.readVersioned",
                "storage.remove",
                "storage.compareAndSet",
            ] {
                assert!(
                    validate_storage_params(
                        method,
                        &json!({"key":key,"value":null,"expectedRevision":"initial"})
                    )
                    .is_err()
                );
            }
            assert!(validate_storage_key(key).is_err());
        }
        for method in ["storage.get", "storage.remove", "storage.readVersioned"] {
            validate_storage_params(method, &json!({"key":"draft.v1"})).unwrap();
            assert!(validate_storage_params(method, &json!({"key":"draft","extra":true})).is_err());
        }
        validate_storage_params("storage.set", &json!({"key":"draft","value":null})).unwrap();
        for params in [
            json!({"key":"draft","expectedRevision":"initial","value":null}),
            json!({"key":"draft","expectedRevision":"initial","remove":true}),
        ] {
            validate_storage_params("storage.compareAndSet", &params).unwrap();
        }
        for params in [
            json!({"key":"draft","expectedRevision":"initial"}),
            json!({"key":"draft","expectedRevision":"bad","value":null}),
            json!({"key":"draft","expectedRevision":"initial","remove":true,"value":null}),
            json!({"key":"draft","expectedRevision":"initial","remove":1,"value":null}),
        ] {
            assert!(validate_storage_params("storage.compareAndSet", &params).is_err());
        }
        assert!(validate_storage_params("storage.set", &json!({"key":"draft"})).is_err());
        assert!(
            validate_storage_params(
                "storage.set",
                &json!({"key":"draft","value":"\0".repeat(200000)})
            )
            .is_err()
        );
    }

    #[test]
    fn mcp_management_shapes_preserve_exact_names_and_reject_unknown_fields() {
        validate_mcp_params("mcp.list", &json!({})).unwrap();
        assert!(validate_mcp_params("mcp.list", &json!({"id":"server"})).is_err());
        for method in ["mcp.list", "mcp.connect", "mcp.disconnect", "mcp.reconnect"] {
            for invalid in [json!(null), json!([]), json!("server")] {
                assert!(validate_mcp_params(method, &invalid).is_err());
            }
        }
        for method in ["mcp.connect", "mcp.disconnect", "mcp.reconnect"] {
            let exact = json!({"id":"  server\t中  "});
            validate_mcp_params(method, &exact).unwrap();
            assert_eq!(exact["id"], "  server\t中  ");
            for invalid in [
                json!({}),
                json!({"id":null}),
                json!({"id":1}),
                json!({"id":""}),
                json!({"id":" \t\n\u{85}\u{3000}"}),
                json!({"id":"server","unknown":true}),
                json!({"id":"server","_requestId":"must-be-stripped"}),
                json!({"id":"x".repeat(MAX_MCP_SERVER_ID_BYTES+1)}),
                json!({"id":"中".repeat(MAX_MCP_SERVER_ID_BYTES/3+1)}),
            ] {
                assert!(validate_mcp_params(method, &invalid).is_err());
            }
            validate_mcp_params(method, &json!({"id":"x".repeat(MAX_MCP_SERVER_ID_BYTES)}))
                .unwrap();
            validate_mcp_params(
                method,
                &json!({"id":"中".repeat(MAX_MCP_SERVER_ID_BYTES/3)+"x"}),
            )
            .unwrap();
        }
        validate_mcp_params("mcp.install", &json!({"source":"fixture"})).unwrap();
    }
    #[test]
    fn mcp_read_shapes_are_closed_and_prompt_arguments_are_bounded() {
        for method in [
            "mcp.resources.list",
            "mcp.resources.templates",
            "mcp.prompts.list",
        ] {
            validate_mcp_params(method, &json!({"id":"server"})).unwrap();
            assert!(validate_mcp_params(method, &json!({"id":"server","extra":true})).is_err());
        }
        validate_mcp_params(
            "mcp.resources.read",
            &json!({"id":"server","uri":"file:///report"}),
        )
        .unwrap();
        for bad in [
            json!({"id":"server"}),
            json!({"id":"server","uri":" "}),
            json!({"id":"server","uri":1}),
        ] {
            assert!(validate_mcp_params("mcp.resources.read", &bad).is_err());
        }
        for arguments in [json!({}), json!({"topic":"","内容":"  exact value  "})] {
            validate_mcp_params(
                "mcp.prompts.get",
                &json!({"id":"server","name":"review","arguments":arguments}),
            )
            .unwrap();
        }
        let many: serde_json::Map<String, serde_json::Value> = (0..MAX_MCP_PROMPT_ARGUMENTS + 1)
            .map(|i| (format!("key{i}"), json!("value")))
            .collect();
        let mut long_key = serde_json::Map::new();
        long_key.insert("界".repeat(171), json!("value"));
        for arguments in [
            json!(null),
            json!([]),
            json!({"topic":1}),
            json!(many),
            json!(long_key),
            json!({"topic":"x".repeat(MAX_MCP_PROMPT_ARGUMENT_VALUE_BYTES+1)}),
        ] {
            assert!(
                validate_mcp_params(
                    "mcp.prompts.get",
                    &json!({"id":"server","name":"review","arguments":arguments})
                )
                .is_err()
            );
        }
        assert!(
            validate_mcp_params(
                "mcp.prompts.get",
                &json!({"id":"server","name":"review","arguments":{},"extra":true})
            )
            .is_err()
        );
    }
    #[test]
    fn tool_envelopes_reject_unknown_fields_before_execution() {
        for method in ["tools.list", "tools.describe"] {
            validate_tool_params(method, &json!({})).unwrap();
            assert!(validate_tool_params(method, &json!({"sessionId":"other"})).is_err());
        }
        for input in [
            None,
            Some(json!({})),
            Some(json!({"custom":{"nested":true},"value":null})),
        ] {
            let mut params = json!({"sessionId":"session","name":"  ExactName  "});
            if let Some(input) = input {
                params["input"] = input;
            }
            validate_tool_params("tools.call", &params).unwrap();
            assert_eq!(params["name"], "  ExactName  ");
        }
        for bad in [
            json!(null),
            json!([]),
            json!({}),
            json!({"sessionId":"session","name":" "}),
            json!({"sessionId":1,"name":"Read"}),
            json!({"sessionId":"session","name":"Read","input":null}),
            json!({"sessionId":"session","name":"Read","input":[]}),
            json!({"sessionId":"session","name":"Read","unsafe":true}),
            json!({"sessionId":"session","name":"界".repeat(MAX_TOOL_REQUEST_TEXT_BYTES/3+1)}),
        ] {
            assert!(validate_tool_params("tools.call", &bad).is_err());
        }
    }
    #[test]
    fn task_controls_reject_invalid_targets_and_reauthorization_shapes() {
        for method in ["tasks.status", "tasks.cancel"] {
            validate_task_params(method, &json!({"requestId":"123:task"})).unwrap();
            for params in [
                json!({}),
                json!({"requestId":null}),
                json!({"requestId":" "}),
                json!({"requestId":"x\n"}),
                json!({"requestId":"中".repeat(54)}),
                json!({"requestId":"x","unknown":true}),
            ] {
                assert!(validate_task_params(method, &params).is_err());
            }
        }
        validate_task_params("tasks.status",&json!({"requestId":"x","originalRequest":{"method":"settings.patch","params":{"updates":{}}}})).unwrap();
        for original in [
            json!(null),
            json!({}),
            json!({"method":"tasks.cancel"}),
            json!({"method":"host.describe"}),
            json!({"method":"unknown"}),
            json!({"method":"chat.send","params":[]}),
            json!({"method":"chat.send","extra":true}),
        ] {
            assert!(
                validate_task_params(
                    "tasks.status",
                    &json!({"requestId":"x","originalRequest":original})
                )
                .is_err()
            );
        }
        assert!(
            validate_task_params(
                "tasks.cancel",
                &json!({"requestId":"x","originalRequest":{"method":"chat.send"}})
            )
            .is_err()
        );
        validate_task_params(
            "tasks.status",
            &json!({"requestId":"x".repeat(MAX_TASK_REQUEST_ID_BYTES)}),
        )
        .unwrap();
    }
    #[test]
    fn request_size_counts_escaped_wire_bytes_without_exporting_payloads() {
        let value = json!({"text":"中文\0\n"});
        let size = serde_json::to_vec(&value).unwrap().len();
        assert_eq!(request_encoded_size(&value, size).unwrap(), size);
        assert!(
            request_encoded_size(&value, size - 1)
                .unwrap_err()
                .contains("too large")
        );
        let error =
            request_encoded_size(&json!({"secret":"PRIVATE_VALUE".repeat(1000)}), 128).unwrap_err();
        assert!(!error.contains("PRIVATE_VALUE"));
        assert!(request_encoded_size(&json!({}), 0).is_err());
    }
    #[test]
    fn settings_shapes_and_authorization_keys_share_validation() {
        for (method, params) in [
            ("settings.read", json!({})),
            (
                "settings.read",
                json!({"keys":["theme","api.key"],"includeSecrets":false}),
            ),
            ("settings.describe", json!({"keys":["theme"]})),
            (
                "settings.patch",
                json!({"updates":{"theme":"dark"},"scope":"workspace"}),
            ),
        ] {
            validate_settings_params(method, &params).unwrap();
        }
        for params in [
            json!({"keys":null}),
            json!({"keys":[]}),
            json!({"keys":["*"]}),
            json!({"keys":["a..b"]}),
            json!({"keys":["中".repeat(171)]}),
            json!({"keys":vec!["theme";129]}),
            json!({"includeSecrets":"true"}),
            json!({"unknown":true}),
        ] {
            assert!(
                validate_settings_params("settings.read", &params).is_err(),
                "{params}"
            );
        }
        for params in [
            json!({}),
            json!({"updates":[]}),
            json!({"updates":{},"scope":null}),
            json!({"updates":{},"scope":"global"}),
            json!({"updates":{},"includeSecrets":true}),
        ] {
            assert!(validate_settings_params("settings.patch", &params).is_err());
        }
        assert!(
            validate_settings_params("settings.describe", &json!({"includeSecrets":true})).is_err()
        );
        assert_eq!(settings_selection_keys(&json!({})).unwrap(), vec!["*"]);
        assert!(settings_selection_keys(&json!({"keys":["x".repeat(512)]})).is_ok());
        assert!(settings_selection_keys(&json!({"keys":["line\nbreak.child"]})).is_ok());
    }
}
/// Public native/page error identities. Messages never include raw provider errors.
pub const ERROR_CODES: &[&str] = &[
    "plugin.permission_expired",
    "plugin.permission_denied",
    "plugin.permission_required",
    "plugin.context_changed",
    "plugin.timeout",
    "plugin.cancelled",
    "plugin.conflict",
    "plugin.limit_exceeded",
    "plugin.unavailable",
    "plugin.invalid_request",
    "plugin.internal",
    "plugin.disposed",
];
pub const SCOPES: &[&str] = &[
    "host.settings.read",
    "host.ui.settings",
    "host.plugin.settings",
    "host.settings.write",
    "host.settings.secrets",
    "host.security.manage",
    "host.extensions.read",
    "host.extensions.manage",
    "host.chat.read",
    "host.chat.write",
    "host.chat.append",
    "host.chat.send",
    "host.chat.cancel",
    "host.chat.export",
    "host.chat.cards.read",
    "host.chat.cards.write",
    "host.agents.read",
    "host.workspace.read",
    "host.workspace.open",
    "host.chat.delete",
    "host.tools.read",
    "host.tools.execute",
    "host.mcp.resources.read",
    "host.mcp.prompts.read",
    "host.pages",
    "host.storage.read",
    "host.storage.write",
    "host.storage.migrate",
    "host.storage.backup.delete",
    "host.documents.read",
    "host.navigation.open",
    "host.navigation.external",
    "host.workspace.contribute",
    "host.commands.manage",
];

pub const METHODS: &[(&str, &str)] = &[
    ("commands.register", "host.commands.manage"),
    ("commands.list", "host.commands.manage"),
    ("commands.remove", "host.commands.manage"),
    ("chat.delete", "host.chat.delete"),
    ("documents.open", "host.documents.read"),
    ("navigation.open", "host.navigation.open"),
    ("navigation.external", "host.navigation.external"),
    ("workspace.panels.create", "host.workspace.contribute"),
    ("workspace.panels.list", "host.workspace.contribute"),
    ("workspace.panels.open", "host.workspace.contribute"),
    ("workspace.panels.rename", "host.workspace.contribute"),
    ("workspace.panels.remove", "host.workspace.contribute"),
    ("workspace.actions.register", "host.workspace.contribute"),
    ("workspace.actions.list", "host.workspace.contribute"),
    ("workspace.actions.remove", "host.workspace.contribute"),
    ("workspace.actions.resolve", "host.workspace.contribute"),
    ("storage.migrations.status", "host.storage.migrate"),
    ("storage.migrations.preview", "host.storage.migrate"),
    ("storage.migrations.snapshot", "host.storage.migrate"),
    ("storage.migrations.commit", "host.storage.migrate"),
    ("storage.migrations.recover", "host.storage.migrate"),
    ("storage.migrations.restoreBackup", "host.storage.migrate"),
    (
        "storage.migrations.releaseBackup",
        "host.storage.backup.delete",
    ),
    ("storage.get", "host.storage.read"),
    ("storage.readVersioned", "host.storage.read"),
    ("storage.compareAndSet", "host.storage.write"),
    ("storage.set", "host.storage.write"),
    ("storage.remove", "host.storage.write"),
    ("settings.read", "host.settings.read"),
    ("settings.describe", "host.settings.read"),
    ("ui.settings", "host.ui.settings"),
    ("pluginSettings.read", "host.plugin.settings"),
    ("pluginSettings.write", "host.plugin.settings"),
    ("settings.patch", "host.settings.write"),
    ("extensions.list", "host.extensions.read"),
    ("skills.list", "host.extensions.read"),
    ("skills.load", "host.extensions.read"),
    ("mcp.list", "host.extensions.read"),
    ("extensions.install", "host.extensions.manage"),
    ("extensions.remove", "host.extensions.manage"),
    ("extensions.enable", "host.extensions.manage"),
    ("mcp.connect", "host.extensions.manage"),
    ("mcp.disconnect", "host.extensions.manage"),
    ("mcp.reconnect", "host.extensions.manage"),
    ("agents.list", "host.agents.read"),
    ("chat.create", "host.chat.write"),
    ("chat.list", "host.chat.read"),
    ("chat.messages", "host.chat.read"),
    ("chat.send", "host.chat.send"),
    ("chat.append", "host.chat.append"),
    ("chat.update", "host.chat.append"),
    ("chat.cards.upsert", "host.chat.cards.write"),
    ("chat.cards.list", "host.chat.cards.read"),
    ("chat.cards.remove", "host.chat.cards.write"),
    ("chat.exportMarkdown", "host.chat.export"),
    ("chat.copy", "host.chat.export"),
    ("chat.cancel", "host.chat.cancel"),
    ("chat.get", "host.chat.read"),
    ("chat.rename", "host.chat.write"),
    ("workspace.current", "host.workspace.read"),
    ("workspace.open", "host.workspace.open"),
    ("mcp.resources.list", "host.mcp.resources.read"),
    ("mcp.resources.read", "host.mcp.resources.read"),
    ("mcp.resources.templates", "host.mcp.resources.read"),
    ("mcp.prompts.list", "host.mcp.prompts.read"),
    ("mcp.prompts.get", "host.mcp.prompts.read"),
    ("tools.describe", "host.tools.read"),
    ("tools.list", "host.tools.read"),
    ("tools.call", "host.tools.execute"),
    ("pages.create", "host.pages"),
    ("pages.list", "host.pages"),
    ("pages.open", "host.pages"),
    ("pages.remove", "host.pages"),
    ("skills.install", "host.extensions.manage"),
    ("skills.remove", "host.extensions.manage"),
    ("skills.enable", "host.extensions.manage"),
    ("mcp.install", "host.extensions.manage"),
    ("mcp.remove", "host.extensions.manage"),
    ("mcp.enable", "host.extensions.manage"),
];
/// Retired scopes are declarations only. Their previous allow rules and grants
/// never authorize any child scope; each child needs fresh user consent.
pub const LEGACY_SCOPES: &[&str] = &["host.chat", "host.tools", "host.storage"];
pub fn legacy_replacements(scope: &str) -> &'static [&'static str] {
    match scope {
        "host.chat" => &[
            "host.chat.read",
            "host.chat.write",
            "host.chat.send",
            "host.chat.cancel",
            "host.chat.export",
            "host.chat.cards.read",
            "host.chat.cards.write",
            "host.agents.read",
            "host.workspace.read",
            "host.workspace.open",
        ],
        "host.tools" => &[
            "host.tools.read",
            "host.tools.execute",
            "host.mcp.resources.read",
            "host.mcp.prompts.read",
        ],
        "host.storage" => &["host.storage.read", "host.storage.write"],
        _ => &[],
    }
}
pub fn expand_declared_scopes(declared: &[String]) -> Vec<String> {
    let mut result = std::collections::BTreeSet::new();
    for scope in declared {
        if SCOPES.contains(&scope.as_str()) {
            result.insert(scope.clone());
        } else {
            result.extend(
                legacy_replacements(scope)
                    .iter()
                    .map(|scope| (*scope).to_owned()),
            );
        }
    }
    result.into_iter().collect()
}
/// Conditional secondary permissions are checked by native request authorization.
pub const SECONDARY_METHODS: &[(&str, &str)] = &[
    ("tools.call", "host.extensions.read"),
    ("settings.read", "host.settings.secrets"),
    ("settings.patch", "host.settings.secrets"),
    ("settings.patch", "host.security.manage"),
    ("storage.migrations.snapshot", "host.storage.read"),
    ("storage.migrations.commit", "host.storage.write"),
    ("storage.migrations.recover", "host.storage.write"),
    ("storage.migrations.restoreBackup", "host.storage.write"),
    ("storage.migrations.releaseBackup", "host.storage.migrate"),
];
pub fn scope_supports_method(scope: &str, method: &str) -> bool {
    METHODS
        .iter()
        .chain(SECONDARY_METHODS)
        .any(|(name, required)| *name == method && *required == scope)
}
pub fn required_scope(method: &str) -> Option<&'static str> {
    METHODS
        .iter()
        .find(|(name, _)| *name == method)
        .map(|(_, scope)| *scope)
}
// Task control re-authorizes the receipt's original method and secondary scopes.
// It must never be assigned a blanket primary permission.
pub const CONTROL_METHODS: &[&str] = &["tasks.status", "tasks.cancel"];
/// Metadata uses the dedicated describe endpoint in the page bridge. It grants
/// no business-data access and must not enter task receipt control routing.
pub const METADATA_METHODS: &[&str] = &["host.describe"];
pub fn method_names() -> Vec<&'static str> {
    METHODS
        .iter()
        .map(|(name, _)| *name)
        .chain(CONTROL_METHODS.iter().copied())
        .chain(METADATA_METHODS.iter().copied())
        .collect()
}
/// Reads never mutate host state; every other public method receives task admission.
pub fn tracks_task(method: &str) -> bool {
    required_scope(method).is_some()
        && !matches!(
            method,
            "storage.get"
                | "storage.readVersioned"
                | "storage.migrations.status"
                | "storage.migrations.preview"
                | "storage.migrations.snapshot"
                | "settings.read"
                | "settings.describe"
                | "pluginSettings.read"
                | "extensions.list"
                | "skills.list"
                | "skills.load"
                | "mcp.list"
                | "agents.list"
                | "chat.list"
                | "chat.get"
                | "chat.messages"
                | "workspace.current"
                | "workspace.panels.list"
                | "workspace.actions.list"
                | "workspace.actions.resolve"
                | "commands.list"
                | "chat.cards.list"
                | "pages.list"
                | "tools.list"
                | "tools.describe"
        )
}
pub fn capabilities() -> Vec<String> {
    std::iter::once(format!("sdk:{SDK_VERSION}"))
        .chain(
            method_names()
                .into_iter()
                .map(|name| format!("method:{name}")),
        )
        .chain(SCOPES.iter().map(|scope| format!("scope:{scope}")))
        .collect()
}
pub fn supports(capability: &str) -> bool {
    capability == "sdk:1"
        || capability
            .strip_prefix("scope:")
            .is_some_and(|scope| SCOPES.contains(&scope))
        || capability.strip_prefix("method:").is_some_and(|method| {
            required_scope(method).is_some()
                || CONTROL_METHODS.contains(&method)
                || METADATA_METHODS.contains(&method)
        })
}
pub fn validate_requirements(requirements: &[String]) -> Result<(), crate::PluginError> {
    let mut unique = std::collections::BTreeSet::new();
    if requirements.len() > 128 {
        return Err(crate::PluginError::InvalidInput {
            reason: "too many required host capabilities".into(),
        });
    }
    for requirement in requirements {
        if requirement.is_empty()
            || requirement.len() > 128
            || !requirement
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b":._-".contains(&byte))
            || !unique.insert(requirement)
        {
            return Err(crate::PluginError::InvalidInput {
                reason: format!("invalid or duplicate required host capability: {requirement}"),
            });
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn granular_scopes_are_independent_and_legacy_declarations_never_include_delete() {
        assert_eq!(required_scope("chat.messages"), Some("host.chat.read"));
        assert_eq!(required_scope("chat.send"), Some("host.chat.send"));
        assert_eq!(required_scope("chat.append"), Some("host.chat.append"));
        assert_eq!(required_scope("chat.update"), Some("host.chat.append"));
        assert_eq!(required_scope("chat.copy"), Some("host.chat.export"));
        assert_eq!(
            required_scope("storage.readVersioned"),
            Some("host.storage.read")
        );
        assert_eq!(
            required_scope("storage.compareAndSet"),
            Some("host.storage.write")
        );
        assert!(!tracks_task("storage.readVersioned"));
        assert!(tracks_task("storage.compareAndSet"));
        let expanded = expand_declared_scopes(&["host.chat".into(), "host.chat.send".into()]);
        assert!(expanded.contains(&"host.chat.send".into()));
        assert!(!expanded.contains(&"host.chat.delete".into()));
        assert!(!expanded.contains(&"host.chat".into()));
        assert!(supports("scope:host.tools.execute"));
        assert!(!supports("scope:host.tools"));
    }
    #[test]
    fn advertised_methods_are_unique_scoped_and_admissible() {
        let mut seen = std::collections::BTreeSet::new();
        for (method, scope) in METHODS {
            assert!(seen.insert(*method));
            assert!(SCOPES.contains(scope));
            assert!(supports(&format!("method:{method}")));
        }
        for method in CONTROL_METHODS.iter().chain(METADATA_METHODS) {
            assert!(seen.insert(*method));
            assert!(supports(&format!("method:{method}")));
            assert!(required_scope(method).is_none());
        }
        assert_eq!(seen.len(), method_names().len());
        assert!(tracks_task("chat.rename"));
        assert!(tracks_task("workspace.actions.register"));
        assert!(!tracks_task("chat.messages"));
        assert!(!tracks_task("storage.get"));
        assert!(tracks_task("storage.set"));
        assert!(tracks_task("storage.remove"));
        assert!(!tracks_task("unknown"));
        assert!(supports("method:tasks.status"));
        assert!(required_scope("tasks.status").is_none());
        assert!(supports("sdk:1"));
        assert!(!supports("sdk:2"));
        assert!(!supports("method:unknown"));
        assert!(validate_requirements(&["sdk:1".into(), "sdk:1".into()]).is_err());
    }
    #[test]
    fn describe_metadata_capability_is_admitted_without_business_scope_or_task_control() {
        assert!(method_names().contains(&"host.describe"));
        assert!(capabilities().contains(&"method:host.describe".to_string()));
        assert!(supports("method:host.describe"));
        assert!(required_scope("host.describe").is_none());
        assert!(!tracks_task("host.describe"));
        assert!(!CONTROL_METHODS.contains(&"host.describe"));
        assert!(
            SCOPES
                .iter()
                .all(|scope| !scope_supports_method(scope, "host.describe"))
        );
        let manifest = crate::PluginManifest::parse_manifest_text(r#"{"name":"describe-client","version":"1.0.0","requiredCapabilities":["method:host.describe"]}"#).unwrap();
        assert!(manifest.validate_host_compatibility("1.5.0").is_ok());
    }
}

#[cfg(test)]
mod plugin_settings_scope_tests {
    use super::*;

    /// The host rejects any request whose scope the manifest did not declare, so a plugin that
    /// uses `PoemHost.pluginSettings` must declare `host.plugin.settings`.
    #[test]
    fn plugin_settings_methods_need_the_declared_plugin_settings_scope() {
        assert_eq!(
            required_scope("pluginSettings.read"),
            Some("host.plugin.settings")
        );
        assert_eq!(
            required_scope("pluginSettings.write"),
            Some("host.plugin.settings")
        );
        assert!(expand_declared_scopes(&[]).is_empty());
        assert_eq!(
            expand_declared_scopes(&["host.plugin.settings".into()]),
            vec!["host.plugin.settings".to_string()]
        );
    }

    #[test]
    fn plugin_settings_scope_is_a_real_catalog_scope_and_validates_writes() {
        assert!(SCOPES.contains(&"host.plugin.settings"));
        assert!(
            validate_settings_params(
                "pluginSettings.write",
                &serde_json::json!({"values": {"enabled": true}})
            )
            .is_ok()
        );
        for bad in [
            serde_json::json!({}),
            serde_json::json!({"values": {}}),
            serde_json::json!({"values": {"enabled": null}}),
            serde_json::json!({"values": {"nested": {"a": 1}}}),
            serde_json::json!({"values": {"bad key": true}}),
            serde_json::json!({"values": {"ok": true}, "extra": 1}),
        ] {
            assert!(
                validate_settings_params("pluginSettings.write", &bad).is_err(),
                "{bad}"
            );
        }
    }
}
