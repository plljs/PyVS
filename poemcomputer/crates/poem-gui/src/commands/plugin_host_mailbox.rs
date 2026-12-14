//! Host-call channel for plugin *processes* (the page bridge covers plugin pages).
//!
//! A process writes `${PLUGIN_DATA}/host-requests/<id>.json` = `{"method","params"}`; the host
//! runs it through the same `plugin_host_request` entry the page bridge uses, so the manifest
//! scope check, user authorization prompt, audit log, cancellation and timeouts all apply
//! unchanged, and answers in `${PLUGIN_DATA}/host-responses/<id>.json`.
//!
//! The plugin identity comes from the directory the request was found in, never from the
//! request. A native process already runs with the user's rights, so this channel gives it no
//! power it lacks; it makes the plugin go through the same permission prompts as a page.

use crate::GuiState;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

const REQUESTS: &str = "host-requests";
const RESPONSES: &str = "host-responses";
const MAX_REQUEST_BYTES: u64 = 2 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const RESPONSE_TTL: std::time::Duration = std::time::Duration::from_secs(600);

/// Plugin ids are stored as lowercase hex of their bytes in the data directory name.
fn id_from_dir(name: &str) -> Option<String> {
    if name.is_empty()
        || name.len() % 2 != 0
        || !name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let bytes = (0..name.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&name[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok().filter(|id| plugin_id_ok(id))
}

/// The decoded id is used as an identity, so it must not carry path syntax or control characters.
fn plugin_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id != "."
        && id != ".."
        && id.chars().all(|c| !c.is_control() && c != '/' && c != '\\')
}

fn request_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn write_response(dir: &Path, id: &str, body: &Value) {
    let mut bytes = serde_json::to_vec(body).unwrap_or_default();
    if bytes.len() > MAX_RESPONSE_BYTES {
        bytes = serde_json::to_vec(&json!({
            "ok": false,
            "error": {"code": "plugin.limit_exceeded", "message": "Response exceeds 8 MiB", "retryable": false}
        }))
        .unwrap_or_default();
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = poem_config::private_file::write_atomic(&dir.join(format!("{id}.json")), &bytes);
}

fn read_request(request: &Path) -> Result<(String, Value), String> {
    if std::fs::metadata(request).map_err(|e| e.to_string())?.len() > MAX_REQUEST_BYTES {
        return Err("Request exceeds 2 MiB".into());
    }
    let value: Value = serde_json::from_slice(&std::fs::read(request).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let method = value
        .get("method")
        .and_then(Value::as_str)
        .ok_or("Missing method")?
        .to_owned();
    let params = value.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return Err("params must be an object".into());
    }
    Ok((method, params))
}

async fn handle(app: AppHandle, plugin_id: String, data: PathBuf, id: String, request: PathBuf) {
    let responses = data.join(RESPONSES);
    let parsed = read_request(&request);
    // Claimed: remove the request so it can never run twice.
    let _ = std::fs::remove_file(&request);
    let (method, mut params) = match parsed {
        Ok(value) => value,
        Err(message) => {
            write_response(
                &responses,
                &id,
                &json!({"ok": false, "error": {"code": "plugin.invalid_request", "message": message, "retryable": false}}),
            );
            return;
        }
    };
    // Same correlation id the page bridge uses, so tasks.status / tasks.cancel work for processes too.
    if let Some(map) = params.as_object_mut() {
        map.entry("_requestId")
            .or_insert_with(|| json!(format!("proc:{plugin_id}:{id}")));
    }
    let state = app.state::<GuiState>();
    let outcome =
        super::plugin_host::plugin_host_request(plugin_id, method, Some(params), None, state).await;
    let body = match outcome {
        Ok(result) => json!({"ok": true, "result": result}),
        Err(error) => {
            json!({"ok": false, "error": serde_json::to_value(&error).unwrap_or(Value::Null)})
        }
    };
    write_response(&responses, &id, &body);
}

/// The request id of a `<id>.json` file. Anything else (`.tmp` staging files from the client,
/// claimed or unrelated files, bad ids) is not a request.
fn request_file_id(path: &Path) -> Option<String> {
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    let id = path.file_stem().and_then(|s| s.to_str())?;
    request_id_ok(id).then(|| id.to_owned())
}

/// Moves a request out of the `.json` namespace so it runs at most once. A crash after this point
/// leaves a `.claimed` file, which is never run again.
fn claim_request(path: &Path) -> Option<PathBuf> {
    let claimed = path.with_extension("claimed");
    std::fs::rename(path, &claimed).ok()?;
    Some(claimed)
}

fn older_than(entry: &std::fs::DirEntry, ttl: std::time::Duration) -> bool {
    entry
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > ttl)
}

fn sweep(app: &AppHandle, root: &Path, gate: &Arc<tokio::sync::Semaphore>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let data = entry.path();
        let Some(plugin_id) = data
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(id_from_dir)
        else {
            continue;
        };
        if let Ok(files) = std::fs::read_dir(data.join(REQUESTS)) {
            for file in files.flatten() {
                let path = file.path();
                if path.extension().and_then(|e| e.to_str()) == Some("claimed") {
                    // Left behind by a crash after claiming; it is never run, only removed.
                    if older_than(&file, RESPONSE_TTL) {
                        let _ = std::fs::remove_file(&path);
                    }
                    continue;
                }
                let Some(id) = request_file_id(&path) else {
                    continue;
                };
                // Too many in flight: leave the file for the next sweep instead of queueing unboundedly.
                let Ok(permit) = gate.clone().try_acquire_owned() else {
                    return;
                };
                // Claim before queueing: the handler runs later, and a sweep in the meantime must not see the file again.
                let Some(path) = claim_request(&path) else {
                    continue;
                };
                let (app, plugin_id, data) = (app.clone(), plugin_id.clone(), data.clone());
                tauri::async_runtime::spawn(async move {
                    handle(app, plugin_id, data, id, path).await;
                    drop(permit);
                });
            }
        }
        // Responses nobody collected are removed after a while.
        if let Ok(files) = std::fs::read_dir(data.join(RESPONSES)) {
            for file in files.flatten() {
                if older_than(&file, RESPONSE_TTL) {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
    }
}

/// Starts the watcher. Cheap when no plugin has a `host-requests` directory.
pub fn start(app: AppHandle) {
    let Some(root) = poem_plugins::plugin_settings::data_dir("x")
        .parent()
        .map(Path::to_path_buf)
    else {
        return;
    };
    let gate = Arc::new(tokio::sync::Semaphore::new(8));
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            let (app, root, gate) = (app.clone(), root.clone(), gate.clone());
            let _ = tokio::task::spawn_blocking(move || sweep(&app, &root, &gate)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_comes_only_from_a_hex_directory_name() {
        assert_eq!(id_from_dir("61706963"), Some("apic".into()));
        for bad in ["", "6", "zz", "6A", "..", "61/62"] {
            assert_eq!(id_from_dir(bad), None, "{bad}");
        }
    }

    #[test]
    fn plugin_id_decoding_edge_cases() {
        // Lowercase hex only; the directory names are written lowercase.
        assert_eq!(id_from_dir("6170696a"), Some("apij".into()));
        assert_eq!(id_from_dir("6170696A"), None, "uppercase hex");
        assert_eq!(id_from_dir("616"), None, "odd length");
        // Decoded path syntax and control characters are not plugin ids.
        for bad in ["2f", "5c", "2e", "2e2e", "00"] {
            assert_eq!(id_from_dir(bad), None, "{bad}");
        }
        // 64 bytes is the limit; 65 is rejected.
        assert_eq!(id_from_dir(&"61".repeat(64)), Some("a".repeat(64)));
        assert_eq!(id_from_dir(&"61".repeat(65)), None);
    }

    #[test]
    fn request_id_edge_cases() {
        assert!(request_id_ok("A9"), "uppercase is fine in request ids");
        assert!(request_id_ok(&"a".repeat(64)));
        assert!(!request_id_ok(&"a".repeat(65)));
        for bad in ["a/b", "a\\b", "..", "a\0b"] {
            assert!(!request_id_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn only_json_files_named_by_a_valid_id_are_requests() {
        assert_eq!(
            request_file_id(Path::new("/d/host-requests/r1.json")),
            Some("r1".into())
        );
        // Client staging files, claimed files and bad names are never picked up.
        for bad in [
            "/d/r1.tmp",
            "/d/r1.claimed",
            "/d/r1",
            "/d/bad id.json",
            "/d/.json",
        ] {
            assert_eq!(request_file_id(Path::new(bad)), None, "{bad}");
        }
    }

    #[test]
    fn a_claimed_request_cannot_be_claimed_or_seen_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a1.json");
        std::fs::write(&path, b"{}").unwrap();
        let claimed = claim_request(&path).expect("first claim");
        assert!(!path.exists());
        assert_eq!(
            claimed.extension().and_then(|e| e.to_str()),
            Some("claimed")
        );
        assert!(claim_request(&path).is_none(), "second claim must fail");
    }

    #[test]
    fn read_request_rejects_oversized_files_and_accepts_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = br#"{"method":"m","params":{"p":""#;
        let suffix = br#""}}"#;
        let build = |total: usize| {
            let mut body = prefix.to_vec();
            body.resize(total - suffix.len(), b'a');
            body.extend_from_slice(suffix);
            body
        };
        let over = dir.path().join("over.json");
        std::fs::write(&over, build(MAX_REQUEST_BYTES as usize + 1)).unwrap();
        assert_eq!(read_request(&over).unwrap_err(), "Request exceeds 2 MiB");

        let at_limit = dir.path().join("limit.json");
        std::fs::write(&at_limit, build(MAX_REQUEST_BYTES as usize)).unwrap();
        let (method, params) = read_request(&at_limit).expect("exactly 2 MiB is allowed");
        assert_eq!(method, "m");
        assert_eq!(
            params["p"].as_str().unwrap().len(),
            MAX_REQUEST_BYTES as usize - prefix.len() - suffix.len()
        );
    }

    #[test]
    fn read_request_rejects_non_object_params() {
        let dir = tempfile::tempdir().unwrap();
        // An explicit null is present (not absent), so it is rejected like any other non-object.
        for params in ["[1]", "\"x\"", "7", "null", "true"] {
            let path = dir.path().join("p.json");
            std::fs::write(&path, format!(r#"{{"method":"m","params":{params}}}"#)).unwrap();
            assert_eq!(
                read_request(&path).unwrap_err(),
                "params must be an object",
                "{params}"
            );
        }
    }

    #[test]
    fn read_request_requires_a_string_method() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.json");
        for body in [r#"{"params":{}}"#, r#"{"method":5,"params":{}}"#, "[]"] {
            std::fs::write(&path, body).unwrap();
            assert_eq!(read_request(&path).unwrap_err(), "Missing method", "{body}");
        }
    }

    #[test]
    fn read_request_defaults_missing_params_and_rejects_invalid_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q.json");
        std::fs::write(&path, r#"{"method":"m"}"#).unwrap();
        assert_eq!(read_request(&path).unwrap(), ("m".to_owned(), json!({})));

        std::fs::write(&path, r#"{"method":"#).unwrap();
        assert!(read_request(&path).is_err());
        assert!(read_request(&dir.path().join("missing.json")).is_err());
    }

    #[test]
    fn oversized_response_is_replaced_with_the_limit_error() {
        let dir = tempfile::tempdir().unwrap();
        let body = json!({"ok": true, "result": "x".repeat(MAX_RESPONSE_BYTES)});
        write_response(dir.path(), "r1", &body);
        let value: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("r1.json")).unwrap()).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "plugin.limit_exceeded");
        assert_eq!(value["error"]["retryable"], false);
    }

    #[test]
    fn response_write_creates_its_directory_and_leaves_no_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let responses = dir.path().join("host-responses");
        write_response(&responses, "r2", &json!({"ok": true, "result": 1}));
        let names: Vec<_> = std::fs::read_dir(&responses)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("r2.json")]);
        let value: Value =
            serde_json::from_slice(&std::fs::read(responses.join("r2.json")).unwrap()).unwrap();
        assert_eq!(value, json!({"ok": true, "result": 1}));
    }
}
