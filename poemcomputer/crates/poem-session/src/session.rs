//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：session.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 会话完整模型。
//!
//! Session 组合元数据、历史和 transcript，提供全量持久化能力。

use crate::SessionError;
use crate::history::{HistoryEvent, SessionHistory};
use crate::session_manager::SessionMetadata;
use crate::storage::SessionStorage;
use crate::transcript::Transcript;
use poem_protocol::SessionId;
use serde::{Deserialize, Serialize};

/// 会话完整模型。
///
/// 包含元数据、历史和 transcript，支持全量持久化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// 会话元数据。
    pub metadata: SessionMetadata,
    /// 会话历史。
    pub history: SessionHistory,
    /// 会话 transcript。
    pub transcript: Transcript,
}

impl Session {
    /// 创建新会话。
    ///
    /// `session_id` 是会话 ID；返回值是空会话。
    pub fn new(session_id: SessionId) -> Self {
        let metadata = SessionMetadata::new(session_id.clone());
        let history = SessionHistory::new(session_id);
        let transcript = Transcript::default();
        Self {
            metadata,
            history,
            transcript,
        }
    }

    /// 从会话 ID 创建会话。
    ///
    /// `session_id` 是会话 ID 字符串；返回值是会话或错误。
    pub fn from_id(session_id: &str) -> Result<Self, SessionError> {
        let id = SessionId::new(session_id).map_err(|error| SessionError::InvalidInput {
            reason: error.to_string(),
        })?;
        Ok(Self::new(id))
    }

    /// 添加消息到历史并更新 transcript。
    ///
    /// `event` 是历史事件；函数会同步更新元数据。
    pub fn push_event(&mut self, event: HistoryEvent) {
        self.history.push(event);
        self.metadata.message_count = self.history.message_count();
        self.metadata.touch();
        self.transcript = Transcript::from_history(&self.history);
    }

    /// 保存会话到存储。
    ///
    /// `storage` 是会话存储；函数会保存元数据、transcript 和历史。
    pub fn save(&self, storage: &SessionStorage) -> Result<(), SessionError> {
        storage.create_session(&self.metadata.session_id)?;
        storage.save_transcript(&self.metadata.session_id, &self.transcript)?;
        storage.save_history(&self.metadata.session_id, &self.history)?;
        Ok(())
    }

    /// 从存储加载会话。
    ///
    /// `storage` 是会话存储；`session_id` 是会话 ID。
    /// 返回值是加载后的会话。
    pub fn load(storage: &SessionStorage, session_id: &SessionId) -> Result<Self, SessionError> {
        let transcript = storage.load_transcript(session_id)?;
        let history = storage.load_history(session_id)?;
        let mut metadata = SessionMetadata::new(session_id.clone());
        metadata.message_count = history.message_count();
        Ok(Self {
            metadata,
            history,
            transcript,
        })
    }

    /// 获取会话 ID。
    pub fn session_id(&self) -> &SessionId {
        &self.metadata.session_id
    }

    /// 获取消息数量。
    pub fn message_count(&self) -> usize {
        self.metadata.message_count
    }

    /// 获取上下文消息。
    pub fn context_messages(&self) -> Vec<&poem_protocol::Message> {
        self.history.context_messages()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SessionStorage;
    use poem_protocol::{Message, MessageRole};

    fn temp_storage(prefix: &str) -> SessionStorage {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("{prefix}-{nonce}"));
        SessionStorage::new(root).unwrap()
    }

    /// 校验创建新会话。
    #[test]
    fn session_new() {
        let session = Session::new(SessionId::new("s-new").unwrap());
        assert_eq!(session.message_count(), 0);
        assert!(session.transcript.entries.is_empty());
    }

    /// 校验从 ID 创建会话。
    #[test]
    fn session_from_id() {
        let session = Session::from_id("s-from-id").unwrap();
        assert_eq!(session.session_id().as_str(), "s-from-id");
    }

    /// 校验推送事件更新元数据。
    #[test]
    fn session_push_event_updates_metadata() {
        let mut session = Session::new(SessionId::new("s-push").unwrap());
        session.push_event(HistoryEvent::Message(Message::text(
            MessageRole::User,
            "hello".to_string(),
        )));
        assert_eq!(session.message_count(), 1);
        assert!(!session.transcript.entries.is_empty());
    }

    /// 校验元数据消息数只统计协议消息，不统计 marker。
    #[test]
    fn session_message_count_ignores_non_message_events() {
        let mut session = Session::new(SessionId::new("s-count").unwrap());
        session.push_event(HistoryEvent::Message(Message::text(
            MessageRole::User,
            "hello".to_string(),
        )));
        session.push_event(HistoryEvent::Marker {
            label: "compact".to_string(),
        });
        session.push_event(HistoryEvent::Resumed {
            from: SessionId::new("s-count").unwrap(),
        });

        assert_eq!(session.message_count(), 1);
        assert_eq!(session.history.len(), 3);
    }

    /// 校验保存和加载会话。
    #[test]
    fn session_save_and_load() {
        let storage = temp_storage("poem-session-save-load");
        let mut session = Session::new(SessionId::new("s-save").unwrap());
        session.push_event(HistoryEvent::Message(Message::text(
            MessageRole::User,
            "你好".to_string(),
        )));
        session.save(&storage).unwrap();
        let loaded = Session::load(&storage, &SessionId::new("s-save").unwrap()).unwrap();
        assert_eq!(loaded.message_count(), 1);
        assert_eq!(loaded.history.len(), 1);
    }

    /// 校验上下文消息提取。
    #[test]
    fn session_context_messages() {
        let mut session = Session::new(SessionId::new("s-ctx").unwrap());
        session.push_event(HistoryEvent::Message(Message::text(
            MessageRole::User,
            "a".to_string(),
        )));
        session.push_event(HistoryEvent::Marker {
            label: "m".to_string(),
        });
        session.push_event(HistoryEvent::Message(Message::text(
            MessageRole::Assistant,
            "b".to_string(),
        )));
        let msgs = session.context_messages();
        assert_eq!(msgs.len(), 2);
    }
}
