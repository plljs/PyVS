//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：prompt_history.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::{SessionError, atomic_write_text};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_HISTORY_ITEMS: usize = 100;
const MAX_PASTED_CONTENT_LENGTH: usize = 1024;
const PASTE_STORE_DIR: &str = "paste-cache";

/// TS `history.ts` 中暴露给调用方的提示历史条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptHistoryEntry {
    pub display: String,
    pub pasted_contents: BTreeMap<u64, PromptPastedContent>,
}

impl PromptHistoryEntry {
    pub fn new(display: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            pasted_contents: BTreeMap::new(),
        }
    }
}

/// TS `PastedContent` 子集，持久化存储在提示历史中。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptPastedContent {
    pub id: u64,
    pub content_type: PromptPastedContentType,
    pub content: String,
    pub media_type: Option<String>,
    pub filename: Option<String>,
}

impl PromptPastedContent {
    pub fn text(id: u64, content: impl Into<String>) -> Self {
        Self {
            id,
            content_type: PromptPastedContentType::Text,
            content: content.into(),
            media_type: None,
            filename: None,
        }
    }

    pub fn image(
        id: u64,
        content: impl Into<String>,
        media_type: Option<String>,
        filename: Option<String>,
    ) -> Self {
        Self {
            id,
            content_type: PromptPastedContentType::Image,
            content: content.into(),
            media_type,
            filename,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptPastedContentType {
    Text,
    Image,
}

/// TS `HistorySearchDialog` 使用的带时间戳条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimestampedPromptHistoryEntry {
    pub display: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogEntry {
    display: String,
    #[serde(default)]
    pasted_contents: BTreeMap<u64, StoredPastedContent>,
    timestamp: u64,
    project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPastedContent {
    id: u64,
    #[serde(rename = "type")]
    content_type: PromptPastedContentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filename: Option<String>,
}

/// 持久化提示历史，与 TS `src/history.ts` 兼容。
pub struct PromptHistoryStore {
    config_home: PathBuf,
}

impl PromptHistoryStore {
    pub fn new(config_home: impl Into<PathBuf>) -> Self {
        Self {
            config_home: config_home.into(),
        }
    }

    pub fn history_path(&self) -> PathBuf {
        self.config_home.join("history.jsonl")
    }

    pub fn paste_store_dir(&self) -> PathBuf {
        self.config_home.join(PASTE_STORE_DIR)
    }

    /// 使用 TS 兼容的字段名追加一条提示历史记录。
    pub fn add_to_history(
        &self,
        entry: &PromptHistoryEntry,
        project: &Path,
        session_id: Option<&str>,
        timestamp: u64,
    ) -> Result<(), SessionError> {
        let log_entry = LogEntry {
            display: entry.display.clone(),
            pasted_contents: self.store_pasted_contents(&entry.pasted_contents)?,
            timestamp,
            project: project.to_string_lossy().to_string(),
            session_id: session_id.map(str::to_string),
        };

        fs::create_dir_all(&self.config_home).map_err(|error| {
            SessionError::io(
                t_with_params("session.createPromptHistoryDirFailed", &[]),
                error,
            )
        })?;

        let line =
            serde_json::to_string(&log_entry).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.serializePromptHistoryFailed",
                    &[("error", &error.to_string())],
                ),
            })?;

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.history_path())
            .map_err(|error| {
                SessionError::io(t_with_params("session.openPromptHistoryFailed", &[]), error)
            })?;
        writeln!(file, "{line}")
            .map_err(|error| SessionError::io(&t("session.writePromptHistoryFailed"), error))
    }

    /// TS `getHistory()`：按最新优先的窗口，先当前会话，再其他会话。
    pub fn get_history(
        &self,
        project: &Path,
        current_session_id: &str,
    ) -> Result<Vec<PromptHistoryEntry>, SessionError> {
        let current_project = project.to_string_lossy();
        let mut current_session_entries = Vec::new();
        let mut other_session_entries = Vec::new();

        for entry in self.read_log_entries_newest_first()? {
            if entry.project != current_project {
                continue;
            }

            if entry.session_id.as_deref() == Some(current_session_id) {
                current_session_entries.push(entry);
            } else {
                other_session_entries.push(entry);
            }

            if current_session_entries.len() + other_session_entries.len() >= MAX_HISTORY_ITEMS {
                break;
            }
        }

        let mut resolved = Vec::new();
        for entry in current_session_entries
            .into_iter()
            .chain(other_session_entries.into_iter())
            .take(MAX_HISTORY_ITEMS)
        {
            resolved.push(self.log_entry_to_history_entry(entry)?);
        }
        Ok(resolved)
    }

    /// TS `getTimestampedHistory()`：当前项目、最新优先，并按显示文本去重。
    pub fn get_timestamped_history(
        &self,
        project: &Path,
    ) -> Result<Vec<TimestampedPromptHistoryEntry>, SessionError> {
        let current_project = project.to_string_lossy();
        let mut seen = HashSet::new();
        let mut result = Vec::new();

        for entry in self.read_log_entries_newest_first()? {
            if entry.project != current_project {
                continue;
            }
            if !seen.insert(entry.display.clone()) {
                continue;
            }
            result.push(TimestampedPromptHistoryEntry {
                display: entry.display,
                timestamp: entry.timestamp,
            });
            if result.len() >= MAX_HISTORY_ITEMS {
                break;
            }
        }

        Ok(result)
    }

    /// 从 history.jsonl 中删除指定时间戳的条目。
    ///
    ///  /// 这模拟 TS `removeLastFromHistory()` 的慢路径，用于
    /// 最新的 `addToHistory()` 已经刷入磁盘但提交在语义上被撤销的场景。
    pub fn remove_by_timestamp(&self, timestamp: u64) -> Result<bool, SessionError> {
        let path = self.history_path();
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(SessionError::io(
                    &t("session.readPromptHistoryFailed"),
                    error,
                ));
            }
        };

        let mut removed = false;
        let mut kept = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim();
            let should_remove = serde_json::from_str::<LogEntry>(trimmed)
                .map(|entry| entry.timestamp == timestamp)
                .unwrap_or(false);
            if should_remove {
                removed = true;
            } else {
                kept.push(line);
            }
        }

        if !removed {
            return Ok(false);
        }

        atomic_write_text(
            &path,
            &(kept.join("\n") + if kept.is_empty() { "" } else { "\n" }),
        )?;
        Ok(true)
    }

    fn read_log_entries_newest_first(&self) -> Result<Vec<LogEntry>, SessionError> {
        let path = self.history_path();
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(SessionError::io(
                    &t("session.readPromptHistoryFailed"),
                    error,
                ));
            }
        };

        let mut entries = Vec::new();
        for line in content.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<LogEntry>(trimmed) {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    fn store_pasted_contents(
        &self,
        pasted_contents: &BTreeMap<u64, PromptPastedContent>,
    ) -> Result<BTreeMap<u64, StoredPastedContent>, SessionError> {
        let mut stored = BTreeMap::new();
        for (id, content) in pasted_contents {
            if content.content_type == PromptPastedContentType::Image {
                continue;
            }

            let mut stored_content = StoredPastedContent {
                id: content.id,
                content_type: content.content_type,
                content: None,
                content_hash: None,
                media_type: content.media_type.clone(),
                filename: content.filename.clone(),
            };

            if content.content.len() <= MAX_PASTED_CONTENT_LENGTH {
                stored_content.content = Some(content.content.clone());
            } else {
                let hash = hash_pasted_text(&content.content);
                stored_content.content_hash = Some(hash.clone());
                self.store_pasted_text(&hash, &content.content)?;
            }

            stored.insert(*id, stored_content);
        }
        Ok(stored)
    }

    fn store_pasted_text(&self, hash: &str, content: &str) -> Result<(), SessionError> {
        fs::create_dir_all(self.paste_store_dir())
            .map_err(|error| SessionError::io(&t("session.createPasteCacheDirFailed"), error))?;
        atomic_write_text(self.paste_path(hash), content)
    }

    fn retrieve_pasted_text(&self, hash: &str) -> Result<Option<String>, SessionError> {
        match fs::read_to_string(self.paste_path(hash)) {
            Ok(content) => Ok(Some(content)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(SessionError::io(&t("session.readPasteCacheFailed"), error)),
        }
    }

    fn paste_path(&self, hash: &str) -> PathBuf {
        self.paste_store_dir().join(format!("{hash}.txt"))
    }

    fn log_entry_to_history_entry(
        &self,
        entry: LogEntry,
    ) -> Result<PromptHistoryEntry, SessionError> {
        let mut pasted_contents = BTreeMap::new();
        for (id, stored) in entry.pasted_contents {
            let content = match (stored.content, stored.content_hash) {
                (Some(content), _) if !content.is_empty() => Some(content),
                (Some(_), _) => None,
                (None, Some(hash)) => self
                    .retrieve_pasted_text(&hash)?
                    .filter(|content| !content.is_empty()),
                (None, None) => None,
            };
            let Some(content) = content else {
                continue;
            };
            pasted_contents.insert(
                id,
                PromptPastedContent {
                    id: stored.id,
                    content_type: stored.content_type,
                    content,
                    media_type: stored.media_type,
                    filename: stored.filename,
                },
            );
        }

        Ok(PromptHistoryEntry {
            display: entry.display,
            pasted_contents,
        })
    }
}

pub fn hash_pasted_text(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    format!("{digest:x}").chars().take(16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn project(root: &Path, name: &str) -> PathBuf {
        root.join(name)
    }

    #[test]
    fn hash_pasted_text_matches_ts_sha256_prefix() {
        assert_eq!(hash_pasted_text("hello world"), "b94d27b9934d3e08");
    }

    #[test]
    fn add_to_history_persists_inline_text_and_skips_images_like_ts() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project = project(dir.path(), "project-a");
        let mut entry = PromptHistoryEntry::new("prompt [Pasted text #1]");
        entry
            .pasted_contents
            .insert(1, PromptPastedContent::text(1, "small paste"));
        entry.pasted_contents.insert(
            2,
            PromptPastedContent::image(
                2,
                "base64",
                Some("image/png".to_string()),
                Some("shot.png".to_string()),
            ),
        );

        store
            .add_to_history(&entry, &project, Some("session-a"), 10)
            .unwrap();

        let raw = fs::read_to_string(store.history_path()).unwrap();
        assert!(raw.contains(r#""display":"prompt [Pasted text #1]""#));
        assert!(raw.contains(r#""pastedContents":{"1""#));
        assert!(raw.contains(r#""content":"small paste""#));
        assert!(!raw.contains("base64"));
        assert!(!raw.contains(r#""2""#));
    }

    #[test]
    fn add_to_history_stores_large_text_by_hash_like_ts() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project = project(dir.path(), "project-a");
        let large = "x".repeat(MAX_PASTED_CONTENT_LENGTH + 1);
        let hash = hash_pasted_text(&large);
        let mut entry = PromptHistoryEntry::new("prompt [Pasted text #1 +1 lines]");
        entry
            .pasted_contents
            .insert(1, PromptPastedContent::text(1, large.clone()));

        store
            .add_to_history(&entry, &project, Some("session-a"), 10)
            .unwrap();

        let raw = fs::read_to_string(store.history_path()).unwrap();
        assert!(raw.contains(&format!(r#""contentHash":"{hash}""#)));
        assert!(!raw.contains(&format!(r#""content":"{large}""#)));
        assert_eq!(
            fs::read_to_string(store.paste_store_dir().join(format!("{hash}.txt"))).unwrap(),
            large
        );
        assert_eq!(
            fs::read_dir(store.paste_store_dir())
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
                .count(),
            0
        );

        let restored = store.get_history(&project, "session-a").unwrap();
        assert_eq!(restored[0].pasted_contents[&1].content, large);
    }

    #[test]
    fn reader_skips_empty_inline_pasted_content_like_ts_truthiness() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project = project(dir.path(), "project-a");
        fs::write(
            store.history_path(),
            format!(
                "{}\n",
                serde_json::json!({
                    "display": "prompt [Pasted text #1]",
                    "pastedContents": {
                        "1": {
                            "id": 1,
                            "type": "text",
                            "content": ""
                        }
                    },
                    "timestamp": 1,
                    "project": project.to_string_lossy(),
                    "sessionId": "session-a"
                })
            ),
        )
        .unwrap();

        let restored = store.get_history(&project, "session-a").unwrap();
        assert!(restored[0].pasted_contents.is_empty());
    }

    #[test]
    fn reader_skips_empty_hash_pasted_content_like_ts_truthiness() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project = project(dir.path(), "project-a");
        let hash = hash_pasted_text("");
        fs::create_dir_all(store.paste_store_dir()).unwrap();
        fs::write(store.paste_store_dir().join(format!("{hash}.txt")), "").unwrap();
        fs::write(
            store.history_path(),
            format!(
                "{}\n",
                serde_json::json!({
                    "display": "prompt [Pasted text #1]",
                    "pastedContents": {
                        "1": {
                            "id": 1,
                            "type": "text",
                            "contentHash": hash
                        }
                    },
                    "timestamp": 1,
                    "project": project.to_string_lossy(),
                    "sessionId": "session-a"
                })
            ),
        )
        .unwrap();

        let restored = store.get_history(&project, "session-a").unwrap();
        assert!(restored[0].pasted_contents.is_empty());
    }

    #[test]
    fn get_history_matches_ts_current_session_first_with_window_order() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project_a = project(dir.path(), "project-a");
        let other_project = project(dir.path(), "project-b");

        store
            .add_to_history(
                &PromptHistoryEntry::new("old current"),
                &project_a,
                Some("s1"),
                1,
            )
            .unwrap();
        store
            .add_to_history(
                &PromptHistoryEntry::new("new other"),
                &project_a,
                Some("s2"),
                2,
            )
            .unwrap();
        store
            .add_to_history(
                &PromptHistoryEntry::new("ignored project"),
                &other_project,
                Some("s1"),
                3,
            )
            .unwrap();
        store
            .add_to_history(
                &PromptHistoryEntry::new("new current"),
                &project_a,
                Some("s1"),
                4,
            )
            .unwrap();

        let history = store.get_history(&project_a, "s1").unwrap();
        let displays = history
            .iter()
            .map(|entry| entry.display.as_str())
            .collect::<Vec<_>>();
        assert_eq!(displays, vec!["new current", "old current", "new other"]);
    }

    #[test]
    fn get_timestamped_history_dedupes_by_display_newest_first_like_picker() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project = project(dir.path(), "project-a");

        store
            .add_to_history(&PromptHistoryEntry::new("repeat"), &project, Some("s1"), 1)
            .unwrap();
        store
            .add_to_history(&PromptHistoryEntry::new("unique"), &project, Some("s2"), 2)
            .unwrap();
        store
            .add_to_history(&PromptHistoryEntry::new("repeat"), &project, Some("s3"), 3)
            .unwrap();

        let history = store.get_timestamped_history(&project).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|entry| (entry.display.as_str(), entry.timestamp))
                .collect::<Vec<_>>(),
            vec![("repeat", 3), ("unique", 2)]
        );
    }

    #[test]
    fn remove_by_timestamp_deletes_flushed_entry_like_remove_last_slow_path() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project = project(dir.path(), "project-a");

        store
            .add_to_history(&PromptHistoryEntry::new("keep"), &project, Some("s1"), 1)
            .unwrap();
        store
            .add_to_history(&PromptHistoryEntry::new("remove"), &project, Some("s1"), 2)
            .unwrap();

        assert!(store.remove_by_timestamp(2).unwrap());
        assert!(!store.remove_by_timestamp(404).unwrap());
        assert_eq!(
            fs::read_dir(dir.path())
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
                .count(),
            0
        );
        let history = store.get_history(&project, "s1").unwrap();
        assert_eq!(
            history
                .iter()
                .map(|entry| entry.display.as_str())
                .collect::<Vec<_>>(),
            vec!["keep"]
        );
    }

    #[test]
    fn reader_skips_malformed_json_lines_like_ts() {
        let dir = tempdir().unwrap();
        let store = PromptHistoryStore::new(dir.path());
        let project = project(dir.path(), "project-a");
        fs::create_dir_all(dir.path()).unwrap();
        fs::write(
            store.history_path(),
            format!(
                "{{not-json}}\n{}\n",
                serde_json::json!({
                    "display": "valid",
                    "pastedContents": {},
                    "timestamp": 1,
                    "project": project.to_string_lossy(),
                    "sessionId": "s1"
                })
            ),
        )
        .unwrap();

        let history = store.get_history(&project, "s1").unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].display, "valid");
    }
}
