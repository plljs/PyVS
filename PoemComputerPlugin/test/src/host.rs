//! Client for the host-call channel: a plugin process asks the Poem host to run a host method
//! (`chat.messages`, `tools.call`, `chat.send`, ...) exactly as a plugin page would.
//!
//! Requests are files in `${PLUGIN_DATA}/host-requests/`, answers appear in
//! `${PLUGIN_DATA}/host-responses/`. The host applies the same manifest scope check, user
//! authorization prompt and audit as for pages, so the plugin must declare the scope (for example
//! `host.chat.read`) in `plugin.json` and the user must allow it.

use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct HostError {
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

fn data_dir() -> Result<PathBuf, HostError> {
    std::env::var_os("PLUGIN_DATA")
        .map(PathBuf::from)
        .ok_or_else(|| HostError { code: "plugin.unavailable".into(), message: "PLUGIN_DATA is not set".into() })
}

fn unique_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("r{now}-{}-{}", std::process::id(), COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Calls a host method and waits for its answer (up to `timeout`; user prompts can take a while).
pub fn call(method: &str, params: Value, timeout: Duration) -> Result<Value, HostError> {
    let data = data_dir()?;
    let id = unique_id();
    let requests = data.join("host-requests");
    std::fs::create_dir_all(&requests).map_err(io_error)?;
    // Write under a name the host ignores, then rename: the host never sees a half-written file.
    let staging = requests.join(format!("{id}.tmp"));
    std::fs::write(&staging, serde_json::to_vec(&json!({"method": method, "params": params})).map_err(json_error)?).map_err(io_error)?;
    std::fs::rename(&staging, requests.join(format!("{id}.json"))).map_err(io_error)?;

    let response = data.join("host-responses").join(format!("{id}.json"));
    let start = Instant::now();
    loop {
        if let Ok(bytes) = std::fs::read(&response) {
            let _ = std::fs::remove_file(&response);
            let value: Value = serde_json::from_slice(&bytes).map_err(json_error)?;
            return if value.get("ok").and_then(Value::as_bool) == Some(true) {
                Ok(value.get("result").cloned().unwrap_or(Value::Null))
            } else {
                let error = value.get("error");
                Err(HostError {
                    code: error.and_then(|e| e.get("code")).and_then(Value::as_str).unwrap_or("plugin.internal").into(),
                    message: error.and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or("Host request failed").into(),
                })
            };
        }
        if start.elapsed() > timeout {
            let _ = std::fs::remove_file(requests.join(format!("{id}.json")));
            return Err(HostError { code: "plugin.timeout".into(), message: "Host did not answer in time".into() });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The full message list of a chat session (`host.chat.read`).
pub fn chat_messages(session_id: &str) -> Result<Vec<Value>, HostError> {
    let result = call("chat.messages", json!({"sessionId": session_id}), Duration::from_secs(300))?;
    Ok(result.as_array().cloned().unwrap_or_default())
}

/// Writes a plugin message (and optional tool records) into a chat (`host.chat.append`). The host
/// labels it with this plugin's name; it is never replayed to the model as its own reply.
pub fn chat_append(session_id: &str, text: &str, tools: Vec<Value>) -> Result<String, HostError> {
    let mut params = json!({"sessionId": session_id, "text": text});
    if !tools.is_empty() {
        params["tools"] = Value::Array(tools);
    }
    // Right after claiming a message the host may still be closing that turn; retry briefly.
    let mut attempt = 0;
    let result = loop {
        match call("chat.append", params.clone(), Duration::from_secs(300)) {
            Err(error) if attempt < 20 && error.message.contains("being generated") => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            other => break other?,
        }
    };
    Ok(result.get("messageId").and_then(Value::as_str).unwrap_or_default().to_owned())
}

/// Names of the tools in a `tools.list` result. The host returns the tool schema list; accept a bare
/// array or an object holding one under `tools`, and a name at `name` or `function.name`.
pub fn tool_names_from(result: &Value) -> Vec<String> {
    let list = result.as_array().or_else(|| result.get("tools").and_then(Value::as_array));
    list.map(|tools| {
        tools
            .iter()
            .filter_map(|tool| {
                tool.get("name")
                    .or_else(|| tool.get("function").and_then(|f| f.get("name")))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The tools the host offers (`host.tools.read`): their names.
pub fn tool_names() -> Result<Vec<String>, HostError> {
    Ok(tool_names_from(&call("tools.list", json!({}), Duration::from_secs(120))?))
}

/// Replaces the text of a message this plugin wrote (`host.chat.append`), for streaming. `done:false`
/// keeps it marked as being written; the host settles it by itself if the plugin stops.
pub fn chat_update(session_id: &str, message_id: &str, text: &str, done: bool) -> Result<(), HostError> {
    call(
        "chat.update",
        json!({"sessionId": session_id, "messageId": message_id, "text": text, "done": done}),
        Duration::from_secs(300),
    )
    .map(|_| ())
}

fn io_error(error: std::io::Error) -> HostError {
    HostError { code: "plugin.internal".into(), message: error.to_string() }
}

fn json_error(error: serde_json::Error) -> HostError {
    HostError { code: "plugin.internal".into(), message: error.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `PLUGIN_DATA` is process-wide, so every test that uses it runs under this lock.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Runs `f` with `PLUGIN_DATA` pointing at a fresh temporary directory.
    fn with_plugin_data<T>(f: impl FnOnce(&std::path::Path) -> T) -> T {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: access to PLUGIN_DATA is serialized by ENV_LOCK in this test module.
        unsafe { std::env::set_var("PLUGIN_DATA", dir.path()) };
        f(dir.path())
    }

    fn json_files(dir: &std::path::Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .map(|it| it.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }

    /// A fake host: answers each request, in arrival order, with the next entry of `replies`.
    /// Returns the methods it saw. Gives up after 20 seconds.
    fn fake_host(data: PathBuf, replies: Vec<Value>) -> std::thread::JoinHandle<Vec<String>> {
        std::thread::spawn(move || {
            let requests = data.join("host-requests");
            let responses = data.join("host-responses");
            let mut seen = Vec::new();
            let mut replies = replies.into_iter();
            let deadline = Instant::now() + Duration::from_secs(20);
            while let Some(reply) = replies.next() {
                let request = loop {
                    if let Some(path) = json_files(&requests).into_iter().find(|p| p.extension().and_then(|e| e.to_str()) == Some("json")) {
                        break path;
                    }
                    assert!(Instant::now() < deadline, "no request arrived");
                    std::thread::sleep(Duration::from_millis(10));
                };
                let id = request.file_stem().unwrap().to_string_lossy().to_string();
                let value: Value = serde_json::from_slice(&std::fs::read(&request).unwrap()).unwrap();
                std::fs::remove_file(&request).unwrap();
                seen.push(value["method"].as_str().unwrap().to_owned());
                std::fs::create_dir_all(&responses).unwrap();
                std::fs::write(responses.join(format!("{id}.json")), reply.to_string()).unwrap();
            }
            seen
        })
    }

    /// A fake host answering in the background proves the file protocol end to end.
    #[test]
    fn call_round_trips_through_the_mailbox_files() {
        with_plugin_data(|data| {
            let host = fake_host(data.to_path_buf(), vec![json!({"ok": true, "result": [{"id": "m1", "role": "user"}]})]);
            let messages = chat_messages("s1").unwrap();
            assert_eq!(host.join().unwrap(), vec!["chat.messages".to_owned()]);
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0]["id"], "m1");
            // The response is consumed by the client; nothing is left behind.
            assert!(json_files(&data.join("host-responses")).is_empty());
            assert!(json_files(&data.join("host-requests")).is_empty());
        });
    }

    #[test]
    fn tool_names_are_read_from_either_schema_shape() {
        assert_eq!(tool_names_from(&json!([{"name": "Read"}, {"name": "Bash"}])), vec!["Read", "Bash"]);
        assert_eq!(tool_names_from(&json!({"tools": [{"function": {"name": "Grep"}}]})), vec!["Grep"]);
        assert!(tool_names_from(&json!("nope")).is_empty());
        assert!(tool_names_from(&json!([{"description": "no name"}])).is_empty());
    }

    #[test]
    fn call_timeout_removes_its_request_file() {
        with_plugin_data(|data| {
            // No host answers, so the call must time out and take its request back.
            let err = call("chat.messages", json!({"sessionId": "s1"}), Duration::from_millis(200)).unwrap_err();
            assert_eq!(err.code, "plugin.timeout");
            assert!(json_files(&data.join("host-requests")).is_empty(), "request file left behind");
        });
    }

    #[test]
    fn host_error_responses_map_to_host_error() {
        with_plugin_data(|data| {
            let host = fake_host(
                data.to_path_buf(),
                vec![json!({"ok": false, "error": {"code": "plugin.scope_denied", "message": "no scope"}})],
            );
            let err = chat_messages("s1").unwrap_err();
            host.join().unwrap();
            assert_eq!(err, HostError { code: "plugin.scope_denied".into(), message: "no scope".into() });
        });
    }

    #[test]
    fn chat_append_retries_while_the_host_is_generating() {
        with_plugin_data(|data| {
            let busy = json!({"ok": false, "error": {"code": "chat.busy", "message": "turn is being generated"}});
            let host = fake_host(
                data.to_path_buf(),
                vec![busy.clone(), busy, json!({"ok": true, "result": {"messageId": "m9"}})],
            );
            let id = chat_append("s1", "hello", vec![]).unwrap();
            assert_eq!(id, "m9");
            assert_eq!(host.join().unwrap(), vec!["chat.append".to_owned(); 3]);
        });
    }

    #[test]
    fn chat_append_gives_up_after_twenty_retries() {
        with_plugin_data(|data| {
            let busy = json!({"ok": false, "error": {"code": "chat.busy", "message": "turn is being generated"}});
            // One initial attempt plus 20 retries.
            let host = fake_host(data.to_path_buf(), vec![busy; 21]);
            let err = chat_append("s1", "hello", vec![]).unwrap_err();
            assert!(err.message.contains("being generated"));
            assert_eq!(host.join().unwrap().len(), 21);
        });
    }

    #[test]
    fn chat_append_does_not_retry_other_errors() {
        with_plugin_data(|data| {
            let denied = json!({"ok": false, "error": {"code": "plugin.scope_denied", "message": "forbidden"}});
            let host = fake_host(data.to_path_buf(), vec![denied]);
            let err = chat_append("s1", "hello", vec![json!({"name": "t"})]).unwrap_err();
            assert_eq!(err.code, "plugin.scope_denied");
            assert_eq!(host.join().unwrap().len(), 1);
        });
    }
}
