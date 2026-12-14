//! Bounded host execution history. Never accepts request/result/error payloads.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 2048;
pub const RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Succeeded,
    Failed,
    OutcomeUnknown,
    Cancelled,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub principal: String,
    pub request: String,
    pub method: String,
    pub started_ms: u64,
    pub duration_ms: u64,
    pub outcome: Outcome,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    entries: Vec<Entry>,
}
fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn load(root: &Path) -> Result<History, String> {
    if std::fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Unsafe diagnostics directory".into());
    }
    let path = root.join("history.json");
    match std::fs::symlink_metadata(&path) {
        Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
            return Err("Unsafe diagnostics file".into());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(History::default()),
        Err(e) => return Err(e.to_string()),
        _ => {}
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Diagnostics history exceeds budget".into());
    }
    let history: History =
        serde_json::from_slice(&bytes).map_err(|_| "Diagnostics history is damaged")?;
    if history.entries.len() > MAX_ENTRIES
        || history.entries.iter().any(|e| {
            uuid::Uuid::parse_str(&e.id).is_err()
                || [&e.principal, &e.request]
                    .iter()
                    .any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                || !valid_method(&e.method)
        })
    {
        return Err("Invalid diagnostics history".into());
    }
    Ok(history)
}
fn valid_method(method: &str) -> bool {
    method == "unknown"
        || crate::host_contract::required_scope(method).is_some()
        || matches!(method, "tasks.status" | "tasks.cancel")
}
fn retain(history: &mut History, now: u64) {
    history.entries.retain(|e| {
        e.started_ms <= now.saturating_add(60_000)
            && now.saturating_sub(e.started_ms) <= RETENTION_MS
    });
}
fn save(root: &Path, history: &History) -> Result<(), String> {
    let bytes = serde_json::to_vec(history).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Diagnostics history exceeds budget".into());
    }
    poem_config::private_file::write_atomic(&root.join("history.json"), &bytes)
        .map_err(|e| e.to_string())
}
/// Best-effort caller policy: a logging failure must not turn a committed mutation
/// into an apparent failed mutation that a client might repeat.
pub fn record(
    root: &Path,
    principal: &str,
    request_id: &str,
    method: &str,
    started_ms: u64,
    duration_ms: u64,
    outcome: Outcome,
) -> Result<(), String> {
    let _lock = crate::persistence::exclusive_lock(&root.join("history.lock"))?;
    let mut history = load(root)?;
    retain(&mut history, crate::task_ledger::now_ms()?);
    if history.entries.len() >= MAX_ENTRIES {
        history
            .entries
            .drain(..history.entries.len() + 1 - MAX_ENTRIES);
    }
    history.entries.push(Entry {
        id: uuid::Uuid::new_v4().to_string(),
        principal: digest(principal),
        request: digest(request_id),
        method: if valid_method(method) {
            method.into()
        } else {
            "unknown".into()
        },
        started_ms,
        duration_ms,
        outcome,
    });
    save(root, &history)
}
/// Missing read/clear never creates a history file or lock directory.
pub fn list(root: &Path, principal: &str) -> Result<Vec<Entry>, String> {
    if !root.exists() {
        return Ok(vec![]);
    }
    let _lock = crate::persistence::exclusive_lock(&root.join("history.lock"))?;
    let mut history = load(root)?;
    let before = history.entries.len();
    retain(&mut history, crate::task_ledger::now_ms()?);
    if before != history.entries.len() {
        save(root, &history)?;
    }
    let owner = digest(principal);
    Ok(history
        .entries
        .into_iter()
        .rev()
        .filter(|e| e.principal == owner)
        .collect())
}
pub fn clear(root: &Path, principal: &str) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }
    let _lock = crate::persistence::exclusive_lock(&root.join("history.lock"))?;
    let mut history = load(root)?;
    retain(&mut history, crate::task_ledger::now_ms()?);
    let owner = digest(principal);
    history.entries.retain(|e| e.principal != owner);
    save(root, &history)
}
/// Explicit user recovery. Corrupt history cannot be safely attributed to one
/// principal, so reset requires a separate global user action.
pub fn reset_all(root: &Path) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }
    let _lock = crate::persistence::exclusive_lock(&root.join("history.lock"))?;
    if std::fs::symlink_metadata(root.join("history.json"))
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err("Unsafe diagnostics file".into());
    }
    save(root, &History::default())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_filters_principals_and_never_retains_untrusted_identifiers() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("history");
        assert!(list(&root, "owner").unwrap().is_empty());
        assert!(!root.exists());
        let now = crate::task_ledger::now_ms().unwrap();
        record(
            &root,
            "owner",
            "secret request",
            "secret.method",
            now,
            9,
            Outcome::Failed,
        )
        .unwrap();
        record(
            &root,
            "other",
            "other request",
            "storage.get",
            now,
            1,
            Outcome::Succeeded,
        )
        .unwrap();
        let entries = list(&root, "owner").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].method, "unknown");
        let raw = std::fs::read_to_string(root.join("history.json")).unwrap();
        assert!(!raw.contains("secret"));
        clear(&root, "owner").unwrap();
        assert!(list(&root, "owner").unwrap().is_empty());
        assert_eq!(list(&root, "other").unwrap().len(), 1);
    }
    #[test]
    fn reading_expires_disk_records_and_explicit_reset_recovers_corruption() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let now = crate::task_ledger::now_ms().unwrap();
        record(
            root,
            "owner",
            "request",
            "storage.get",
            now - RETENTION_MS - 1,
            1,
            Outcome::Succeeded,
        )
        .unwrap();
        assert!(list(root, "owner").unwrap().is_empty());
        assert!(load(root).unwrap().entries.is_empty());
        record(
            root,
            "owner",
            "request",
            "storage.get",
            now + 120_000,
            1,
            Outcome::Succeeded,
        )
        .unwrap();
        assert!(list(root, "owner").unwrap().is_empty());
        std::fs::write(root.join("history.json"), b"damaged").unwrap();
        assert!(list(root, "owner").is_err());
        reset_all(root).unwrap();
        assert!(list(root, "owner").unwrap().is_empty());
    }
}
