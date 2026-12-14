//! `settings.json` protocol with the host. The host writes `slotRequest`; this process publishes a
//! read-only `status` object (echoing the request `token` when it answers a specific request) and
//! keeps a few counters of its own (`handledRequest`, `repliesSeen`).

use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub fn settings_path() -> Option<PathBuf> {
    std::env::var_os("PLUGIN_DATA").map(|dir| Path::new(&dir).join("settings.json"))
}

pub fn read(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// Replaces only the `status` key; every other key is kept.
pub fn publish(path: &Path, state: &str, message: &str) {
    let mut map = read(path);
    map.insert("status".into(), json!({ "state": state, "message": message, "updatedAt": now_ms() }));
    let _ = write_atomic(path, &Value::Object(map));
}

/// Like [`publish`], and echoes the request `token` so the host can tell which request this answers.
pub fn publish_for(path: &Path, token: u64, state: &str, message: &str) {
    let mut map = read(path);
    map.insert(
        "status".into(),
        json!({ "state": state, "message": message, "token": token, "updatedAt": now_ms() }),
    );
    let _ = write_atomic(path, &Value::Object(map));
}

/// Sets one top-level key, keeping the rest. Errors are returned so a caller that must not
/// proceed without the write (see `handledRequest` in server.rs) can stop.
pub fn set(path: &Path, key: &str, value: Value) -> std::io::Result<()> {
    let mut map = read(path);
    map.insert(key.into(), value);
    write_atomic(path, &Value::Object(map))
}

/// Adds one to a numeric top-level key (a missing key counts as 0) and returns the new value.
pub fn bump(path: &Path, key: &str) -> std::io::Result<u64> {
    let mut map = read(path);
    let next = map.get(key).and_then(Value::as_u64).unwrap_or(0) + 1;
    map.insert(key.into(), json!(next));
    write_atomic(path, &Value::Object(map))?;
    Ok(next)
}

pub fn write_atomic(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(value).unwrap_or_default())?;
    std::fs::rename(&tmp, path)
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_for_echoes_the_request_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        publish_for(&path, 77, "claimed", "ok");
        let status = read(&path)["status"].clone();
        assert_eq!(status["token"], 77);
        assert_eq!(status["state"], "claimed");
    }

    #[test]
    fn publish_and_set_keep_each_others_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        set(&path, "handledRequest", json!(42)).unwrap();
        publish(&path, "done", "ok");
        let map = read(&path);
        assert_eq!(map["handledRequest"], 42);
        assert_eq!(map["status"]["state"], "done");
    }

    #[test]
    fn bump_counts_from_zero_and_keeps_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        set(&path, "other", json!("x")).unwrap();
        assert_eq!(bump(&path, "repliesSeen").unwrap(), 1);
        assert_eq!(bump(&path, "repliesSeen").unwrap(), 2);
        let map = read(&path);
        assert_eq!(map["repliesSeen"], 2);
        assert_eq!(map["other"], "x");
    }
}
