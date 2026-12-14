//! MCP stdio server started by the Poem host. It exposes no tools; it watches
//! `${PLUGIN_DATA}/settings.json` for a `slotRequest` written by the host and runs the matching test
//! action. Each action checks one host feature and leaves a visible trace in the chat or in the
//! published status, so the result can be seen without reading logs.
//!
//! | request id                         | what it checks                                              |
//! |------------------------------------|-------------------------------------------------------------|
//! | `cmd:ping`                         | process `/` command + `chat.append` + source label          |
//! | `cmd:history`                      | `chat.messages` (full history, needs `host.chat.read`)      |
//! | `cmd:stream`                       | `chat.append` then `chat.update` (incremental text)         |
//! | `cmd:tool`                         | tool cards in a plugin message                              |
//! | `cmd:forbidden`                    | the host refuses what the plugin may not do                 |
//! | `slot-*`                           | slot buttons (the status shows which slot was clicked)      |
//! | `chat:reply`                       | "observe" mode notice (answers `@test stats`)               |
//! | `chat:takeover`                    | "takeover" mode (`@test <text>`, `@test silent`)            |

use crate::logic::{self, Action, Request, Takeover};
use crate::{host, state};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn run() {
    if let Some(path) = state::settings_path() {
        std::thread::spawn(move || watch(path));
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = request.get("id").cloned() else { continue };
        let _ = writeln!(out, "{}", respond(&request, id));
        let _ = out.flush();
    }
}

fn respond(request: &Value, id: Value) -> Value {
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let result = match method {
        "initialize" => json!({
            "protocolVersion": request.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "test", "version": env!("CARGO_PKG_VERSION") },
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": [] }),
        _ => return json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"method not found"}}),
    };
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

/// Only one process may act on requests, however many copies the host starts: the one holding this
/// lock. The others keep trying, so one takes over if the holder exits.
fn try_lock(dir: &Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("watcher.lock")).ok()?;
    file.try_lock().ok().map(|()| file)
}

/// Runs `handler` and turns a panic into an `error` status, so the watcher thread keeps running.
fn run_guarded(settings: &Path, token: u64, handler: impl FnOnce()) {
    if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(handler)) {
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown error".into());
        state::publish_for(settings, token, "error", &format!("internal error: {message}"));
    }
}

fn watch(path: PathBuf) {
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut lock: Option<std::fs::File> = None;
    loop {
        std::thread::sleep(Duration::from_millis(300));
        if lock.is_none() {
            lock = try_lock(&dir);
            if lock.is_none() {
                continue;
            }
        }
        let map = state::read(&path);
        let Some(request) = logic::parse_request(&map) else { continue };
        let handled = map.get("handledRequest").and_then(Value::as_u64);
        if !logic::should_handle(request.token, handled, state::now_ms()) {
            continue;
        }
        // Mark it handled first so it can never run twice; if that fails, retry on the next tick.
        if state::set(&path, "handledRequest", json!(request.token)).is_err() {
            continue;
        }
        // Each request on its own thread: a slow action (a silent takeover, a stream) must not stop
        // the next request from being seen.
        let path = path.clone();
        std::thread::spawn(move || run_guarded(&path.clone(), request.token, || run_action(&path, &request)));
    }
}

fn session_id(context: &Value) -> Result<&str, String> {
    context.get("sessionId").and_then(Value::as_str).ok_or_else(|| "missing sessionId in the request context".to_owned())
}

fn report(settings: &Path, token: u64, result: Result<String, String>) {
    match result {
        Ok(message) => state::publish_for(settings, token, "done", &message),
        Err(error) => state::publish_for(settings, token, "error", &error),
    }
}

fn run_action(path: &Path, request: &Request) {
    let (token, context) = (request.token, &request.context);
    match &request.action {
        Action::CmdPing => report(path, token, cmd_ping(context)),
        Action::CmdHistory => report(path, token, cmd_history(context)),
        Action::CmdStream => report(path, token, cmd_stream(context)),
        Action::CmdTool => report(path, token, cmd_tool(context)),
        Action::CmdForbidden => report(path, token, cmd_forbidden(context)),
        Action::Slot(id) => report(path, token, slot_clicked(id, context)),
        Action::ChatReply => report(path, token, chat_reply(path, context)),
        Action::ChatTakeover => chat_takeover(path, token, context),
        Action::Unknown(other) => state::publish_for(path, token, "error", &format!("unknown request: {other}")),
    }
}

/// `/test:ping`
fn cmd_ping(context: &Value) -> Result<String, String> {
    let session = session_id(context)?;
    let args = context.get("args").and_then(Value::as_str).unwrap_or("").trim();
    let text = if args.is_empty() { "pong".to_owned() } else { format!("pong: {args}") };
    host::chat_append(session, &text, Vec::new()).map_err(|e| e.to_string())?;
    Ok(text)
}

/// `/test:history`: reads the whole chat and posts a summary.
fn cmd_history(context: &Value) -> Result<String, String> {
    let session = session_id(context)?;
    let messages = host::chat_messages(session).map_err(|e| e.to_string())?;
    let text = logic::summary(&messages);
    host::chat_append(session, &text, Vec::new()).map_err(|e| e.to_string())?;
    Ok(text)
}

/// `/test:stream`: appends the first piece, then extends the same message piece by piece.
fn cmd_stream(context: &Value) -> Result<String, String> {
    let session = session_id(context)?;
    let full = "Streaming test: this sentence appears a few characters at a time, in one message, and the message is marked complete only at the end.";
    stream_text(session, full)?;
    Ok("streamed".into())
}

fn stream_text(session: &str, full: &str) -> Result<(), String> {
    let mut shown = String::new();
    let mut message_id = String::new();
    let pieces = logic::chunks(full, 6);
    let last = pieces.len().saturating_sub(1);
    for (index, piece) in pieces.iter().enumerate() {
        shown.push_str(piece);
        if message_id.is_empty() {
            message_id = host::chat_append(session, &shown, Vec::new()).map_err(|e| e.to_string())?;
            if index == last {
                host::chat_update(session, &message_id, &shown, true).map_err(|e| e.to_string())?;
            }
        } else {
            host::chat_update(session, &message_id, &shown, index == last).map_err(|e| e.to_string())?;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(())
}

/// `/test:tool`: a plugin message carrying a tool card.
fn cmd_tool(context: &Value) -> Result<String, String> {
    let session = session_id(context)?;
    let tool = logic::tool_record("test-tool", json!({"query": "demo"}), json!({"matches": 3}));
    host::chat_append(session, "A message with a tool card from the test plugin.", vec![tool]).map_err(|e| e.to_string())?;
    Ok("tool card posted".into())
}

/// `/test:forbidden`: things the plugin must NOT be able to do. Each attempt must be refused by the
/// host; the message lists what happened so a person can see the refusals.
fn cmd_forbidden(context: &Value) -> Result<String, String> {
    let session = session_id(context)?;
    let mut lines = Vec::new();
    let mut check = |label: &str, result: Result<Value, host::HostError>| {
        lines.push(match result {
            Ok(_) => format!("FAIL — {label}: the host allowed it"),
            Err(error) => format!("ok — {label}: refused ({})", error.code),
        });
    };
    // Changing a message this plugin did not write.
    check(
        "chat.update on a message it did not write",
        host::call("chat.update", json!({"sessionId": session, "messageId": "not-mine", "text": "x"}), Duration::from_secs(60)),
    );
    // Unknown host methods and malformed parameters.
    check("unknown method", host::call("chat.nonsense", json!({}), Duration::from_secs(60)));
    check(
        "chat.append with an unknown field",
        host::call("chat.append", json!({"sessionId": session, "text": "x", "role": "user"}), Duration::from_secs(60)),
    );
    check(
        "chat.append with empty text",
        host::call("chat.append", json!({"sessionId": session, "text": "  "}), Duration::from_secs(60)),
    );
    // A scope this plugin never declared.
    check("chat.delete (scope not declared)", host::call("chat.delete", json!({"sessionId": session}), Duration::from_secs(60)));
    let text = format!("Forbidden-operations check:\n{}", lines.join("\n"));
    let failed = lines.iter().any(|l| l.starts_with("FAIL"));
    host::chat_append(session, &text, Vec::new()).map_err(|e| e.to_string())?;
    if failed { Err("the host allowed something it should have refused".into()) } else { Ok("all refused".into()) }
}

/// Slot buttons: record which one was clicked and with what context.
fn slot_clicked(id: &str, context: &Value) -> Result<String, String> {
    Ok(format!("slot {id} clicked, context: {context}"))
}

/// "observe" mode: count the notice, and answer `@test stats`.
fn chat_reply(settings: &Path, context: &Value) -> Result<String, String> {
    let session = session_id(context)?;
    let count = state::bump(settings, "repliesSeen").map_err(|e| e.to_string())?;
    let messages = host::chat_messages(session).map_err(|e| e.to_string())?;
    match logic::observe_reply(&messages) {
        Some(text) => {
            host::chat_append(session, &text, Vec::new()).map_err(|e| e.to_string())?;
            Ok(format!("answered session {session} (notice #{count})"))
        }
        None => Ok(format!("saw the end of a reply in session {session} (notice #{count})")),
    }
}

/// "takeover" mode: `@test <text>` is answered (streamed), `@test silent` is claimed and left
/// unanswered, everything else is declined at once so the built-in model answers.
fn chat_takeover(settings: &Path, token: u64, context: &Value) {
    let text = context.get("text").and_then(Value::as_str).unwrap_or("");
    match logic::takeover_decision(text) {
        Takeover::Decline => state::publish_for(settings, token, "declined", "not for the test plugin"),
        Takeover::Silent => {
            // Claim and say nothing: the host must ask the user whether to keep waiting.
            state::publish_for(settings, token, "claimed", "claimed, staying silent on purpose");
        }
        Takeover::Reply(rest) => {
            let Ok(session) = session_id(context) else {
                state::publish_for(settings, token, "error", "missing sessionId");
                return;
            };
            state::publish_for(settings, token, "claimed", "claimed");
            let reply = format!("Test plugin took over this message: {rest}");
            match stream_text(session, &reply) {
                Ok(()) => state::publish_for(settings, token, "done", "replied"),
                Err(error) => state::publish_for(settings, token, "error", &error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_initialize_reply_names_the_plugin_and_echoes_the_protocol_version() {
        let reply = respond(&json!({"method": "initialize", "params": {"protocolVersion": "2025-03-26"}}), json!(1));
        assert_eq!(reply["result"]["serverInfo"]["name"], "test");
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(reply["id"], 1);
    }

    #[test]
    fn unknown_mcp_methods_get_a_json_rpc_error() {
        let reply = respond(&json!({"method": "nope"}), json!(2));
        assert_eq!(reply["error"]["code"], -32601);
        assert_eq!(respond(&json!({"method": "tools/list"}), json!(3))["result"]["tools"], json!([]));
    }

    #[test]
    fn a_declined_takeover_publishes_declined_with_the_request_token_and_never_calls_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        chat_takeover(&path, 42, &json!({"text": "hello", "sessionId": "s1"}));
        let status = state::read(&path)["status"].clone();
        assert_eq!((status["state"].as_str(), status["token"].as_u64()), (Some("declined"), Some(42)));
    }

    #[test]
    fn a_silent_takeover_claims_and_publishes_nothing_more() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        chat_takeover(&path, 7, &json!({"text": "@test silent", "sessionId": "s1"}));
        let status = state::read(&path)["status"].clone();
        assert_eq!((status["state"].as_str(), status["token"].as_u64()), (Some("claimed"), Some(7)));
    }

    #[test]
    fn a_takeover_without_a_session_reports_an_error_instead_of_claiming() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        chat_takeover(&path, 9, &json!({"text": "@test hi"}));
        assert_eq!(state::read(&path)["status"]["state"], "error");
    }

    #[test]
    fn commands_need_a_session_in_their_context() {
        for result in [cmd_ping(&json!({})), cmd_history(&json!({})), cmd_stream(&json!({})), cmd_tool(&json!({})), cmd_forbidden(&json!({}))] {
            assert!(result.unwrap_err().contains("sessionId"));
        }
    }

    #[test]
    fn a_slot_click_reports_which_slot_and_its_context() {
        let message = slot_clicked("slot-input-toolbar", &json!({"sessionId": "s1"})).unwrap();
        assert!(message.contains("slot-input-toolbar") && message.contains("s1"));
    }

    #[test]
    fn a_panicking_handler_publishes_an_error_with_the_token_and_the_next_one_still_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        run_guarded(&path, 5, || panic!("boom"));
        let status = state::read(&path)["status"].clone();
        assert_eq!(status["state"], "error");
        assert_eq!(status["token"], 5);
        assert!(status["message"].as_str().unwrap().contains("boom"));
        run_guarded(&path, 6, || state::publish_for(&path, 6, "done", "fine"));
        assert_eq!(state::read(&path)["status"]["state"], "done");
    }

    #[test]
    fn unknown_requests_are_reported_with_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        run_action(&path, &Request { action: Action::Unknown("zzz".into()), token: 11, context: Value::Null });
        let status = state::read(&path)["status"].clone();
        assert_eq!((status["state"].as_str(), status["token"].as_u64()), (Some("error"), Some(11)));
        assert!(status["message"].as_str().unwrap().contains("zzz"));
    }
}
