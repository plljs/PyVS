//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：session_manager.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 会话管理器。
//!
//! 本模块对齐 TS 会话管理功能，提供完整的会话生命周期管理。
//! 包括会话创建、恢复、切换、列表和元数据管理。

use crate::{
    FileSessionStore, HistoryEvent, PersistentResumeIndex, ResumePointerExt, SessionError,
    SessionHistory, SessionStore, Transcript, flush_session_storage,
};
use poem_i18n::{t, t_with_params};
use poem_protocol::{Message, MessageRole, SessionId};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const API_PROFILE_KEY: &str = "apiProfileId";
const API_MODEL_KEY: &str = "apiModel";

/// 会话元数据。
///
/// 包含会话的基本信息，支持 serde 序列化用于持久化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionMetadata {
    /// 会话 ID。
    #[serde(rename = "sessionId")]
    pub session_id: SessionId,
    /// 创建时间（Unix 时间戳秒）。
    #[serde(rename = "createdAt")]
    pub created_at: u64,
    /// 最后更新时间（Unix 时间戳秒）。
    #[serde(rename = "updatedAt")]
    pub updated_at: u64,
    /// 消息数量。
    #[serde(rename = "messageCount")]
    pub message_count: usize,
    /// 会话标题（可选）。
    pub title: Option<String>,
    /// 工具调用次数。
    #[serde(rename = "toolCallCount")]
    pub tool_call_count: usize,
    /// 总 token 使用量。
    #[serde(rename = "totalTokens")]
    pub total_tokens: u64,
    /// 旧 TS metadata 中记录的进程 ID。
    #[serde(default, rename = "pid", skip_serializing_if = "Option::is_none")]
    pub legacy_pid: Option<u32>,
    /// 旧 TS metadata 中记录的工作目录。
    #[serde(default, rename = "cwd", skip_serializing_if = "Option::is_none")]
    pub legacy_cwd: Option<PathBuf>,
    /// 旧 TS metadata 中记录的会话种类。
    #[serde(default, rename = "kind", skip_serializing_if = "Option::is_none")]
    pub legacy_kind: Option<String>,
    /// 旧 TS metadata 中记录的入口点。
    #[serde(
        default,
        rename = "entrypoint",
        skip_serializing_if = "Option::is_none"
    )]
    pub legacy_entrypoint: Option<String>,
    /// 旧 TS metadata 中记录的启动时间，通常是毫秒时间戳或 ISO 文本。
    #[serde(default, rename = "startedAt", skip_serializing_if = "Option::is_none")]
    pub legacy_started_at: Option<serde_json::Value>,
    /// 未被 Rust schema 明确消费的旧 metadata 字段。
    #[serde(default, flatten, skip_serializing_if = "serde_json::Map::is_empty")]
    pub legacy_extra: serde_json::Map<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for SessionMetadata {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let object = value
            .as_object_mut()
            .ok_or_else(|| serde::de::Error::custom(t("session.metadataMustBeObject")))?;
        let session_id_text = take_string(object, "session_id")
            .or_else(|| take_string(object, "sessionId"))
            .ok_or_else(|| serde::de::Error::custom(t("session.metadataMissingSessionId")))?;
        let session_id = SessionId::new(session_id_text)
            .map_err(|error| serde::de::Error::custom(error.to_string()))?;
        let legacy_started_at = object.get("startedAt").cloned();
        let created_at = crate::timestamps::take_timestamp_seconds(
            object,
            &["created_at", "createdAt", "startedAt"],
        )
        .unwrap_or(0);
        let updated_at =
            crate::timestamps::take_timestamp_seconds(object, &["updated_at", "updatedAt"])
                .unwrap_or(0);
        let message_count = take_u64(object, "message_count")
            .or_else(|| take_u64(object, "messageCount"))
            .unwrap_or(0) as usize;
        let title = take_string(object, "title").or_else(|| take_string(object, "summary"));
        let tool_call_count = take_u64(object, "tool_call_count")
            .or_else(|| take_u64(object, "toolCallCount"))
            .unwrap_or(0) as usize;
        let total_tokens = take_u64(object, "total_tokens")
            .or_else(|| take_u64(object, "totalTokens"))
            .unwrap_or(0);
        let legacy_pid = take_u64(object, "pid").map(|value| value as u32);
        let legacy_cwd = take_string(object, "cwd").map(PathBuf::from);
        let legacy_kind = take_string(object, "kind");
        let legacy_entrypoint = take_string(object, "entrypoint");
        let legacy_extra = object.clone();
        Ok(Self {
            session_id,
            created_at,
            updated_at,
            message_count,
            title,
            tool_call_count,
            total_tokens,
            legacy_pid,
            legacy_cwd,
            legacy_kind,
            legacy_entrypoint,
            legacy_started_at,
            legacy_extra,
        })
    }
}

impl SessionMetadata {
    /// 创建新的会话元数据。
    pub fn new(session_id: SessionId) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self {
            session_id,
            created_at: now,
            updated_at: now,
            message_count: 0,
            title: None,
            tool_call_count: 0,
            total_tokens: 0,
            legacy_pid: None,
            legacy_cwd: None,
            legacy_kind: None,
            legacy_entrypoint: None,
            legacy_started_at: None,
            legacy_extra: serde_json::Map::new(),
        }
    }

    /// 会话上次显式选择的 API 档案 ID 与模型。
    ///
    /// 存在 `legacy_extra` 里：旧版本读到这两个键会原样保留，不会报错，也不需要迁移。
    pub fn api_selection(&self) -> (Option<String>, Option<String>) {
        let read = |key: &str| {
            self.legacy_extra
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        (read(API_PROFILE_KEY), read(API_MODEL_KEY))
    }

    /// 记录会话的 API 档案与模型；传 `None` 表示清除。返回元数据是否发生了变化。
    pub fn set_api_selection(&mut self, profile_id: Option<&str>, model: Option<&str>) -> bool {
        let before = self.api_selection();
        for (key, value) in [(API_PROFILE_KEY, profile_id), (API_MODEL_KEY, model)] {
            match value.map(str::trim).filter(|value| !value.is_empty()) {
                Some(value) => {
                    self.legacy_extra.insert(
                        key.to_string(),
                        serde_json::Value::String(value.to_string()),
                    );
                }
                None => {
                    self.legacy_extra.remove(key);
                }
            }
        }
        before != self.api_selection()
    }

    /// 更新最后修改时间。
    pub fn touch(&mut self) {
        self.updated_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
    }
}

fn take_string(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    object.remove(key).and_then(|value| match value {
        serde_json::Value::String(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    })
}

fn take_u64(object: &mut serde_json::Map<String, serde_json::Value>, key: &str) -> Option<u64> {
    object.remove(key).and_then(|value| match value {
        serde_json::Value::Number(number) => number.as_u64(),
        serde_json::Value::String(value) => value.parse().ok(),
        _ => None,
    })
}

/// 会话状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionState {
    /// 空闲。
    Idle,
    /// 查询运行中。
    Running,
    /// 已暂停。
    Paused,
    /// 已完成。
    Completed,
}

/// 活跃会话。
#[derive(Debug)]
pub struct ActiveSession {
    /// 会话 ID。
    pub session_id: SessionId,
    /// 会话历史。
    pub history: SessionHistory,
    /// 会话元数据。
    pub metadata: SessionMetadata,
    /// 会话状态。
    pub state: SessionState,
}

impl ActiveSession {
    /// 创建活跃会话。
    pub fn new(session_id: SessionId) -> Self {
        let metadata = SessionMetadata::new(session_id.clone());
        Self {
            session_id: session_id.clone(),
            history: SessionHistory::new(session_id),
            metadata,
            state: SessionState::Idle,
        }
    }

    /// 添加用户消息。
    pub fn add_user_message(&mut self, text: &str) {
        let message = Message::text(MessageRole::User, text);
        self.history.push(HistoryEvent::Message(message));
        self.metadata.message_count += 1;
        self.metadata.touch();
    }

    /// 添加助手消息。
    pub fn add_assistant_message(&mut self, text: &str) {
        let message = Message::text(MessageRole::Assistant, text);
        self.history.push(HistoryEvent::Message(message));
        self.metadata.message_count += 1;
        self.metadata.touch();
    }

    /// 获取上下文消息。
    pub fn context_messages(&self) -> Vec<&Message> {
        self.history.context_messages()
    }

    /// 压缩历史。
    pub fn compact(&mut self, max_messages: usize) -> usize {
        let result = self.history.compact(max_messages);
        self.metadata.message_count = self.history.message_count();
        self.metadata.touch();
        result
    }
}

/// 会话管理器。
///
/// 管理所有会话的生命周期，包括创建、恢复、切换和持久化。
#[derive(Debug)]
pub struct SessionManager {
    /// 活跃会话。
    active_sessions: HashMap<SessionId, ActiveSession>,
    /// 当前会话 ID。
    current_session_id: Option<SessionId>,
    /// 会话存储。
    store: FileSessionStore,
    /// 恢复索引。
    resume_index: PersistentResumeIndex,
    /// 恢复索引持久化路径。
    resume_index_path: PathBuf,
    /// 最大活跃会话数。
    max_active_sessions: usize,
}

impl SessionManager {
    /// 创建会话管理器。
    pub fn new(store_root: impl Into<PathBuf>) -> Self {
        let store_root = store_root.into();
        let resume_index_path = store_root.join("resume-index.json");
        let resume_index =
            PersistentResumeIndex::load(&resume_index_path).unwrap_or_else(|error| {
                tracing::warn!(
                    path = %resume_index_path.display(),
                    error = %error,
                    "failed to restore resume index; rebuilding it from future session operations"
                );
                PersistentResumeIndex::new()
            });
        Self {
            active_sessions: HashMap::new(),
            current_session_id: None,
            store: FileSessionStore::new(store_root),
            resume_index,
            resume_index_path,
            max_active_sessions: 10,
        }
    }

    /// 创建新会话。
    pub fn create_session(&mut self, session_id: SessionId) -> Result<(), SessionError> {
        if self.active_sessions.len() >= self.max_active_sessions {
            return Err(SessionError::InvalidInput {
                reason: t_with_params(
                    "session.maxActiveSessionsReached",
                    &[("max", &self.max_active_sessions.to_string())],
                ),
            });
        }

        let session = ActiveSession::new(session_id.clone());
        self.active_sessions.insert(session_id.clone(), session);
        self.current_session_id = Some(session_id);
        Ok(())
    }

    /// 创建带默认 ID 的新会话。
    pub fn create_new_session(&mut self) -> Result<SessionId, SessionError> {
        let session_id = self.generate_session_id();
        self.create_session(session_id.clone())?;
        Ok(session_id)
    }

    /// 切换当前会话。
    pub fn switch_session(&mut self, session_id: &SessionId) -> Result<(), SessionError> {
        if !self.active_sessions.contains_key(session_id) {
            return Err(SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sessionNotFound",
                    &[("sessionId", session_id.as_str())],
                ),
            });
        }
        self.current_session_id = Some(session_id.clone());
        Ok(())
    }

    /// 获取当前会话。
    pub fn current_session(&self) -> Option<&ActiveSession> {
        self.current_session_id
            .as_ref()
            .and_then(|id| self.active_sessions.get(id))
    }

    /// 获取当前会话（可变）。
    pub fn current_session_mut(&mut self) -> Option<&mut ActiveSession> {
        self.current_session_id
            .as_ref()
            .and_then(|id| self.active_sessions.get_mut(id))
    }

    /// 获取指定会话。
    pub fn get_session(&self, session_id: &SessionId) -> Option<&ActiveSession> {
        self.active_sessions.get(session_id)
    }

    /// 获取指定会话（可变）。
    pub fn get_session_mut(&mut self, session_id: &SessionId) -> Option<&mut ActiveSession> {
        self.active_sessions.get_mut(session_id)
    }

    /// 获取当前会话 ID。
    pub fn current_session_id(&self) -> Option<&SessionId> {
        self.current_session_id.as_ref()
    }

    /// 列出所有活跃会话 ID。
    pub fn list_active_sessions(&self) -> Vec<&SessionId> {
        self.active_sessions.keys().collect()
    }

    /// 列出存储中的会话。
    pub fn list_stored_sessions(&self) -> Result<Vec<String>, SessionError> {
        self.store.list_sessions()
    }

    /// 恢复会话。
    pub fn resume_session(&mut self, session_id: &SessionId) -> Result<(), SessionError> {
        // 从存储加载 transcript
        let transcript_text = self.store.load_transcript_text(session_id)?;
        let transcript = Transcript::decode_text(&transcript_text)?;

        // 恢复消息
        let messages = transcript.restored_messages()?;

        // 创建活跃会话
        let mut session = ActiveSession::new(session_id.clone());
        let embedded = transcript
            .entries
            .iter()
            .rev()
            .filter(|entry| entry.kind == "session_metadata")
            .find_map(|entry| {
                let mut value: serde_json::Value = serde_json::from_str(&entry.text).ok()?;
                value
                    .as_object_mut()?
                    .insert("sessionId".into(), serde_json::json!(session_id.as_str()));
                serde_json::from_value::<SessionMetadata>(value).ok()
            });
        let mut metadata = match (self.store.load_metadata(session_id).ok(), embedded) {
            (Some(mut disk), Some(embedded)) => {
                if disk.created_at == 0 {
                    disk.created_at = embedded.created_at;
                }
                if disk.updated_at == 0 {
                    disk.updated_at = embedded.updated_at;
                }
                Some(disk)
            }
            (disk, embedded) => disk.or(embedded),
        };
        let persisted_times = metadata.as_ref().map(|metadata| {
            (
                chrono::DateTime::from_timestamp(metadata.created_at as i64, 0).unwrap_or_default(),
                chrono::DateTime::from_timestamp(metadata.updated_at as i64, 0).unwrap_or_default(),
            )
        });
        let message_times = transcript
            .entries
            .iter()
            .filter_map(|entry| crate::timestamps::explicit_message_time(&entry.text))
            .chain(
                transcript_text
                    .lines()
                    .filter_map(crate::timestamps::explicit_message_time),
            );
        let (created, updated) = crate::timestamps::resolve_times(
            persisted_times,
            message_times,
            &self.store.transcript_path(session_id),
        );
        let metadata = metadata.get_or_insert_with(|| SessionMetadata::new(session_id.clone()));
        metadata.created_at = created.timestamp().max(0) as u64;
        metadata.updated_at = updated.timestamp().max(0) as u64;
        session.metadata = metadata.clone();
        for message in messages {
            session.history.push(HistoryEvent::Message(message));
        }

        // 记录恢复
        session.history.push(HistoryEvent::Resumed {
            from: session_id.clone(),
        });
        session.metadata.message_count = session.history.message_count();

        let previous_current = self.current_session_id.clone();
        self.active_sessions.insert(session_id.clone(), session);
        self.current_session_id = Some(session_id.clone());

        let previous_index = self.resume_index.clone();
        self.resume_index.remember(ResumePointerExt::new(
            session_id.clone(),
            self.store.transcript_path(session_id),
        ));
        if let Err(error) = self.resume_index.save(&self.resume_index_path) {
            self.resume_index = previous_index;
            self.active_sessions.remove(session_id);
            self.current_session_id = previous_current;
            return Err(SessionError::InvalidInput {
                reason: format!("failed to persist resume index: {error}"),
            });
        }

        Ok(())
    }

    /// 保存当前会话。
    pub fn save_current_session(&self) -> Result<Option<PathBuf>, SessionError> {
        let Some(session_id) = &self.current_session_id else {
            return Ok(None);
        };
        let Some(session) = self.active_sessions.get(session_id) else {
            return Ok(None);
        };

        let transcript = Transcript::from_history(&session.history);
        let path = flush_session_storage(&self.store, session_id, &transcript)?;
        self.store.save_metadata(session_id, &session.metadata)?;
        Ok(Some(path))
    }

    /// 保存指定会话。
    pub fn save_session(&self, session_id: &SessionId) -> Result<Option<PathBuf>, SessionError> {
        let Some(session) = self.active_sessions.get(session_id) else {
            return Ok(None);
        };

        let transcript = Transcript::from_history(&session.history);
        let path = flush_session_storage(&self.store, session_id, &transcript)?;
        self.store.save_metadata(session_id, &session.metadata)?;
        Ok(Some(path))
    }

    /// 关闭会话。
    pub fn close_session(&mut self, session_id: &SessionId) -> Result<(), SessionError> {
        // 先保存
        let transcript_path = self.save_session(session_id)?;
        if let Some(transcript_path) = transcript_path {
            // 收尾压缩：仅在关闭时、状态事件数超过较小阈值时执行，不在保存热路径。
            self.store.finalize_session(session_id)?;
            let previous_index = self.resume_index.clone();
            self.resume_index
                .remember(ResumePointerExt::new(session_id.clone(), transcript_path));
            if let Err(error) = self.resume_index.save(&self.resume_index_path) {
                self.resume_index = previous_index;
                return Err(SessionError::InvalidInput {
                    reason: format!("failed to persist resume index: {error}"),
                });
            }
        }

        // 移除活跃会话
        self.active_sessions.remove(session_id);

        // 如果关闭的是当前会话，切换到其他会话
        if self.current_session_id.as_ref() == Some(session_id) {
            self.current_session_id = self.active_sessions.keys().next().cloned();
        }

        Ok(())
    }

    /// 获取恢复索引。
    pub fn resume_index(&self) -> &PersistentResumeIndex {
        &self.resume_index
    }

    /// 获取存储引用。
    pub fn store(&self) -> &FileSessionStore {
        &self.store
    }

    /// 生成会话 ID。
    fn generate_session_id(&self) -> SessionId {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let id = format!("session-{timestamp}");
        SessionId::new(id).unwrap_or_else(|error| {
            tracing::error!(error = %error, "generated session id failed validation");
            SessionId::generated()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn loading_missing_or_malformed_dates_does_not_create_activity() {
        for fields in [
            serde_json::json!({}),
            serde_json::json!({"createdAt":"bad","updatedAt":null}),
        ] {
            let mut value = fields;
            value["sessionId"] = serde_json::json!("unknown-time");
            let first: SessionMetadata = serde_json::from_value(value.clone()).unwrap();
            let second: SessionMetadata = serde_json::from_value(value).unwrap();
            assert_eq!(first.created_at, 0);
            assert_eq!(first.updated_at, 0);
            assert_eq!(first, second);
        }
    }

    #[test]
    fn metadata_accepts_iso_and_milliseconds_without_losing_legacy_provenance() {
        let metadata: SessionMetadata = serde_json::from_value(serde_json::json!({
            "sessionId":"legacy-dates", "createdAt":"2025-10-09T08:53:20Z",
            "updatedAt":1760000120000u64, "startedAt":"2025-10-09T08:53:20Z", "cwd":"D:/work",
        }))
        .unwrap();
        assert_eq!(metadata.created_at, 1760000000);
        assert_eq!(metadata.updated_at, 1760000120);
        assert_eq!(
            metadata.legacy_started_at,
            Some(serde_json::json!("2025-10-09T08:53:20Z"))
        );
        assert_eq!(metadata.legacy_cwd, Some(PathBuf::from("D:/work")));
    }

    fn temp_root() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("poem-session-mgr-{nonce}"))
    }

    #[test]
    fn session_manager_create_and_switch() {
        let mut manager = SessionManager::new(temp_root());

        let id1 = SessionId::new("session-1").unwrap();
        let id2 = SessionId::new("session-2").unwrap();

        manager.create_session(id1.clone()).unwrap();
        assert_eq!(manager.current_session_id(), Some(&id1));

        manager.create_session(id2.clone()).unwrap();
        assert_eq!(manager.current_session_id(), Some(&id2));

        manager.switch_session(&id1).unwrap();
        assert_eq!(manager.current_session_id(), Some(&id1));
    }

    #[test]
    fn session_manager_add_messages() {
        let mut manager = SessionManager::new(temp_root());
        let id = SessionId::new("session-msg").unwrap();
        manager.create_session(id).unwrap();

        {
            let session = manager.current_session_mut().unwrap();
            session.add_user_message("你好");
            session.add_assistant_message("你好！有什么可以帮你的吗？");
        }

        let session = manager.current_session().unwrap();
        assert_eq!(session.metadata.message_count, 2);
        assert_eq!(session.history.len(), 2);
    }

    #[test]
    fn session_manager_save_and_resume() {
        let root = temp_root();
        let id = SessionId::new("session-save").unwrap();

        // 创建并保存会话
        {
            let mut manager = SessionManager::new(&root);
            manager.create_session(id.clone()).unwrap();
            {
                let session = manager.current_session_mut().unwrap();
                session.add_user_message("测试消息");
                session.add_assistant_message("收到");
            }
            manager.save_current_session().unwrap();
        }

        // 恢复会话
        {
            let mut manager = SessionManager::new(&root);
            manager.resume_session(&id).unwrap();
            let session = manager.current_session().unwrap();
            assert_eq!(session.metadata.message_count, 2);
            assert!(manager.resume_index().find(&id).is_some());
        }

        let restored_index_manager = SessionManager::new(&root);
        assert!(restored_index_manager.resume_index().find(&id).is_some());
    }

    #[test]
    fn resume_and_save_preserve_activity_until_new_message() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new("historical-resume").unwrap();
        {
            let mut manager = SessionManager::new(root.path());
            manager.create_session(id.clone()).unwrap();
            let session = manager.current_session_mut().unwrap();
            session.add_user_message("historical prompt");
            session.metadata.created_at = 1760000000;
            session.metadata.updated_at = 1760000120;
            session.metadata.title = Some("preserve title".into());
            manager.save_current_session().unwrap();
        }
        let mut manager = SessionManager::new(root.path());
        manager.resume_session(&id).unwrap();
        assert_eq!(
            manager.current_session().unwrap().metadata.updated_at,
            1760000120
        );
        assert_eq!(
            manager.current_session().unwrap().metadata.title.as_deref(),
            Some("preserve title")
        );
        manager.save_session(&id).unwrap();
        let metadata = manager.store.load_metadata(&id).unwrap();
        assert_eq!(metadata.created_at, 1760000000);
        assert_eq!(metadata.updated_at, 1760000120);
        manager
            .current_session_mut()
            .unwrap()
            .add_user_message("new prompt");
        assert!(manager.current_session().unwrap().metadata.updated_at > metadata.updated_at);
    }

    #[test]
    fn resume_without_metadata_uses_stable_file_time() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new("legacy-resume").unwrap();
        let store = FileSessionStore::new(root.path().to_path_buf());
        use crate::SessionStore;
        store
            .save_transcript(
                &id,
                &Transcript::from_messages(&[Message::text(MessageRole::User, "old prompt")])
                    .unwrap(),
            )
            .unwrap();
        let old = UNIX_EPOCH + std::time::Duration::from_secs(1760000000);
        std::fs::File::options()
            .write(true)
            .open(store.transcript_path(&id))
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old))
            .unwrap();
        let mut manager = SessionManager::new(root.path());
        manager.resume_session(&id).unwrap();
        assert_eq!(
            manager.current_session().unwrap().metadata.updated_at,
            1760000000
        );
        manager.save_current_session().unwrap();
        drop(manager);
        let mut restarted = SessionManager::new(root.path());
        restarted.resume_session(&id).unwrap();
        assert_eq!(
            restarted.current_session().unwrap().metadata.updated_at,
            1760000000
        );
    }

    #[test]
    fn session_manager_list_sessions() {
        let mut manager = SessionManager::new(temp_root());

        manager
            .create_session(SessionId::new("session-a").unwrap())
            .unwrap();
        manager
            .create_session(SessionId::new("session-b").unwrap())
            .unwrap();

        let active = manager.list_active_sessions();
        assert_eq!(active.len(), 2);
    }

    #[test]
    fn session_manager_close_session() {
        let mut manager = SessionManager::new(temp_root());
        let id1 = SessionId::new("session-close-1").unwrap();
        let id2 = SessionId::new("session-close-2").unwrap();

        manager.create_session(id1.clone()).unwrap();
        manager.create_session(id2.clone()).unwrap();

        manager.close_session(&id2).unwrap();
        assert_eq!(manager.current_session_id(), Some(&id1));
        assert_eq!(manager.list_active_sessions().len(), 1);
    }

    #[test]
    fn session_metadata_preserves_legacy_process_and_entrypoint_fields() {
        let metadata: SessionMetadata = serde_json::from_str(
            r#"{
                "sessionId":"legacy-session",
                "pid":4242,
                "cwd":"D:/repo",
                "kind":"interactive",
                "entrypoint":"cli",
                "startedAt":1760000000123,
                "summary":"legacy title",
                "gitBranch":"main"
            }"#,
        )
        .unwrap();

        assert_eq!(metadata.session_id.as_str(), "legacy-session");
        assert_eq!(metadata.legacy_pid, Some(4242));
        assert_eq!(metadata.legacy_cwd, Some(PathBuf::from("D:/repo")));
        assert_eq!(metadata.legacy_kind.as_deref(), Some("interactive"));
        assert_eq!(metadata.legacy_entrypoint.as_deref(), Some("cli"));
        assert_eq!(
            metadata
                .legacy_started_at
                .as_ref()
                .and_then(|value| value.as_u64()),
            Some(1760000000123)
        );
        assert_eq!(metadata.created_at, 1_760_000_000);
        assert_eq!(metadata.title.as_deref(), Some("legacy title"));
        assert_eq!(
            metadata
                .legacy_extra
                .get("gitBranch")
                .and_then(|value| value.as_str()),
            Some("main")
        );
    }

    #[test]
    fn session_metadata_serializes_ts_compatible_camel_case_fields() {
        let mut metadata = SessionMetadata::new(SessionId::new("compat-session").unwrap());
        metadata.created_at = 1_760_000_000;
        metadata.updated_at = 1_760_000_111;
        metadata.message_count = 3;
        metadata.tool_call_count = 2;
        metadata.total_tokens = 99;
        metadata.legacy_pid = Some(4242);
        metadata.legacy_cwd = Some(PathBuf::from("D:/repo"));
        metadata.legacy_kind = Some("interactive".to_string());
        metadata.legacy_entrypoint = Some("cli".to_string());
        metadata.legacy_started_at = Some(serde_json::json!(1760000000123u64));
        metadata.legacy_extra.insert(
            "gitBranch".to_string(),
            serde_json::Value::String("main".to_string()),
        );

        let value = serde_json::to_value(&metadata).unwrap();
        assert_eq!(
            value.get("sessionId").and_then(|value| value.as_str()),
            Some("compat-session")
        );
        assert_eq!(
            value.get("createdAt").and_then(|value| value.as_u64()),
            Some(1_760_000_000)
        );
        assert_eq!(
            value.get("updatedAt").and_then(|value| value.as_u64()),
            Some(1_760_000_111)
        );
        assert_eq!(
            value.get("messageCount").and_then(|value| value.as_u64()),
            Some(3)
        );
        assert_eq!(
            value.get("toolCallCount").and_then(|value| value.as_u64()),
            Some(2)
        );
        assert_eq!(
            value.get("totalTokens").and_then(|value| value.as_u64()),
            Some(99)
        );
        assert_eq!(
            value.get("gitBranch").and_then(|value| value.as_str()),
            Some("main")
        );
        assert!(value.get("session_id").is_none());
        assert!(value.get("legacy_extra").is_none());

        let decoded: SessionMetadata = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.session_id.as_str(), "compat-session");
        assert_eq!(
            decoded
                .legacy_extra
                .get("gitBranch")
                .and_then(|value| value.as_str()),
            Some("main")
        );
    }
}

#[cfg(test)]
mod api_selection_tests {
    use super::*;

    fn metadata() -> SessionMetadata {
        SessionMetadata::new(SessionId::new("api-sel".to_string()).unwrap())
    }

    #[test]
    fn selection_round_trips_and_reports_changes() {
        let mut meta = metadata();
        assert_eq!(meta.api_selection(), (None, None));
        assert!(meta.set_api_selection(Some("p1"), Some("m1")));
        assert!(
            !meta.set_api_selection(Some(" p1 "), Some("m1")),
            "same value is not a change"
        );
        let json = serde_json::to_string(&meta).unwrap();
        let back: SessionMetadata = serde_json::from_str(&json).unwrap();
        assert_eq!(back.api_selection(), (Some("p1".into()), Some("m1".into())));
        assert!(meta.set_api_selection(None, None));
        assert_eq!(meta.api_selection(), (None, None));
    }

    #[test]
    fn a_file_without_the_keys_reads_as_no_selection_and_keeps_other_extras() {
        let meta: SessionMetadata =
            serde_json::from_str(r#"{"sessionId":"old-one","title":"t","custom":7}"#).unwrap();
        assert_eq!(meta.api_selection(), (None, None));
        assert_eq!(meta.legacy_extra.get("custom"), Some(&serde_json::json!(7)));
    }
}
