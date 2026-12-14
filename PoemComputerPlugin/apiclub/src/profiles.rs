//! Writes imported profiles into Poem's `api-profiles.json` (same file and shape the model
//! settings page uses). Existing profiles are never removed: an imported profile replaces an
//! earlier import of the same API key, everything else is left untouched.

use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub struct NewProfile {
    pub name: String,
    pub api_key: String,
    pub models: Vec<String>,
    pub model_settings: Map<String, Value>,
}

/// `%APPDATA%\poemai\api-profiles.json`, overridable with `POEM_API_PROFILES_FILE`.
pub fn profiles_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("POEM_API_PROFILES_FILE") {
        return Some(PathBuf::from(path));
    }
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME"))?;
    Some(Path::new(&base).join("poemai").join("api-profiles.json"))
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn new_id(seed: usize) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mixed = nanos ^ ((std::process::id() as u128) << 64) ^ ((seed as u128) << 96);
    let hex = format!("{mixed:032x}");
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// Result of [`merge`]: `(added, updated)`.
pub fn merge(existing: &mut Vec<Value>, incoming: &[NewProfile]) -> (usize, usize) {
    let (mut added, mut updated) = (0, 0);
    let now = now_secs();
    for (index, profile) in incoming.iter().enumerate() {
        let first = profile.models.first().cloned().unwrap_or_default();
        let max_tokens = profile
            .model_settings
            .get(&first)
            .and_then(|s| s.get("max_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(8192);
        let slot = existing.iter_mut().find(|item| {
            item.get("api_key").and_then(Value::as_str) == Some(profile.api_key.as_str())
                && item.get("base_url").and_then(Value::as_str).is_some_and(|u| u.trim_end_matches('/') == crate::API_BASE_URL)
        });
        let mut value = json!({
            "name": profile.name,
            "api_key": profile.api_key,
            "base_url": crate::API_BASE_URL,
            "provider": "openai",
            "model": first,
            "models": profile.models,
            "kind": "text",
            "max_tokens": max_tokens,
            "model_settings": Value::Object(profile.model_settings.clone()),
            "updated_at": now,
        });
        match slot {
            Some(existing_item) => {
                // Keep the id, creation time and any user-added fields.
                if let (Some(old), Some(new)) = (existing_item.as_object().cloned(), value.as_object_mut()) {
                    for (k, v) in old {
                        new.entry(k).or_insert(v);
                    }
                }
                *existing_item = value;
                updated += 1;
            }
            None => {
                value["id"] = json!(new_id(index));
                value["created_at"] = json!(now);
                existing.push(value);
                added += 1;
            }
        }
    }
    (added, updated)
}

/// Reads, merges and atomically rewrites the profiles file, keeping a `.bak` of the old file.
pub fn save(path: &Path, incoming: &[NewProfile]) -> Result<(usize, usize), String> {
    let mut existing: Vec<Value> = match std::fs::read(path) {
        Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Vec::new(),
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes).map_err(|e| format!("现有 API 配置无法解析，已停止以免覆盖：{e}"))? {
            Value::Array(items) => items,
            object @ Value::Object(_) => vec![object],
            _ => return Err("现有 API 配置格式不正确，已停止以免覆盖".into()),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(format!("读取 API 配置失败：{error}")),
    };
    let counts = merge(&mut existing, incoming);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if path.exists() {
        let _ = std::fs::copy(path, path.with_extension("json.bak"));
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&existing).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(key: &str, name: &str) -> NewProfile {
        NewProfile { name: name.into(), api_key: key.into(), models: vec!["m".into()], model_settings: Map::new() }
    }

    #[test]
    fn reimport_updates_in_place_and_keeps_other_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api-profiles.json");
        std::fs::write(&path, r#"[{"id":"keep","name":"mine","api_key":"x","base_url":"https://o"}]"#).unwrap();
        assert_eq!(save(&path, &[profile("sk-1", "one")]).unwrap(), (1, 0));
        assert_eq!(save(&path, &[profile("sk-1", "renamed")]).unwrap(), (0, 1));
        let items: Vec<Value> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "keep");
        assert_eq!(items[1]["name"], "renamed");
        assert!(path.with_extension("json.bak").exists());
    }

    #[test]
    fn corrupt_file_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api-profiles.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(save(&path, &[profile("sk-1", "one")]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }
}
