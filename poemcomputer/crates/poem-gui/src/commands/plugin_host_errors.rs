//! Public bridge errors deliberately contain no raw runtime/provider error text.
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostError {
    pub code: &'static str,
    pub message: &'static str,
    pub retryable: bool,
    pub outcome_unknown: bool,
    pub request_id: Option<String>,
}

pub fn from_reason(reason: &str, method: &str, request_id: &str, started: bool) -> HostError {
    // Internal strings remain transitional. Classification only selects a public
    // constant, and can never interpolate secret-bearing details into a response.
    let lower = reason.to_ascii_lowercase();
    let mutating = poem_plugins::host_contract::tracks_task(method) || method == "tasks.cancel";
    let outcome_unknown = (started && mutating)
        || lower.contains("unknown outcome")
        || lower.contains("outcome_unknown")
        || lower.contains("outcome may be unknown");
    let extension_management = matches!(
        method,
        "extensions.install"
            | "extensions.remove"
            | "extensions.enable"
            | "skills.install"
            | "skills.remove"
            | "skills.enable"
            | "mcp.install"
            | "mcp.remove"
            | "mcp.enable"
    );
    let (code, message, transient) = if lower.contains("lease expired") {
        (
            "plugin.permission_expired",
            "Permission lease expired. Request authorization again.",
            false,
        )
    } else if lower.contains("blacklist")
        || lower.contains("denied by user")
        || lower.contains("permission denied")
    {
        (
            "plugin.permission_denied",
            "Permission was denied. Review the plugin permissions.",
            false,
        )
    } else if lower.contains("manifest must declare") || lower.contains("permission required") {
        (
            "plugin.permission_required",
            "The plugin must declare the required permission.",
            false,
        )
    } else if lower.contains("changed") || lower.contains("revoked") || lower.contains("obsolete") {
        (
            "plugin.context_changed",
            "The plugin, workspace or permissions changed. Reload its current state.",
            false,
        )
    } else if lower.contains("timed out") || lower.contains("deadline exceeded") {
        (
            "plugin.timeout",
            "The host request timed out. Check its task status before retrying.",
            true,
        )
    } else if lower.contains("cancel") {
        (
            "plugin.cancelled",
            "Cancellation was requested. A started operation may still have completed.",
            false,
        )
    } else if lower.contains("conflict")
        || lower.contains("already running")
        || lower.contains("request id")
    {
        (
            "plugin.conflict",
            "The request conflicts with existing state. Read the current state before continuing.",
            false,
        )
    } else if lower.contains("too many")
        || lower.contains("quota")
        || lower.contains("too large")
        || lower.contains("exceeds")
        || lower.contains("budget exceeded")
        || lower.contains("pagination exceeded")
        || lower.contains("pagination limit exceeded")
    {
        (
            "plugin.limit_exceeded",
            "A host resource or request limit was reached.",
            false,
        )
    } else if lower.contains("not found")
        || lower.contains("unavailable")
        || lower.contains("disabled")
    {
        (
            "plugin.unavailable",
            "The requested plugin resource or service is unavailable.",
            true,
        )
    } else if lower.starts_with("invalid ")
        || lower.starts_with("unknown ")
        || lower.starts_with("missing or invalid ")
        || lower.contains("must be ")
        || lower.contains("not editable through this endpoint")
    {
        (
            "plugin.invalid_request",
            "The host request is invalid. Check its method and parameters.",
            false,
        )
    } else {
        (
            "plugin.internal",
            "The host request failed. Check plugin diagnostics for its request identifier.",
            false,
        )
    };
    HostError {
        code,
        message: if outcome_unknown && extension_management {
            "The extension operation may be partially committed. Inspect task status and pending recovery in plugin management before retrying. Do not automatically retry."
        } else if outcome_unknown {
            "The operation outcome is unknown. Inspect task status and affected state; do not automatically retry."
        } else {
            message
        },
        retryable: transient && !outcome_unknown && !mutating,
        outcome_unknown,
        request_id: (!request_id.is_empty()
            && request_id.len() <= 256
            && request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b)))
        .then(|| request_id.to_owned()),
    }
}

pub fn sanitize_task_receipt(value: &mut serde_json::Value) {
    let Some(reason) = value.get("error").and_then(serde_json::Value::as_str) else {
        return;
    };
    let method = value["method"].as_str().unwrap_or("");
    let request_id = value["requestId"].as_str().unwrap_or("");
    // Retained legacy task entries do not carry the authorization/execution
    // boundary. Their mutation error must therefore be treated conservatively.
    let safe = from_reason(reason, method, request_id, true);
    value["error"] = serde_json::to_value(safe).unwrap_or(serde_json::Value::Null);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_extension_mutations_direct_user_to_recovery_without_leaking_details() {
        for method in [
            "extensions.install",
            "extensions.remove",
            "extensions.enable",
            "skills.install",
            "skills.remove",
            "skills.enable",
            "mcp.install",
            "mcp.remove",
            "mcp.enable",
        ] {
            let error = from_reason(
                "authority revoked PRIVATE_PATH",
                method,
                "request:recovery",
                true,
            );
            assert!(error.outcome_unknown);
            assert!(!error.retryable);
            assert!(error.message.contains("pending recovery"));
            assert!(
                !serde_json::to_string(&error)
                    .unwrap()
                    .contains("PRIVATE_PATH")
            );
            assert!(
                !from_reason("permission denied", method, "request:recovery", false)
                    .message
                    .contains("partially committed")
            );
        }
    }
    #[test]
    fn messages_never_export_runtime_details_and_started_mutations_never_retry() {
        let error = from_reason(
            "request timed out: api_key=DO_NOT_EXPORT path=D:/private",
            "tools.call",
            "123:demo",
            true,
        );
        assert_eq!(error.code, "plugin.timeout");
        assert!(error.outcome_unknown);
        assert!(!error.retryable);
        assert!(
            !serde_json::to_string(&error)
                .unwrap()
                .contains("DO_NOT_EXPORT")
        );
        let denied = from_reason(
            "Plugin permission denied by user",
            "tools.call",
            "123:demo",
            false,
        );
        assert_eq!(denied.code, "plugin.permission_denied");
        assert!(!denied.outcome_unknown);
        let read = from_reason("service unavailable", "settings.read", "123:demo", true);
        assert!(read.retryable);
        assert!(!read.outcome_unknown);
    }
    #[test]
    fn catalog_budget_errors_have_limit_code_without_raw_cursor_or_unsafe_retry() {
        for reason in [
            "MCP tools/list: catalog pagination JSON budget exceeded PRIVATE_CURSOR",
            "MCP resources/list: catalog pagination item budget exceeded",
            "MCP prompts/list pagination exceeded 1024 pages",
            "MCP prompts/list: pagination limit exceeded",
        ] {
            let error = from_reason(reason, "tools.list", "123:catalog", true);
            assert_eq!(error.code, "plugin.limit_exceeded");
            assert!(!error.retryable);
            assert!(!error.outcome_unknown);
            assert!(
                !serde_json::to_string(&error)
                    .unwrap()
                    .contains("PRIVATE_CURSOR")
            );
            let mutating = from_reason(reason, "tools.call", "123:catalog", true);
            assert!(mutating.outcome_unknown);
            assert!(!mutating.retryable);
        }
        assert_eq!(
            from_reason("deadline exceeded", "tools.list", "", true).code,
            "plugin.timeout"
        );
    }
}
