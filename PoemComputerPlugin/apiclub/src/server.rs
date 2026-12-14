//! MCP stdio server started by the Poem host. It exposes no tools; its job is to watch
//! `${PLUGIN_DATA}/settings.json` for a new `slotRequest` (or the legacy `importRequest`) written
//! by the host, then run the Helunox import: the login window runs as a child process (because the
//! window needs a main thread), the site is called with the captured session and the profiles are
//! written.
//!
//! The decision logic (`parse_request`, `should_handle`) is pure and unit-tested at the bottom of
//! this file. Features used to try out the plugin host (chat commands, chat modes, slots) live in
//! the separate `test` plugin, not here.

use crate::{import, login::Session, profiles, state};
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
            "serverInfo": { "name": "apiclub", "version": env!("CARGO_PKG_VERSION") },
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": [] }),
        _ => return json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"method not found"}}),
    };
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

/// A request older than this is a leftover from an earlier session and is ignored.
const FRESH_MS: u64 = 60_000;

/// Only one process may act on requests, however many copies the host starts: the one holding
/// this lock. The others keep trying, so one takes over if the holder exits.
fn try_lock(dir: &Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("watcher.lock")).ok()?;
    file.try_lock().ok().map(|()| file)
}

/// One pending request from `settings.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub token: u64,
}

/// Reads the pending import request, if any. The host writes `slotRequest {id:"import", token}` from
/// the button; the legacy numeric `importRequest` is still understood. A `slotRequest` for any other
/// id, or without a numeric `token`, is not an import request.
pub fn parse_request(map: &Map<String, Value>) -> Option<Request> {
    if let Some(req) = map.get("slotRequest") {
        let token = req.get("token").and_then(Value::as_u64)?;
        return (req.get("id").and_then(Value::as_str) == Some("import")).then_some(Request { token });
    }
    map.get("importRequest").and_then(Value::as_u64).map(|token| Request { token })
}

/// A request is handled once: not if it is the token already recorded as `handledRequest`, and not
/// if it is older than `FRESH_MS` (a leftover). A token in the future counts as fresh.
pub fn should_handle(token: u64, handled: Option<u64>, now: u64) -> bool {
    handled != Some(token) && now.saturating_sub(token) <= FRESH_MS
}

/// Runs `handler` and turns a panic into an `error` status, so the watcher thread keeps running.
fn run_guarded(settings: &Path, handler: impl FnOnce()) {
    if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(handler)) {
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "未知错误".into());
        state::publish(settings, "error", &format!("内部错误：{message}"), None);
    }
}

fn watch(path: PathBuf) {
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut lock: Option<std::fs::File> = None;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if lock.is_none() {
            lock = try_lock(&dir);
            if lock.is_none() {
                continue;
            }
        }
        let map = state::read(&path);
        let Some(request) = parse_request(&map) else { continue };
        let handled = map.get("handledRequest").and_then(Value::as_u64);
        if !should_handle(request.token, handled, state::now_ms()) {
            continue;
        }
        // Mark it handled before opening anything, so no second window can be started for it.
        // If the mark cannot be written, do nothing; the request is retried on the next tick.
        if state::set(&path, "handledRequest", json!(request.token)).is_err() {
            continue;
        }
        run_guarded(&path, || {
            state::publish(&path, "waiting", "请在弹出的窗口中登录 Helunox…", None);
            match perform(&path) {
                Ok(message) => state::publish(&path, "done", &message.0, Some(message.1)),
                Err(error) => state::publish(&path, "error", &error, None),
            }
        });
    }
}

fn perform(settings: &Path) -> Result<(String, usize), String> {
    let session = login_via_child(settings)?;
    state::publish(settings, "working", "登录成功，正在获取密钥和模型…", None);
    let incoming = import::import(&session)?;
    if incoming.is_empty() {
        return Err("账号下没有可用（active）的 API 密钥".into());
    }
    let target = profiles::profiles_path().ok_or("无法确定 Poem 的 API 配置文件位置")?;
    let (added, updated) = profiles::save(&target, &incoming)?;
    let models: usize = incoming.iter().map(|p| p.models.len()).sum();
    Ok((
        format!("导入完成：新增 {added} 个、更新 {updated} 个配置，共 {models} 个模型。重新打开模型设置即可看到。"),
        added + updated,
    ))
}

fn login_via_child(settings: &Path) -> Result<Session, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let profile_dir = settings.parent().unwrap_or(Path::new(".")).join(format!("login-{}", state::now_ms()));
    let output = Command::new(exe)
        .arg("login")
        .arg(&profile_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("无法打开登录窗口：{e}"))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        return Err(text.trim().lines().last().unwrap_or("登录未完成").to_string());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.trim()).map_err(|e| format!("登录结果无法解析：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn the_import_button_request_is_parsed() {
        let request = parse_request(&map(json!({"slotRequest": {"id": "import", "token": 5, "context": null}})));
        assert_eq!(request, Some(Request { token: 5 }));
    }

    #[test]
    fn the_legacy_import_request_still_means_import() {
        assert_eq!(parse_request(&map(json!({"importRequest": 9}))), Some(Request { token: 9 }));
    }

    #[test]
    fn a_slot_request_wins_over_the_legacy_request() {
        let both = map(json!({"slotRequest": {"id": "import", "token": 3}, "importRequest": 99}));
        assert_eq!(parse_request(&both), Some(Request { token: 3 }));
    }

    #[test]
    fn only_the_import_id_starts_an_import_and_chat_ids_are_ignored() {
        // The chat commands and modes belong to the test plugin; apiclub must never open a login
        // window because of them (or because of a request with no id).
        for id in [json!("cmd:chat-info"), json!("chat:reply"), json!("chat:takeover"), json!("other"), Value::Null] {
            let req = map(json!({"slotRequest": {"id": id, "token": 4}}));
            assert_eq!(parse_request(&req), None, "{id}");
        }
        assert_eq!(parse_request(&map(json!({"slotRequest": {"token": 4}}))), None);
    }

    #[test]
    fn missing_or_non_numeric_tokens_are_ignored_without_falling_back() {
        assert_eq!(parse_request(&map(json!({}))), None);
        assert_eq!(parse_request(&map(json!({"slotRequest": {"id": "import"}}))), None);
        assert_eq!(parse_request(&map(json!({"slotRequest": {"id": "import", "token": "x"}}))), None);
        assert_eq!(parse_request(&map(json!({"slotRequest": {"id": "import"}, "importRequest": 8}))), None);
        assert_eq!(parse_request(&map(json!({"importRequest": "8"}))), None);
    }

    #[test]
    fn a_request_is_handled_once_and_only_while_fresh() {
        assert!(should_handle(1_000, None, 1_500));
        assert!(!should_handle(1_000, Some(1_000), 1_500), "same token twice");
        assert!(should_handle(1_000, Some(999), 1_500));
        assert!(!should_handle(1_000, None, 1_000 + FRESH_MS + 1), "stale");
        assert!(should_handle(1_000, None, 1_000 + FRESH_MS), "boundary is still fresh");
        assert!(should_handle(5_000, None, 1_000), "a token in the future is fresh");
    }

    #[test]
    fn a_panicking_handler_publishes_an_error_and_the_next_one_still_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        run_guarded(&path, || panic!("boom"));
        let status = state::read(&path)["status"].clone();
        assert_eq!(status["state"], "error");
        assert!(status["message"].as_str().unwrap().contains("boom"));
        run_guarded(&path, || state::publish(&path, "done", "fine", None));
        assert_eq!(state::read(&path)["status"]["state"], "done");
    }

    #[test]
    fn the_initialize_reply_names_the_plugin() {
        let reply = respond(&json!({"method": "initialize", "params": {"protocolVersion": "2025-03-26"}}), json!(1));
        assert_eq!(reply["result"]["serverInfo"]["name"], "apiclub");
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
    }
}
