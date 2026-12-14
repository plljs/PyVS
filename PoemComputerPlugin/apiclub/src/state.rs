//! Shared `settings.json` protocol with the host. The host writes `slotRequest` (or the legacy
//! `importRequest` number); this process publishes a read-only `status` object and keeps its own
//! `handledRequest` key.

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
pub fn publish(path: &Path, state: &str, message: &str, imported: Option<usize>) {
    let mut map = read(path);
    map.insert(
        "status".into(),
        json!({ "state": state, "message": message, "imported": imported, "updatedAt": now_ms() }),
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
    fn publish_and_set_keep_each_others_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        set(&path, "handledRequest", json!(42)).unwrap();
        publish(&path, "done", "ok", Some(3));
        let map = read(&path);
        assert_eq!(map["handledRequest"], 42);
        assert_eq!(map["status"]["state"], "done");
        assert_eq!(map["status"]["imported"], 3);
    }

}
