//! Only actual JSON-RPC publishDiagnostics notifications enter this queue.
use crate::{
    Diagnostic, DiagnosticFile, DiagnosticSeverity, LspDiagnosticDelivery, LspDiagnosticRegistry,
    Position, Range,
};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct IncomingDiagnostics {
    files_seen: BTreeSet<String>,
    registry: LspDiagnosticRegistry,
}

fn position(value: &Value) -> Option<Position> {
    Some(Position {
        line: value.get("line")?.as_u64()?.try_into().ok()?,
        character: value.get("character")?.as_u64()?.try_into().ok()?,
    })
}

fn diagnostic(value: &Value) -> Option<Diagnostic> {
    let start = position(&value["range"]["start"])?;
    let end = position(&value["range"]["end"])?;
    if (end.line, end.character) < (start.line, start.character) {
        return None;
    }
    let severity = match value.get("severity") {
        None => DiagnosticSeverity::Unspecified,
        Some(value) => match value.as_u64()? {
            1 => DiagnosticSeverity::Error,
            2 => DiagnosticSeverity::Warning,
            3 => DiagnosticSeverity::Information,
            4 => DiagnosticSeverity::Hint,
            _ => return None,
        },
    };
    Some(Diagnostic {
        range: Range { start, end },
        severity,
        message: value.get("message")?.as_str()?.to_owned(),
    })
}

impl IncomingDiagnostics {
    pub(crate) fn observe(&mut self, message: &Value) {
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || message.get("id").is_some()
            || message.get("method").and_then(Value::as_str)
                != Some("textDocument/publishDiagnostics")
        {
            return;
        }
        let params = &message["params"];
        let Some(uri) = params["uri"]
            .as_str()
            .filter(|uri| !uri.is_empty() && uri.len() <= 8192)
        else {
            return;
        };
        let Some(items) = params["diagnostics"].as_array() else {
            return;
        };
        // A malformed snapshot must not clear prior diagnoses by being decoded
        // as an empty or partially valid replacement.
        let Some(diagnostics) = items.iter().map(diagnostic).collect::<Option<Vec<_>>>() else {
            return;
        };
        if self.files_seen.len() >= 128 && !self.files_seen.contains(uri) {
            return;
        }
        self.files_seen.insert(uri.into());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64;
        // The client has no manager language ID. Attach that real ID at delivery.
        self.registry.publish(
            "",
            DiagnosticFile {
                uri: uri.into(),
                diagnostics,
            },
            now,
        );
    }

    pub(crate) fn take(&mut self, server: &str) -> Vec<LspDiagnosticDelivery> {
        self.files_seen.clear();
        self.registry
            .check()
            .into_iter()
            .map(|mut delivery| {
                delivery.server_name = server.into();
                delivery
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn notice(items: Value) -> Value {
        json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///workspace/main.rs","diagnostics":items}})
    }
    fn item(message: &str) -> Value {
        json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":2}},"message":message})
    }
    #[test]
    fn prompt_lsp_notifications_deduplicate_and_recur_after_resolution() {
        let mut state = IncomingDiagnostics::default();
        state.observe(&notice(json!([item("first")])));
        let first = state.take("rust");
        assert_eq!(first[0].server_name, "rust");
        assert_eq!(
            first[0].files[0].diagnostics[0].severity,
            DiagnosticSeverity::Unspecified
        );
        state.observe(&notice(json!([item("first")])));
        assert!(state.take("rust").is_empty());
        state.observe(&notice(json!([item("second")])));
        assert_eq!(
            state.take("rust")[0].files[0].diagnostics[0].message,
            "second"
        );
        state.observe(&notice(json!([item("first")])));
        assert_eq!(
            state.take("rust")[0].files[0].diagnostics[0].message,
            "first"
        );
        state.observe(&notice(json!([])));
        assert!(state.take("rust").is_empty());
        state.observe(&notice(json!([item("first")])));
        assert!(!state.take("rust").is_empty());
        // A clear and recurrence in the same read must not be collapsed into
        // an unchanged snapshot of the previously delivered diagnostic.
        state.observe(&notice(json!([])));
        state.observe(&notice(json!([item("first")])));
        assert!(!state.take("rust").is_empty());
    }
    #[test]
    fn prompt_lsp_only_valid_snapshots_change_diagnostic_state() {
        let mut state = IncomingDiagnostics::default();
        state.observe(&notice(json!([item("first")])));
        state.take("rust");
        let mut malformed = item("bad");
        malformed["range"]["start"]["line"] = json!(-1);
        state.observe(&notice(json!([malformed])));
        assert!(state.take("rust").is_empty());
        state.observe(&notice(json!([item("first")])));
        assert!(state.take("rust").is_empty());
        let mut forged = notice(json!([item("forged")]));
        forged["id"] = json!(1);
        state.observe(&forged);
        state.observe(&json!({"result":{"diagnostics":[item("not a notification")]}}));
        assert!(state.take("rust").is_empty());
    }
}
