//! SQLite 会话存储后端。
//!
//! 包装 `poem_db::ThreadStore` trait，为 `poem_session::SessionStore` 提供
//! 可选的 SQLite 持久化后端。通过 feature flag `sqlite-backend` 启用。
//!
//! ## 设计权衡
//!
//! `SessionStore` 是同步 trait，而 `ThreadStore` 是异步 trait。适配器通过
//! `tokio::runtime::Handle::block_on` 在同步上下文中调用异步 store。
//! 这要求调用方已处于 tokio runtime 中（多线程 runtime 推荐）。
//!
//! ## 数据映射
//!
//! 每个 `TranscriptEntry` 映射为一个 `SessionEvent`：
//! - `kind`: 转换为 `EventKind`（未知 kind 归为 `Custom`）
//! - `text`: 作为 JSON content 存储
//!
//! 读取时反向映射，重建 `Transcript`。
//!
//! ## 重要说明
//!
//! 由于 `ThreadStore::create_thread()` 生成自己的 UUID v7 ID，
//! 调用方应先通过 `create_thread` 创建线程，然后使用返回的 `thread_id`
//! 作为 `session_id` 调用 `save_transcript` 和 `load_transcript_text`。

use crate::storage::SessionStore;
use crate::{SessionError, Transcript, TranscriptEntry};
use poem_db::ThreadStore;
use poem_db::types::{EventKind, SessionEvent as DbSessionEvent};
use poem_db::{ListEventsParams, SortOrder};
use poem_i18n::t_with_params;
use poem_protocol::SessionId;
use std::path::{Path, PathBuf};

/// SQLite 会话存储。
///
/// 包装任意实现 `ThreadStore` 的 SQLite store（如 `SqliteThreadStore`），
/// 适配为 `SessionStore` trait。
pub struct SqliteSessionStore<S: ThreadStore> {
    store: S,
    /// 数据库文件路径（用于返回 save_transcript 的 PathBuf）。
    db_path: PathBuf,
}

impl<S: ThreadStore> SqliteSessionStore<S> {
    /// 创建 SQLite 会话存储。
    pub fn new(store: S, db_path: impl Into<PathBuf>) -> Self {
        Self {
            store,
            db_path: db_path.into(),
        }
    }

    /// 获取底层 ThreadStore 引用。
    pub fn store(&self) -> &S {
        &self.store
    }
}

impl<S: ThreadStore> std::fmt::Debug for SqliteSessionStore<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteSessionStore")
            .field("db_path", &self.db_path)
            .finish()
    }
}

fn kind_str_to_event_kind(kind: &str) -> EventKind {
    match kind {
        "message" | "message_record" | "message_json" => EventKind::Message,
        "usage" => EventKind::Usage,
        "tool_call" => EventKind::ToolCall,
        "error" => EventKind::Error,
        "state_change" => EventKind::StateChange,
        "compact" => EventKind::Compact,
        _ => EventKind::Custom,
    }
}

fn event_kind_to_kind_str(kind: &EventKind) -> &'static str {
    match kind {
        EventKind::Message => "message",
        EventKind::Usage => "usage",
        EventKind::ToolCall => "tool_call",
        EventKind::Error => "error",
        EventKind::StateChange => "state_change",
        EventKind::Compact => "compact",
        EventKind::Custom => "custom",
    }
}

fn block_on<F: std::future::Future>(future: F) -> Result<F::Output, SessionError> {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => Ok(tokio::task::block_in_place(|| handle.block_on(future))),
        Err(_) => {
            let rt = tokio::runtime::Runtime::new().map_err(|e| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.createTokioRuntimeFailed",
                    &[("error", &e.to_string())],
                ),
            })?;
            Ok(rt.block_on(future))
        }
    }
}

fn session_event_to_entry(event: &DbSessionEvent) -> Result<TranscriptEntry, SessionError> {
    if let Some(obj) = event.content.as_object() {
        if let (Some(kind), Some(text)) = (obj.get("kind"), obj.get("text")) {
            if let (Some(kind_str), Some(text_str)) = (kind.as_str(), text.as_str()) {
                return Ok(TranscriptEntry {
                    kind: kind_str.to_string(),
                    text: text_str.to_string(),
                });
            }
        }
    }

    let kind_str = event_kind_to_kind_str(&event.kind);
    let text = if event.content.is_string() {
        event.content.as_str().unwrap_or("").to_string()
    } else {
        event.content.to_string()
    };

    Ok(TranscriptEntry {
        kind: kind_str.to_string(),
        text,
    })
}

impl<S: ThreadStore> SessionStore for SqliteSessionStore<S> {
    fn save_transcript(
        &self,
        session_id: &SessionId,
        transcript: &Transcript,
    ) -> Result<PathBuf, SessionError> {
        // 直接追加事件 —— 前提是线程已存在
        // 调用方应先调用 ThreadStore::create_thread 创建线程
        let now = chrono::Utc::now().timestamp();
        let events: Vec<DbSessionEvent> = transcript
            .entries
            .iter()
            .map(|entry| DbSessionEvent {
                id: None,
                thread_id: session_id.clone(),
                kind: kind_str_to_event_kind(&entry.kind),
                content: serde_json::json!({
                    "kind": entry.kind,
                    "text": entry.text,
                }),
                timestamp: now,
            })
            .collect();

        block_on(self.store.append_events(session_id, &events))
            .map_err(|e| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sqliteWriteEventFailed",
                    &[("error", &e.to_string())],
                ),
            })?
            .map_err(|e| SessionError::InvalidInput {
                reason: t_with_params("session.databaseWriteError", &[("error", &e.to_string())]),
            })?;

        Ok(self.db_path.clone())
    }

    fn load_transcript_text(&self, session_id: &SessionId) -> Result<String, SessionError> {
        let params = ListEventsParams {
            kind: None,
            limit: None,
            offset: None,
            sort: Some(SortOrder::CreatedAsc),
        };

        let events = block_on(self.store.read_events(session_id, params))
            .map_err(|e| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sqliteReadEventFailed",
                    &[("error", &e.to_string())],
                ),
            })?
            .map_err(|e| SessionError::InvalidInput {
                reason: t_with_params("session.databaseError", &[("error", &e.to_string())]),
            })?;

        let transcript = Transcript {
            entries: events
                .iter()
                .map(session_event_to_entry)
                .collect::<Result<Vec<_>, _>>()?,
        };

        Ok(transcript.encode_jsonl())
    }
}

impl<S: ThreadStore> SqliteSessionStore<S> {
    pub fn load_transcript(&self, session_id: &SessionId) -> Result<Transcript, SessionError> {
        let text = self.load_transcript_text(session_id)?;
        if let Ok(transcript) = Transcript::decode_jsonl(&text)
            && !transcript.entries.is_empty()
        {
            return Ok(transcript);
        }
        Transcript::decode_text(&text)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_db::sqlite_async::SqliteThreadStore;

    fn make_transcript() -> Transcript {
        Transcript {
            entries: vec![
                TranscriptEntry {
                    kind: "message".into(),
                    text: "user:你好".into(),
                },
                TranscriptEntry {
                    kind: "message".into(),
                    text: "assistant:你好！".into(),
                },
                TranscriptEntry {
                    kind: "usage".into(),
                    text: "input=10;output=20".into(),
                },
            ],
        }
    }

    async fn create_thread(store: &SqliteThreadStore) -> SessionId {
        let params = poem_db::CreateThreadParams {
            working_dir: std::path::PathBuf::new(),
            model: None,
            name: None,
            parent_thread_id: None,
        };
        store.create_thread(params).await.unwrap().id
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_roundtrip() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("sessions.db");

        let store = SqliteThreadStore::new(&db_path).await.unwrap();
        let session_id = create_thread(&store).await;

        let sqlite_store = SqliteSessionStore::new(store, db_path.clone());
        let transcript = make_transcript();

        sqlite_store
            .save_transcript(&session_id, &transcript)
            .unwrap();

        let text = sqlite_store.load_transcript_text(&session_id).unwrap();
        assert!(text.contains("你好"));

        let loaded = sqlite_store.load_transcript(&session_id).unwrap();
        assert_eq!(loaded.entries.len(), 3);
        assert_eq!(loaded.entries[0].text, "user:你好");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_isolation() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("multi.db");

        let store = SqliteThreadStore::new(&db_path).await.unwrap();
        let session_a = create_thread(&store).await;
        let session_b = create_thread(&store).await;

        let sqlite_store = SqliteSessionStore::new(store, db_path.clone());

        sqlite_store
            .save_transcript(
                &session_a,
                &Transcript {
                    entries: vec![TranscriptEntry {
                        kind: "message".into(),
                        text: "A content".into(),
                    }],
                },
            )
            .unwrap();
        sqlite_store
            .save_transcript(
                &session_b,
                &Transcript {
                    entries: vec![TranscriptEntry {
                        kind: "message".into(),
                        text: "B content".into(),
                    }],
                },
            )
            .unwrap();

        let text_a = sqlite_store.load_transcript_text(&session_a).unwrap();
        let text_b = sqlite_store.load_transcript_text(&session_b).unwrap();

        assert!(text_a.contains("A content") && !text_a.contains("B content"));
        assert!(text_b.contains("B content") && !text_b.contains("A content"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn test_append() {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("append.db");

        let store = SqliteThreadStore::new(&db_path).await.unwrap();
        let session_id = create_thread(&store).await;

        let sqlite_store = SqliteSessionStore::new(store, db_path.clone());

        sqlite_store
            .save_transcript(
                &session_id,
                &Transcript {
                    entries: vec![TranscriptEntry {
                        kind: "message".into(),
                        text: "first".into(),
                    }],
                },
            )
            .unwrap();
        sqlite_store
            .save_transcript(
                &session_id,
                &Transcript {
                    entries: vec![TranscriptEntry {
                        kind: "message".into(),
                        text: "second".into(),
                    }],
                },
            )
            .unwrap();

        let loaded = sqlite_store.load_transcript(&session_id).unwrap();
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entries[0].text, "first");
        assert_eq!(loaded.entries[1].text, "second");
    }

    #[test]
    fn test_kind_mapping() {
        for kind in [
            "message",
            "usage",
            "tool_call",
            "error",
            "state_change",
            "compact",
            "unknown",
        ] {
            let event_kind = kind_str_to_event_kind(kind);
            let back = event_kind_to_kind_str(&event_kind);
            assert!(!back.is_empty());
        }
    }
}
