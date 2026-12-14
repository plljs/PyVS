//! Versioned, checksummed Agent sidecars embedded in portable session metadata.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Component, Path},
};
const LIMIT: usize = 64 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    path: String,
    data: String,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Child {
    session_id: String,
    files: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Archive {
    version: u32,
    parent_files: Vec<Entry>,
    children: Vec<Child>,
}
fn canonical_file(path: &str, parent: bool) -> bool {
    let tasks = path.starts_with("tasks/")
        || path.starts_with("tool-results/tasks/")
        || matches!(path, "todos.json" | "tool-results/todos.json");
    if parent {
        tasks
    } else {
        tasks
            || matches!(
                path,
                "transcript.poemai.txt"
                    | "events.v1.jsonl"
                    | "metadata.json"
                    | "agent-owner.json"
                    | "agent-events.jsonl"
                    | "todos.json"
            )
    }
}
fn safe_path(path: &str, parent: bool) -> Result<(), String> {
    if path
        .split('/')
        .any(|part| crate::root_registry::validate_storage_session_id(part).is_err())
        || path.is_empty()
        || path.len() > 2048
        || path.contains(['\\', ':'])
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        || !canonical_file(path, parent)
        || path.ends_with(".lock")
        || path.ends_with(".tmp")
    {
        return Err(format!("invalid agent archive path: {path}"));
    }
    Ok(())
}
fn collect(root: &Path, parent: bool, total: &mut usize) -> Result<Vec<Entry>, String> {
    fn walk(
        root: &Path,
        dir: &Path,
        parent: bool,
        total: &mut usize,
        out: &mut Vec<Entry>,
    ) -> Result<(), String> {
        if !dir.exists() {
            return Ok(());
        }
        for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() {
                return Err("agent archive refuses symbolic links".into());
            }
            let relative = entry
                .path()
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if kind.is_dir() {
                if relative == "tasks"
                    || relative == "tool-results"
                    || relative == "tool-results/tasks"
                    || relative.starts_with("tasks/")
                    || relative.starts_with("tool-results/tasks/")
                {
                    walk(root, &entry.path(), parent, total, out)?;
                }
                continue;
            }
            if !kind.is_file() || safe_path(&relative, parent).is_err() {
                continue;
            }
            let size = entry.metadata().map_err(|e| e.to_string())?.len();
            if size > LIMIT as u64 || out.len() >= 4096 || *total + size as usize > LIMIT {
                return Err("agent archive exceeds 64 MiB or file count limit".into());
            }
            let path = entry.path();
            let bytes = if path.file_name().is_some_and(|n| n == "events.v1.jsonl") {
                crate::SessionEventLog::new(&path)
                    .export_plaintext()
                    .map_err(|e| e.to_string())?
            } else if crate::private_storage::protected(&path) {
                crate::private_storage::read_to_string(&path)
                    .map_err(|e| e.to_string())?
                    .into_bytes()
            } else {
                std::fs::read(&path).map_err(|e| e.to_string())?
            };
            *total += bytes.len();
            if *total > LIMIT {
                return Err("agent archive exceeds 64 MiB".into());
            }
            out.push(Entry {
                path: relative,
                data: STANDARD.encode(&bytes),
                sha256: format!("{:x}", Sha256::digest(&bytes)),
            });
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, root, parent, total, &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}
fn owner(root: &Path) -> Result<Option<String>, String> {
    let bytes = match std::fs::read(root.join("agent-owner.json")) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("invalid child owner: {e}"))?;
    value["parentSessionId"]
        .as_str()
        .map(|s| Some(s.to_string()))
        .ok_or_else(|| "invalid child owner".into())
}
pub fn collect_agent_archive(sessions: &Path, parent: &str) -> Result<serde_json::Value, String> {
    crate::root_registry::validate_storage_session_id(parent)?;
    let mut total = 0;
    let parent_files = collect(&sessions.join(parent), true, &mut total)?;
    let mut children = Vec::new();
    if sessions.exists() {
        for entry in std::fs::read_dir(sessions).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("subagent-") {
                continue;
            }
            if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                continue;
            }
            if owner(&entry.path())?.as_deref() != Some(parent) {
                continue;
            }
            let lease_path = entry.path().join("agent-events.writer.lock");
            let _lease = if lease_path.exists() {
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(lease_path)
                    .map_err(|e| e.to_string())?;
                file.try_lock()
                    .map_err(|_| "pause the active child Agent before exporting its history")?;
                Some(file)
            } else {
                None
            };
            children.push(Child {
                session_id: name,
                files: collect(&entry.path(), false, &mut total)?,
            });
        }
    }
    if children.len() > 1024
        || parent_files.len()
            + children
                .iter()
                .map(|child| child.files.len())
                .sum::<usize>()
            > 4096
    {
        return Err("agent archive exceeds child or file count limit".into());
    }
    let mut identities = BTreeSet::new();
    for child in &children {
        crate::root_registry::validate_storage_session_id(&child.session_id)?;
        if !identities.insert(child.session_id.to_lowercase()) {
            return Err("case-ambiguous child session identities".into());
        }
    }
    children.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    serde_json::to_value(Archive {
        version: 1,
        parent_files,
        children,
    })
    .map_err(|e| e.to_string())
}
pub fn stage_agent_archive(
    staging: &Path,
    parent: &str,
    value: &serde_json::Value,
) -> Result<Vec<String>, String> {
    crate::root_registry::validate_storage_session_id(parent)?;
    let archive: Archive =
        serde_json::from_value(value.clone()).map_err(|e| format!("invalid agent archive: {e}"))?;
    if archive.version != 1 || archive.children.len() > 1024 {
        return Err("unsupported agent archive version or child count".into());
    }
    let mut total = 0;
    let mut count = 0;
    let mut ids = BTreeSet::new();
    let mut identities = BTreeSet::new();
    fn stage(
        root: &Path,
        parent: bool,
        files: Vec<Entry>,
        total: &mut usize,
        count: &mut usize,
    ) -> Result<(), String> {
        let mut paths = BTreeSet::new();
        for entry in files {
            safe_path(&entry.path, parent)?;
            if !paths.insert(entry.path.to_lowercase()) {
                return Err("duplicate agent archive file".into());
            }
            if entry.data.len() > LIMIT * 2 {
                return Err("oversized agent archive file".into());
            }
            let bytes = STANDARD.decode(&entry.data).map_err(|e| e.to_string())?;
            *total += bytes.len();
            *count += 1;
            if *total > LIMIT || *count > 4096 {
                return Err("agent archive exceeds limits".into());
            }
            if format!("{:x}", Sha256::digest(&bytes)) != entry.sha256 {
                return Err("agent archive checksum mismatch".into());
            }
            let path = root.join(&entry.path);
            std::fs::create_dir_all(path.parent().ok_or("missing archive parent")?)
                .map_err(|e| e.to_string())?;
            if path.file_name().is_some_and(|n| n == "events.v1.jsonl") {
                crate::SessionEventLog::import_plaintext(&path, &bytes)
                    .map_err(|e| e.to_string())?;
            } else if crate::private_storage::protected(&path) {
                let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
                crate::private_storage::write_text(&path, text).map_err(|e| e.to_string())?;
            } else {
                std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    stage(
        &staging.join(parent),
        true,
        archive.parent_files,
        &mut total,
        &mut count,
    )?;
    for child in archive.children {
        crate::root_registry::validate_storage_session_id(&child.session_id)?;
        if child.session_id.to_lowercase() == parent.to_lowercase()
            || !child.session_id.starts_with("subagent-")
            || !identities.insert(child.session_id.to_lowercase())
            || !ids.insert(child.session_id.clone())
        {
            return Err("invalid or duplicate child session ID".into());
        }
        stage(
            &staging.join(&child.session_id),
            false,
            child.files,
            &mut total,
            &mut count,
        )?;
        if owner(&staging.join(&child.session_id))?.as_deref() != Some(parent) {
            return Err("child owner does not match imported parent".into());
        }
    }
    Ok(ids.into_iter().collect())
}
pub fn verify_child_import_target(path: &Path, parent: &str) -> Result<(), String> {
    if path.exists()
        && (std::fs::symlink_metadata(path)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
            || owner(path)?.as_deref() != Some(parent))
    {
        return Err("import would overwrite an unrelated child session".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_archive_preserves_children_tasks_and_rejects_traversal() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        for (path, text) in [
            ("parent/tasks/reader.output", "result"),
            ("parent/tasks/agent-supervisor.jsonl", "supervisor"),
            (
                "subagent-reader/agent-owner.json",
                r#"{"parentSessionId":"parent"}"#,
            ),
            ("subagent-reader/transcript.poemai.txt", "saved history"),
            ("subagent-reader/agent-events.jsonl", "events"),
        ] {
            let path = source.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let archive = collect_agent_archive(source.path(), "parent").unwrap();
        assert_eq!(
            stage_agent_archive(target.path(), "parent", &archive).unwrap(),
            vec!["subagent-reader"]
        );
        assert_eq!(
            std::fs::read_to_string(target.path().join("subagent-reader/transcript.poemai.txt"))
                .unwrap(),
            "saved history"
        );
        assert_eq!(
            std::fs::read_to_string(target.path().join("parent/tasks/reader.output")).unwrap(),
            "result"
        );
        for bad in ["../escape", "subagent-../../escape", "subagent-CON."] {
            let mut invalid = archive.clone();
            invalid["children"][0]["sessionId"] = bad.into();
            assert!(
                stage_agent_archive(tempfile::tempdir().unwrap().path(), "parent", &invalid)
                    .is_err()
            );
        }
        for bad in [
            "tasks/../escape",
            "tasks//file",
            "tasks/CON",
            "tasks/evil.",
            "tasks/evil:stream",
        ] {
            assert!(safe_path(bad, true).is_err());
        }
        let mut tampered = archive.clone();
        tampered["children"][0]["files"][0]["sha256"] = "bad".into();
        assert!(
            stage_agent_archive(tempfile::tempdir().unwrap().path(), "parent", &tampered).is_err()
        );
        assert!(
            verify_child_import_target(&target.path().join("subagent-reader"), "unrelated")
                .is_err()
        );
    }
}

/// Discover only this parent's children; used to quarantine obsolete records on replacement.
pub fn owned_child_names(sessions: &Path, parent: &str) -> Result<Vec<String>, String> {
    if !sessions.exists() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(sessions).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("subagent-") || !entry.file_type().map_err(|e| e.to_string())?.is_dir()
        {
            continue;
        }
        if owner(&entry.path())?.as_deref() == Some(parent) {
            crate::root_registry::validate_storage_session_id(&name)?;
            names.push(name);
        }
    }
    Ok(names)
}
