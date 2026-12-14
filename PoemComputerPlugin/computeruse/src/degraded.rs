//! Degraded MCP server: answers the protocol but only explains why Computer Use is not running.
//!
//! When the plugin cannot start for real (turned off in settings, driver missing, health check
//! failed), exiting with status 1 makes the host show only "server failed to start" and the user
//! never sees the reason on stderr. This server stays up instead, so the reason reaches both the
//! user (server instructions, status tool) and the model (tool result). It exposes no desktop
//! capability at all.

use serde_json::{Value, json};
use std::io::{BufRead, Write};

pub const STATUS_TOOL: &str = "computer_use_status";

/// Runs the degraded loop until the client closes stdin.
pub fn run<R: BufRead, W: Write>(reason: &str, reader: R, writer: W) -> std::io::Result<()> {
    run_with_recheck(reason, reader, writer, || None)
}

/// Like [`run`], with a hook that is asked before every answer whether the situation has changed.
///
/// `recheck` returns `Some(new_reason)` when the original reason no longer applies but the server
/// still cannot start for real (for example the user has since turned Computer Use on in Settings:
/// the process must be restarted to pick that up). The text shown to the user and the model then
/// says exactly that, instead of the stale "turned off" message that made it look like the switch
/// had not been saved.
pub fn run_with_recheck<R: BufRead, W: Write>(
    reason: &str,
    reader: R,
    mut writer: W,
    recheck: impl Fn() -> Option<String>,
) -> std::io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // Notifications (no id) never get a reply.
        let Some(id) = request.get("id").cloned() else {
            continue;
        };
        let current = recheck();
        let response = respond(current.as_deref().unwrap_or(reason), &request, id);
        writeln!(writer, "{response}")?;
        writer.flush()?;
    }
    Ok(())
}

fn respond(reason: &str, request: &Value, id: Value) -> Value {
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let result = match method {
        "initialize" => {
            let version = request
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-06-18");
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "computer-use", "version": env!("CARGO_PKG_VERSION") },
                "instructions": format!("Computer Use is NOT available: {reason}")
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": [{
            "name": STATUS_TOOL,
            "description": "Computer Use is not running. Call this to see why and what the user must do. It cannot control the desktop.",
            "inputSchema": { "type": "object", "properties": {}, "required": [] }
        }]}),
        "tools/call" => json!({
            "content": [{ "type": "text", "text": format!("Computer Use is not available: {reason}") }],
            "isError": true
        }),
        _ => {
            return json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("method not found: {method}") }
            });
        }
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_lines(input: &[&str]) -> Vec<Value> {
        let joined = input.join("\n");
        let mut out = Vec::new();
        run("it is off", joined.as_bytes(), &mut out).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn initialize_carries_the_reason_and_echoes_the_protocol_version() {
        let replies = run_lines(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        ]);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2024-11-05");
        assert!(replies[0]["result"]["instructions"].as_str().unwrap().contains("it is off"));
    }

    #[test]
    fn only_the_status_tool_is_listed_and_calling_it_reports_the_reason() {
        let replies = run_lines(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"screenshot"}}"#,
        ]);
        let tools = replies[0]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], STATUS_TOOL);
        assert_eq!(replies[1]["result"]["isError"], true);
        assert!(replies[1]["result"]["content"][0]["text"].as_str().unwrap().contains("it is off"));
    }

    #[test]
    fn notifications_get_no_reply_and_unknown_methods_error() {
        let replies = run_lines(&[
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "not json",
            r#"{"jsonrpc":"2.0","id":7,"method":"resources/list"}"#,
        ]);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["id"], 7);
        assert_eq!(replies[0]["error"]["code"], -32601);
    }
}

#[cfg(test)]
mod recheck_tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_reason_follows_the_recheck_between_requests() {
        let answers = RefCell::new(vec![None, Some("now enabled; restart Computer Use".to_string())]);
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"computer_use_status"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"computer_use_status"}}"#,
        ]
        .join("
");
        let mut out = Vec::new();
        run_with_recheck("it is off", input.as_bytes(), &mut out, || answers.borrow_mut().remove(0)).unwrap();
        let lines: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert!(lines[0]["result"]["content"][0]["text"].as_str().unwrap().contains("it is off"));
        assert!(lines[1]["result"]["content"][0]["text"].as_str().unwrap().contains("now enabled; restart"));
    }
}
