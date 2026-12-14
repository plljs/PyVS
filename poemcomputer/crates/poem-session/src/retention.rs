//! 会话保留期清理（`cleanupPeriodDays`）。
//!
//! 设置项 `cleanupPeriodDays` 此前只被用来判断「是否禁用持久化」（值为 0），声明的
//! 「transcript 保留天数」语义没有任何代码执行，会话目录会无限增长。这里补上清理：
//!
//! - 只清理**已经闲置超过保留期**的会话：以 `metadata.json` 的 `updatedAt` 为准，
//!   缺失时退回会话目录内所有文件的最新修改时间；
//! - **永远不物理删除**：走和用户手动删除一致的路径——整个目录移入 `.deleted/` 隔离区，
//!   并写入共享的逻辑删除标记，所以误清理总是可以恢复；
//! - 子智能体的会话目录（`subagent-*`）跟随其所属父会话：父会话被清理时一并隔离，
//!   父会话仍然保留时不单独清理它们；没有所属父会话的孤儿目录按自己的闲置时间处理；
//! - 保护当前正在使用的会话（调用方传入 `protected`），以及最近仍有写入的目录。

use crate::{FileSessionStore, SessionError};
use poem_protocol::SessionId;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 一次清理的结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RetentionReport {
    /// 本次被隔离（可恢复地删除）的会话目录名。
    pub quarantined: Vec<String>,
    /// 检查过但仍在保留期内、或受保护而跳过的数量。
    pub kept: usize,
    /// 清理失败的会话及原因；单个失败不会中断整体清理。
    pub failures: Vec<(String, String)>,
}

/// 清理 `store` 所在根目录下超过 `retention_days` 天没有活动的会话。
///
/// `retention_days == 0` 表示「不持久化」而不是「立刻清理一切」，此时什么都不做。
/// `protected` 是不允许清理的会话 ID（例如正在运行的会话）。
pub fn sweep_expired_sessions(
    store: &FileSessionStore,
    retention_days: u64,
    protected: &HashSet<String>,
    now: SystemTime,
) -> Result<RetentionReport, SessionError> {
    let mut report = RetentionReport::default();
    if retention_days == 0 {
        return Ok(report);
    }
    let max_age = Duration::from_secs(retention_days.saturating_mul(24 * 3600));
    let root = store.effective_root();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Ok(report);
    };

    // 先收集所有会话目录及其最近活动时间。
    struct Candidate {
        name: String,
        path: PathBuf,
        last_active: SystemTime,
        owner: Option<String>,
    }
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        // 隔离区、注册表等点号目录不是会话。
        if name.starts_with('.') || SessionId::new(name.clone()).is_err() {
            continue;
        }
        // 只有真正存有会话数据的目录才算会话。`gui-runtime-projection` 这类运行时辅助目录
        // （只含 tasks/）和任何用户自己放进来的目录都不能被当作「过期会话」隔离掉。
        if !is_session_dir(&path) {
            continue;
        }
        let owner = read_owner(&path);
        candidates.push(Candidate {
            last_active: last_activity(&path),
            owner,
            name,
            path,
        });
    }

    let expired = |c: &Candidate| {
        now.duration_since(c.last_active)
            .is_ok_and(|age| age > max_age)
    };
    let mut doomed: HashSet<String> = candidates
        .iter()
        .filter(|c| c.owner.is_none() && !protected.contains(&c.name) && expired(c))
        .map(|c| c.name.clone())
        .collect();
    let all_names: HashSet<&str> = candidates.iter().map(|c| c.name.as_str()).collect();
    for c in &candidates {
        let Some(owner) = &c.owner else { continue };
        if doomed.contains(owner) {
            // 跟随父会话。
            doomed.insert(c.name.clone());
        } else if !all_names.contains(owner.as_str()) && !protected.contains(owner) && expired(c) {
            // 父会话已不在本根目录下：按自己的闲置时间处理，避免成为永远不清理的孤儿。
            doomed.insert(c.name.clone());
        }
    }

    for c in candidates {
        if !doomed.contains(&c.name) {
            report.kept += 1;
            continue;
        }
        match quarantine(&root, &c.name, &c.path) {
            Ok(()) => report.quarantined.push(c.name),
            Err(reason) => report.failures.push((c.name, reason)),
        }
    }
    report.quarantined.sort();
    Ok(report)
}

/// 在后台线程里对一个会话根目录做一次保留期清理，永远不阻塞、不 panic、不向调用方报错。
///
/// 启动路径（GUI 启动、CLI 进入查询）不能因为清理变慢或失败。清理本身是尽力而为：
/// 结果只写日志。`retention_days` 为 `None` 或 `0` 时什么都不做。
pub fn spawn_retention_sweep(
    sessions_root: PathBuf,
    retention_days: Option<u64>,
    protected: HashSet<String>,
) {
    let Some(days) = retention_days.filter(|days| *days > 0) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("session-retention".to_string())
        .spawn(move || {
            let store = FileSessionStore::new(sessions_root.clone());
            match sweep_expired_sessions(&store, days, &protected, SystemTime::now()) {
                Ok(report) => {
                    if !report.quarantined.is_empty() || !report.failures.is_empty() {
                        tracing::info!(
                            root = %sessions_root.display(),
                            retention_days = days,
                            quarantined = report.quarantined.len(),
                            failures = report.failures.len(),
                            "expired sessions moved to recoverable quarantine"
                        );
                    }
                    for (session, reason) in &report.failures {
                        tracing::warn!(%session, %reason, "failed to quarantine expired session");
                    }
                }
                Err(error) => tracing::warn!(%error, "session retention sweep failed"),
            }
        });
}

/// 与手动删除一致：整个目录移入 `.deleted/` 并写逻辑删除标记，失败时还原。
fn quarantine(root: &Path, name: &str, path: &Path) -> Result<(), String> {
    let backup = root
        .join(".deleted")
        .join(format!("{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(backup.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::rename(path, &backup).map_err(|e| e.to_string())?;
    if let Err(reason) = crate::root_registry::mark_deleted(name) {
        // 标记失败就还原目录：不能留下「目录没了但没有删除标记」的半删除状态。
        let _ = std::fs::rename(&backup, path);
        return Err(reason);
    }
    Ok(())
}

/// 隔离区里的一个会话备份。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantinedSession {
    /// 原会话 ID。
    pub session_id: String,
    /// `.deleted/` 下的实际目录名（`{会话ID}-{uuid}`）。
    pub backup_name: String,
}

/// 备份目录名为 `{会话ID}-{uuid}`，uuid 固定 36 字符。
fn split_backup_name(name: &str) -> Option<&str> {
    let id = name.get(..name.len().checked_sub(37)?)?;
    let suffix = name.get(id.len()..)?;
    (suffix.starts_with('-') && uuid::Uuid::parse_str(&suffix[1..]).is_ok() && !id.is_empty())
        .then_some(id)
}

/// 列出 `root/.deleted/` 下可恢复的会话备份。
pub fn list_quarantined(root: &Path) -> Vec<QuarantinedSession> {
    let Ok(entries) = std::fs::read_dir(root.join(".deleted")) else {
        return Vec::new();
    };
    let mut found: Vec<QuarantinedSession> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let backup_name = entry.file_name().to_string_lossy().into_owned();
            let session_id = split_backup_name(&backup_name)?.to_string();
            Some(QuarantinedSession {
                session_id,
                backup_name,
            })
        })
        .collect();
    found.sort_by(|a, b| a.backup_name.cmp(&b.backup_name));
    found
}

/// 把隔离区里的备份移回原位并清除逻辑删除标记。
///
/// 原位置已存在同名目录时拒绝，绝不覆盖现有会话；标记清除失败则把目录移回隔离区。
pub fn restore_quarantined(root: &Path, backup_name: &str) -> Result<String, String> {
    let session_id = split_backup_name(backup_name)
        .ok_or_else(|| format!("not a quarantined session backup: {backup_name}"))?
        .to_string();
    let backup = root.join(".deleted").join(backup_name);
    let target = root.join(&session_id);
    if !backup.is_dir() {
        return Err(format!("backup not found: {backup_name}"));
    }
    if target.exists() {
        return Err(format!(
            "session {session_id} already exists; refusing to overwrite"
        ));
    }
    std::fs::rename(&backup, &target).map_err(|e| e.to_string())?;
    if let Err(reason) = crate::root_registry::restore_deleted(&session_id) {
        let _ = std::fs::rename(&target, &backup);
        return Err(reason);
    }
    Ok(session_id)
}

/// 会话目录必有会话数据文件之一；没有这些标记的目录一律不碰。
fn is_session_dir(dir: &Path) -> bool {
    [
        "metadata.json",
        "transcript.poemai.txt",
        "transcript.jsonl",
        "events.v1.jsonl",
        "agent-events.jsonl",
        "agent-owner.json",
    ]
    .iter()
    .any(|marker| dir.join(marker).is_file())
}

fn read_owner(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("agent-owner.json")).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value["parentSessionId"].as_str().map(str::to_string)
}

/// 会话最近一次活动：`metadata.json` 的 `updatedAt`，缺失或为 0 时取目录内文件的最新 mtime。
fn last_activity(dir: &Path) -> SystemTime {
    let from_metadata = std::fs::read(dir.join("metadata.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value["updatedAt"].as_u64())
        .filter(|secs| *secs > 0)
        .map(|secs| UNIX_EPOCH + Duration::from_secs(secs));
    // 即使有 updatedAt，目录里更新的文件也说明会话仍在被写入（例如事件日志在追加）。
    let newest_file = newest_mtime(dir, 3);
    match (from_metadata, newest_file) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => UNIX_EPOCH,
    }
}

fn newest_mtime(dir: &Path, depth: usize) -> Option<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let modified = meta.modified().ok();
        newest = newest.max(modified);
        if meta.is_dir() && depth > 0 {
            newest = newest.max(newest_mtime(&entry.path(), depth - 1));
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    const DAY: u64 = 24 * 3600;

    fn make_session(
        root: &Path,
        id: &str,
        updated_days_ago: u64,
        now: SystemTime,
        owner: Option<&str>,
    ) {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let updated = now.duration_since(UNIX_EPOCH).unwrap().as_secs() - updated_days_ago * DAY;
        std::fs::write(
            dir.join("metadata.json"),
            serde_json::json!({
                "sessionId": id, "createdAt": updated, "updatedAt": updated,
                "messageCount": 1, "toolCallCount": 0, "totalTokens": 0
            })
            .to_string(),
        )
        .unwrap();
        let transcript = dir.join("transcript.poemai.txt");
        std::fs::write(&transcript, "x").unwrap();
        // 让文件 mtime 与「updatedAt」一致，模拟这个会话确实这么久没碰过。
        let when = UNIX_EPOCH + Duration::from_secs(updated);
        for file in [dir.join("metadata.json"), transcript.clone()] {
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        File::options().write(true).open(&dir).ok();
        if let Some(owner) = owner {
            std::fs::write(
                dir.join("agent-owner.json"),
                serde_json::json!({"parentSessionId": owner}).to_string(),
            )
            .unwrap();
            let f = dir.join("agent-owner.json");
            File::options()
                .write(true)
                .open(f)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
    }

    fn setup() -> (tempfile::TempDir, FileSessionStore, SystemTime) {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSessionStore::new(dir.path().to_path_buf());
        (dir, store, SystemTime::now())
    }

    #[test]
    fn expired_sessions_are_quarantined_and_recent_ones_kept() {
        let (dir, store, now) = setup();
        make_session(dir.path(), "old-session", 40, now, None);
        make_session(dir.path(), "recent-session", 3, now, None);
        let report = sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        assert_eq!(report.quarantined, vec!["old-session".to_string()]);
        assert_eq!(report.kept, 1);
        assert!(!dir.path().join("old-session").exists());
        assert!(dir.path().join("recent-session").exists());
        // 可恢复：目录在 .deleted 下，且被标记为逻辑删除。
        let quarantined: Vec<_> = std::fs::read_dir(dir.path().join(".deleted"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(quarantined.len(), 1);
        assert!(crate::root_registry::is_deleted("old-session"));
    }

    #[test]
    fn quarantined_session_can_be_listed_and_restored() {
        let (dir, store, now) = setup();
        make_session(dir.path(), "restore-me-session", 40, now, None);
        sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        let listed = list_quarantined(dir.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, "restore-me-session");
        let id = restore_quarantined(dir.path(), &listed[0].backup_name).unwrap();
        assert_eq!(id, "restore-me-session");
        assert!(
            dir.path()
                .join("restore-me-session")
                .join("metadata.json")
                .is_file()
        );
        assert!(!crate::root_registry::is_deleted("restore-me-session"));
        assert!(list_quarantined(dir.path()).is_empty());
    }

    #[test]
    fn restore_refuses_to_overwrite_and_rejects_bad_names() {
        let (dir, store, now) = setup();
        make_session(dir.path(), "dup-session", 40, now, None);
        sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        let backup = list_quarantined(dir.path())[0].backup_name.clone();
        make_session(dir.path(), "dup-session", 1, now, None);
        assert!(restore_quarantined(dir.path(), &backup).is_err());
        assert!(dir.path().join(".deleted").join(&backup).is_dir());
        assert!(restore_quarantined(dir.path(), "../escape").is_err());
    }

    #[test]
    fn zero_means_persistence_disabled_not_delete_everything() {
        let (dir, store, now) = setup();
        make_session(dir.path(), "ancient", 900, now, None);
        let report = sweep_expired_sessions(&store, 0, &HashSet::new(), now).unwrap();
        assert!(report.quarantined.is_empty());
        assert!(dir.path().join("ancient").exists());
    }

    #[test]
    fn protected_sessions_are_never_swept() {
        let (dir, store, now) = setup();
        make_session(dir.path(), "active-but-idle", 90, now, None);
        let protected: HashSet<String> = ["active-but-idle".to_string()].into();
        let report = sweep_expired_sessions(&store, 30, &protected, now).unwrap();
        assert!(report.quarantined.is_empty());
        assert!(dir.path().join("active-but-idle").exists());
    }

    #[test]
    fn a_session_still_being_written_is_not_swept_even_if_metadata_is_stale() {
        let (dir, store, now) = setup();
        make_session(dir.path(), "busy", 90, now, None);
        // 事件日志刚被追加：mtime 是现在。
        std::fs::write(dir.path().join("busy").join("events.v1.jsonl"), "{}").unwrap();
        let report = sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        assert!(report.quarantined.is_empty());
        assert!(dir.path().join("busy").exists());
    }

    #[test]
    fn subagent_directories_follow_their_parent() {
        let (dir, store, now) = setup();
        make_session(dir.path(), "parent-old", 60, now, None);
        make_session(dir.path(), "subagent-aaa", 60, now, Some("parent-old"));
        // 子目录即使自己很新，也跟随被清理的父会话（不能留下没有父会话的孤儿数据）。
        make_session(dir.path(), "subagent-bbb", 1, now, Some("parent-old"));
        make_session(dir.path(), "parent-new", 2, now, None);
        make_session(dir.path(), "subagent-ccc", 60, now, Some("parent-new"));
        let report = sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        assert_eq!(
            report.quarantined,
            vec![
                "parent-old".to_string(),
                "subagent-aaa".to_string(),
                "subagent-bbb".to_string()
            ]
        );
        // 父会话仍在保留期内：它的子目录不会被单独清理，哪怕自己看起来很旧。
        assert!(dir.path().join("subagent-ccc").exists());
        assert!(dir.path().join("parent-new").exists());
    }

    #[test]
    fn orphaned_subagent_directories_are_swept_by_their_own_age() {
        let (dir, store, now) = setup();
        make_session(
            dir.path(),
            "subagent-orphan-old",
            90,
            now,
            Some("parent-elsewhere"),
        );
        make_session(
            dir.path(),
            "subagent-orphan-new",
            2,
            now,
            Some("parent-elsewhere"),
        );
        let report = sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        assert_eq!(report.quarantined, vec!["subagent-orphan-old".to_string()]);
        assert!(dir.path().join("subagent-orphan-new").exists());
    }

    #[test]
    fn quarantine_and_registry_directories_are_not_treated_as_sessions() {
        let (dir, store, now) = setup();
        std::fs::create_dir_all(dir.path().join(".deleted").join("something-old")).unwrap();
        std::fs::create_dir_all(dir.path().join("gui-runtime-projection")).unwrap();
        make_session(dir.path(), "old-session", 40, now, None);
        let first = sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        assert_eq!(first.quarantined, vec!["old-session".to_string()]);
        // 再扫一次：隔离区里的内容不会被再次处理，结果稳定。
        let second = sweep_expired_sessions(&store, 30, &HashSet::new(), now).unwrap();
        assert!(second.quarantined.is_empty());
        assert!(dir.path().join(".deleted").is_dir());
    }

    #[test]
    fn directories_without_session_data_are_never_touched() {
        // 真实数据里的 `gui-runtime-projection/` 只有 tasks/，不是会话。
        let (dir, store, now) = setup();
        let helper = dir.path().join("gui-runtime-projection").join("tasks");
        std::fs::create_dir_all(&helper).unwrap();
        std::fs::write(helper.join("tasks.json"), "{}").unwrap();
        let ancient = UNIX_EPOCH + Duration::from_secs(1_000_000);
        for path in [
            helper.join("tasks.json"),
            helper.clone(),
            dir.path().join("gui-runtime-projection"),
        ] {
            File::options()
                .write(true)
                .open(path)
                .ok()
                .map(|f| f.set_modified(ancient));
        }
        std::fs::create_dir_all(dir.path().join("user-notes")).unwrap();
        let report = sweep_expired_sessions(&store, 1, &HashSet::new(), now).unwrap();
        assert!(report.quarantined.is_empty(), "{:?}", report.quarantined);
        assert!(dir.path().join("gui-runtime-projection").exists());
        assert!(dir.path().join("user-notes").exists());
    }

    #[test]
    fn a_missing_root_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSessionStore::new(dir.path().join("does-not-exist"));
        let report =
            sweep_expired_sessions(&store, 30, &HashSet::new(), SystemTime::now()).unwrap();
        assert_eq!(report, RetentionReport::default());
    }
}
