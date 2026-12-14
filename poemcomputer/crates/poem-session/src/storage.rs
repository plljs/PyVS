//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：storage.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::history::SessionHistory;
use crate::jsonl_queue::JsonlWriteQueue;
use crate::private_storage::write_text as atomic_write_text;
use crate::session_manager::SessionMetadata;
use crate::{SessionError, SessionEventLog, Transcript, TranscriptEntry};
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// 会话存储 trait。
///
/// 该 trait 抽象 transcript 保存和读取，便于后续替换为旧版兼容格式。
pub trait SessionStore {
    /// 保存 transcript。
    ///
    /// `session_id` 是会话 ID；`transcript` 是待保存内容。
    fn save_transcript(
        &self,
        session_id: &SessionId,
        transcript: &Transcript,
    ) -> Result<PathBuf, SessionError>;

    /// 读取 transcript 文本。
    ///
    /// `session_id` 是会话 ID；返回值是原始持久化文本。
    fn load_transcript_text(&self, session_id: &SessionId) -> Result<String, SessionError>;
}

/// 投影文件（`transcript.poemai.txt`）与事件日志重放结果的对比状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionStatus {
    /// 投影文件不存在。
    Missing,
    /// 投影文件与日志重放结果逐字节一致。
    InSync,
    /// 投影文件存在但与日志不一致（损坏或滞后）。
    Diverged,
}

/// 文件会话存储。
///
/// 存储把 transcript 写入指定根目录下的 `.transcript` 文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSessionStore {
    /// 存储根目录。
    pub root: PathBuf,
}

impl FileSessionStore {
    /// 会话根目录（已应用存储迁移重定向）。保留期清理等同 crate 的模块需要它。
    pub(crate) fn effective_root(&self) -> PathBuf {
        poem_config::cache_migration::redirected_directory(&self.root)
            .unwrap_or_else(|_| self.root.clone())
    }
    /// 创建文件会话存储。
    ///
    /// `root` 是写入根目录；返回值不立即创建目录。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// 计算 transcript 路径。
    ///
    /// `session_id` 是会话 ID；返回值位于存储根目录内。
    pub fn transcript_path(&self, session_id: &SessionId) -> PathBuf {
        self.effective_root()
            .join(session_id.as_str())
            .join("transcript.poemai.txt")
    }

    pub fn event_log_path(&self, session_id: &SessionId) -> PathBuf {
        self.effective_root()
            .join(session_id.as_str())
            .join("events.v1.jsonl")
    }

    /// 列出存在 transcript 的会话 ID。
    ///
    /// 返回值按字典序排列；不存在根目录时返回空列表。
    /// 函数只读取 `root` 下一级目录，不递归扫描其它路径。
    pub fn list_sessions(&self) -> Result<Vec<String>, SessionError> {
        if !self.effective_root().exists() {
            return Ok(Vec::new());
        }
        let mut sessions = Vec::new();
        let entries = fs::read_dir(self.effective_root())
            .map_err(|error| SessionError::io(&t("session.readSessionDirFailed"), error))?;
        for entry in entries {
            let entry = entry
                .map_err(|error| SessionError::io(&t("session.readSessionEntryFailed"), error))?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            let Ok(session_id) = SessionId::new(name) else {
                continue;
            };
            if !crate::root_registry::is_deleted(session_id.as_str())
                && self.transcript_path(&session_id).is_file()
            {
                sessions.push(name.to_string());
            }
        }
        sessions.sort();
        Ok(sessions)
    }

    /// 计算 metadata 文件路径。
    pub fn metadata_path(&self, session_id: &SessionId) -> PathBuf {
        self.effective_root()
            .join(session_id.as_str())
            .join("metadata.json")
    }

    /// 加载会话元数据（created_at/updated_at/title 等）。
    ///
    /// metadata.json 不存在时返回错误；调用方应恢复历史消息/文件时间，不能使用当前时间。
    pub fn load_metadata(
        &self,
        session_id: &SessionId,
    ) -> Result<crate::SessionMetadata, SessionError> {
        let path = self.metadata_path(session_id);
        let content = crate::private_storage::read_to_string(&path).map_err(|error| {
            SessionError::io(t_with_params("session.readMetadataFailed", &[]), error)
        })?;
        serde_json::from_str(&content).map_err(|error| SessionError::InvalidInput {
            reason: t_with_params(
                "session.parseMetadataFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    /// Persist activity timestamps independently of transcript file write time.
    pub fn save_metadata(
        &self,
        session_id: &SessionId,
        metadata: &crate::SessionMetadata,
    ) -> Result<(), SessionError> {
        let content =
            serde_json::to_string_pretty(metadata).map_err(|error| SessionError::InvalidInput {
                reason: format!("serialize session metadata: {error}"),
            })?;
        atomic_write_text(&self.metadata_path(session_id), &content)
    }

    /// 加载并解析 transcript，优先支持 JSONL，随后兼容 canonical 文本格式。
    pub fn load_transcript(&self, session_id: &SessionId) -> Result<Transcript, SessionError> {
        crate::root_registry::require_active(session_id)?;
        if let Some(transcript) =
            SessionEventLog::new(self.event_log_path(session_id)).latest_transcript()?
        {
            return Ok(transcript);
        }
        let content = self.load_transcript_text(session_id)?;
        if let Ok(transcript) = Transcript::decode_jsonl(&content)
            && !transcript.entries.is_empty()
        {
            return Ok(transcript);
        }
        Transcript::decode_text(&content)
    }

    /// 会话收尾：状态事件过多时把「快照+增量」合并为一份完整快照。返回是否压缩。
    pub fn finalize_session(&self, session_id: &SessionId) -> Result<bool, SessionError> {
        crate::root_registry::require_active(session_id)?;
        let compacted = SessionEventLog::new(self.event_log_path(session_id)).finalize()?;
        // 增量 / 补丁保存不重写投影文本；收尾时对齐一次，保证直接读文件的工具看到最终内容。
        if matches!(
            self.projection_status(session_id),
            Ok(ProjectionStatus::Diverged)
        ) {
            self.rebuild_projection(session_id)?;
        }
        Ok(compacted)
    }

    /// 对比投影文件与事件日志重放结果。只读，不写盘；日志无效时返回错误。
    pub fn projection_status(
        &self,
        session_id: &SessionId,
    ) -> Result<ProjectionStatus, SessionError> {
        crate::root_registry::require_active(session_id)?;
        let transcript = SessionEventLog::new(self.event_log_path(session_id))
            .latest_transcript()?
            .ok_or_else(|| SessionError::InvalidInput {
                reason: format!(
                    "no canonical events available for session {}",
                    session_id.as_str()
                ),
            })?;
        self.compare_projection(session_id, &transcript.encode_text())
    }

    /// 投影与期望文本比较：先比长度，长度一致才读取字节逐一比较。
    fn compare_projection(
        &self,
        session_id: &SessionId,
        expected: &str,
    ) -> Result<ProjectionStatus, SessionError> {
        let path = self.transcript_path(session_id);
        if !path.is_file() {
            return Ok(ProjectionStatus::Missing);
        }
        let bytes = crate::private_storage::read_to_string(&path)
            .map_err(|error| SessionError::io("读取 transcript 投影失败", error))?
            .into_bytes();
        Ok(if bytes == expected.as_bytes() {
            ProjectionStatus::InSync
        } else {
            ProjectionStatus::Diverged
        })
    }

    pub fn rebuild_projection(&self, session_id: &SessionId) -> Result<PathBuf, SessionError> {
        let transcript = SessionEventLog::new(self.event_log_path(session_id))
            .latest_transcript()?
            .ok_or_else(|| SessionError::InvalidInput {
                reason: format!(
                    "no canonical events available for session {}",
                    session_id.as_str()
                ),
            })?;
        let path = self.transcript_path(session_id);
        atomic_write_text(&path, &transcript.encode_text())?;
        if let Some(root) = path.parent().and_then(|p| p.parent()) {
            if let Err(error) = crate::root_registry::register(root) {
                tracing::warn!(%error,"session saved but root discovery registration failed");
            }
        }
        Ok(path)
    }
}

impl SessionStore for FileSessionStore {
    /// 保存 transcript。
    fn save_transcript(
        &self,
        session_id: &SessionId,
        transcript: &Transcript,
    ) -> Result<PathBuf, SessionError> {
        crate::root_registry::require_active(session_id)?;
        let path = self.transcript_path(session_id);
        let event =
            SessionEventLog::new(self.event_log_path(session_id)).append_transcript(transcript)?;
        // 增量 / 补丁事件只写了一行小事件；投影只在完整快照（或文件缺失）时全量重写，
        // 会话收尾时 (`finalize_session`) 再对齐。读取侧 (`load_transcript_text`) 以事件
        // 日志为准，因此投影可以滞后。
        let incremental = event.kind == crate::event_log::TRANSCRIPT_DELTA_KIND
            || event.kind == crate::event_log::TRANSCRIPT_PATCH_KIND;
        if !incremental || !path.is_file() {
            atomic_write_text(&path, &transcript.encode_text())?;
        }
        if let Some(root) = path.parent().and_then(|p| p.parent()) {
            if let Err(error) = crate::root_registry::register(root) {
                tracing::warn!(%error,"session root registration failed");
            }
        }
        Ok(path)
    }

    /// 读取 transcript 文本。
    fn load_transcript_text(&self, session_id: &SessionId) -> Result<String, SessionError> {
        crate::root_registry::require_active(session_id)?;
        // 事件日志是唯一恢复来源；文本投影可能滞后于增量事件。
        if let Some(transcript) =
            SessionEventLog::new(self.event_log_path(session_id)).latest_transcript()?
        {
            // 增量 / 补丁保存不重写投影文件，读取热路径上对比它既昂贵又只会产生噪声告警；
            // 需要核对时用 `projection_status`。
            return Ok(transcript.encode_text());
        }
        let path = self.transcript_path(session_id);
        crate::private_storage::read_to_string(&path)
            .map_err(|error| SessionError::io(&t("session.readTranscriptFailed"), error))
    }
}

/// 刷新会话存储。
///
/// `store` 是会话存储；`session_id` 是会话 ID；`transcript` 是待保存内容。
/// 返回值是保存路径。
/// 该函数对齐 TS `flushSessionStorage`，确保 transcript 被持久化。
pub fn flush_session_storage(
    store: &impl SessionStore,
    session_id: &SessionId,
    transcript: &Transcript,
) -> Result<PathBuf, SessionError> {
    store.save_transcript(session_id, transcript)
}

/// 会话存储。
///
/// 提供完整的会话持久化功能，包括元数据、transcript 和历史的读写。
#[derive(Debug, Clone)]
pub struct SessionStorage {
    /// 存储根目录。
    base_dir: PathBuf,
    /// TS 风格的懒写 JSONL 追加队列，用于 transcript 条目。
    jsonl_queue: RefCell<JsonlWriteQueue>,
    queued_event_sessions: RefCell<BTreeSet<String>>,
}

impl SessionStorage {
    fn effective_base_dir(&self) -> PathBuf {
        poem_config::cache_migration::redirected_directory(&self.base_dir)
            .unwrap_or_else(|_| self.base_dir.clone())
    }
    /// 创建会话存储。
    ///
    /// `base_dir` 是存储根目录；返回值不立即创建目录。
    pub fn new(base_dir: PathBuf) -> Result<Self, SessionError> {
        Ok(Self {
            base_dir,
            jsonl_queue: RefCell::new(JsonlWriteQueue::new()),
            queued_event_sessions: RefCell::new(BTreeSet::new()),
        })
    }

    /// 创建新会话。
    ///
    /// `session_id` 是会话 ID；返回值是会话元数据。
    /// 函数会创建会话目录和元数据文件。
    pub fn create_session(&self, session_id: &SessionId) -> Result<SessionMetadata, SessionError> {
        let session_dir = self.session_dir(session_id);
        fs::create_dir_all(&session_dir)
            .map_err(|error| SessionError::io(&t("session.createSessionDirFailed"), error))?;
        let metadata = SessionMetadata::new(session_id.clone());
        self.save_metadata(session_id, &metadata)?;
        Ok(metadata)
    }

    /// 保存 transcript。
    ///
    /// `session_id` 是会话 ID；`transcript` 是待保存内容。
    /// 使用 JSONL 格式持久化。
    pub fn save_transcript(
        &self,
        session_id: &SessionId,
        transcript: &Transcript,
    ) -> Result<(), SessionError> {
        crate::root_registry::require_active(session_id)?;
        let path = self.transcript_path(session_id);
        SessionEventLog::new(self.event_log_path(session_id)).append_transcript(transcript)?;
        // SessionStorage 的 JSONL 队列 (enqueue_transcript_entry/flush_queued_jsonl) 把投影文件当作
        // 追加基底并据此回写事件，因此这里必须保持投影始终最新，不能降频。
        atomic_write_text(&path, &transcript.encode_jsonl())?;
        Ok(())
    }

    /// 将单条 transcript 条目加入追加式 JSONL 持久化队列。
    ///
    /// 该方法对应 TS 的 `enqueueWrite(filePath, entry)`：条目在调用
    /// `flush_queued_jsonl` 之前不会写入磁盘。
    pub fn enqueue_transcript_entry(
        &self,
        session_id: &SessionId,
        entry: &TranscriptEntry,
    ) -> Result<(), SessionError> {
        let path = self.transcript_path(session_id);
        self.jsonl_queue.borrow_mut().enqueue_value(path, entry)?;
        self.queued_event_sessions
            .borrow_mut()
            .insert(session_id.as_str().to_string());
        Ok(())
    }

    /// 将内存中 transcript 的所有条目加入追加式 JSONL 队列。
    pub fn enqueue_transcript(
        &self,
        session_id: &SessionId,
        transcript: &Transcript,
    ) -> Result<(), SessionError> {
        for entry in &transcript.entries {
            self.enqueue_transcript_entry(session_id, entry)?;
        }
        Ok(())
    }

    /// 刷新队列中的 JSONL 写入。
    ///
    /// 顺序：先把排队条目提交到 canonical 事件日志，再改写投影文件。读取优先走事件日志，
    /// 因此崩溃只会留下过期的投影（可由 `rebuild_projection` / `finalize_session` 修复），
    /// 不会丢失已排队的条目。某个会话失败时，本次及之后尚未处理的会话会重新排队。
    pub fn flush_queued_jsonl(&self) -> Result<(), SessionError> {
        let sessions: Vec<String> = std::mem::take(&mut *self.queued_event_sessions.borrow_mut())
            .into_iter()
            .collect();
        for (index, session) in sessions.iter().enumerate() {
            let result = SessionId::new(session.clone())
                .map_err(|error| SessionError::InvalidInput {
                    reason: error.to_string(),
                })
                .and_then(|session_id| self.flush_session_jsonl(&session_id));
            if let Err(error) = result {
                self.queued_event_sessions
                    .borrow_mut()
                    .extend(sessions[index..].iter().cloned());
                return Err(error);
            }
        }
        Ok(())
    }

    /// 刷新单个会话的排队条目：先提交事件日志，再改写投影。
    fn flush_session_jsonl(&self, session_id: &SessionId) -> Result<(), SessionError> {
        let path = self.transcript_path(session_id);
        let lines = self.jsonl_queue.borrow_mut().take_pending(&path);
        if lines.is_empty() {
            return Ok(());
        }
        let transcript = match self.commit_queued_lines_to_log(session_id, &lines) {
            Ok(transcript) => transcript,
            Err(error) => {
                // 日志未提交，条目仍是待写状态，放回队列以便下次重试。
                self.jsonl_queue.borrow_mut().restore_front(&path, lines);
                return Err(error);
            }
        };
        // 日志已提交：投影失败只会留下过期投影，不能再把条目放回队列（否则会重复写入日志）。
        atomic_write_text(&path, &transcript.encode_jsonl())?;
        Ok(())
    }

    /// 把排队的条目追加到会话的 canonical 事件日志，返回提交后的完整 transcript。
    fn commit_queued_lines_to_log(
        &self,
        session_id: &SessionId,
        lines: &[String],
    ) -> Result<Transcript, SessionError> {
        let log = SessionEventLog::new(self.event_log_path(session_id));
        let mut transcript = match log.latest_transcript()? {
            Some(transcript) => transcript,
            None if self.transcript_path(session_id).exists() => {
                self.load_projection_transcript(session_id)?
            }
            None => Transcript::default(),
        };
        for line in lines {
            let entry: TranscriptEntry =
                serde_json::from_str(line).map_err(|error| SessionError::InvalidInput {
                    reason: error.to_string(),
                })?;
            transcript.entries.push(entry);
        }
        log.append_transcript(&transcript)?;
        Ok(transcript)
    }

    /// 等待刷新的 JSONL 条目数量。
    pub fn pending_jsonl_entries(&self) -> usize {
        self.jsonl_queue.borrow().pending_len()
    }

    /// 加载 transcript。
    ///
    /// `session_id` 是会话 ID；返回值是解析后的 transcript。
    /// 优先尝试 JSONL 格式，失败后回退到文本格式。
    pub fn load_transcript(&self, session_id: &SessionId) -> Result<Transcript, SessionError> {
        crate::root_registry::require_active(session_id)?;
        if let Some(transcript) =
            SessionEventLog::new(self.event_log_path(session_id)).latest_transcript()?
        {
            return Ok(transcript);
        }
        self.load_projection_transcript(session_id)
    }

    pub fn rebuild_projection(&self, session_id: &SessionId) -> Result<PathBuf, SessionError> {
        let transcript = SessionEventLog::new(self.event_log_path(session_id))
            .latest_transcript()?
            .ok_or_else(|| SessionError::InvalidInput {
                reason: format!(
                    "no canonical events available for session {}",
                    session_id.as_str()
                ),
            })?;
        let path = self.transcript_path(session_id);
        atomic_write_text(&path, &transcript.encode_jsonl())?;
        Ok(path)
    }

    fn load_projection_transcript(
        &self,
        session_id: &SessionId,
    ) -> Result<Transcript, SessionError> {
        let path = self.transcript_path(session_id);
        let content = crate::private_storage::read_to_string(&path)
            .map_err(|error| SessionError::io("读取 transcript 失败", error))?;
        // 优先尝试 JSONL 格式
        if let Ok(transcript) = Transcript::decode_jsonl(&content)
            && !transcript.entries.is_empty()
        {
            return Ok(transcript);
        }
        // 回退到文本格式
        Transcript::decode_text(&content)
    }

    /// 列出所有会话。
    ///
    /// 返回值是会话元数据列表，按创建时间排序。
    /// 同时兼容旧 TS `bin/data/sessions/<pid>.json` 平铺元数据文件。
    pub fn list_sessions(&self) -> Result<Vec<SessionMetadata>, SessionError> {
        if !self.effective_base_dir().exists() {
            return Ok(Vec::new());
        }
        let mut sessions = Vec::new();
        let entries = fs::read_dir(self.effective_base_dir())
            .map_err(|error| SessionError::io(&t("session.readSessionDirFailed"), error))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| SessionError::io(&t("session.readDirEntryFailed"), error))?;
            let path = entry.path();
            if path.is_dir() {
                let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
                    continue;
                };
                let session_id = match SessionId::new(name) {
                    Ok(id) => id,
                    Err(_) => continue,
                };
                if crate::root_registry::is_deleted(session_id.as_str()) {
                    continue;
                }
                if let Ok(metadata) = self.load_metadata(&session_id) {
                    sessions.push(metadata);
                }
            } else if is_json_file(&path)
                && let Ok(metadata) = Self::load_legacy_flat_metadata_file(&path)
            {
                if !crate::root_registry::is_deleted(metadata.session_id.as_str()) {
                    sessions.push(metadata);
                }
            }
        }
        sessions.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(sessions)
    }

    /// 删除会话。
    ///
    /// `session_id` 是会话 ID；函数隔离保留原目录并写入共享逻辑删除标记。
    pub fn delete_session(&self, session_id: &SessionId) -> Result<(), SessionError> {
        if crate::root_registry::is_deleted(session_id.as_str()) {
            return Ok(());
        }
        let session_dir = self.session_dir(session_id);
        let backup = session_dir.parent().unwrap().join(".deleted").join(format!(
            "{}-{}",
            session_id.as_str(),
            uuid::Uuid::new_v4()
        ));
        if session_dir.exists() {
            fs::create_dir_all(backup.parent().unwrap())
                .map_err(|error| SessionError::io("create session recovery directory", error))?;
            fs::rename(&session_dir, &backup)
                .map_err(|error| SessionError::io("quarantine session", error))?;
        }
        if let Err(reason) = crate::root_registry::mark_deleted(session_id.as_str()) {
            if backup.exists() {
                fs::rename(&backup, &session_dir).map_err(|error| {
                    SessionError::io("restore failed deletion; backup retained", error)
                })?;
            }
            return Err(SessionError::InvalidInput { reason });
        }
        Ok(())
    }

    /// 保存历史。
    ///
    /// `session_id` 是会话 ID；`history` 是待保存历史。
    pub fn save_history(
        &self,
        session_id: &SessionId,
        history: &SessionHistory,
    ) -> Result<(), SessionError> {
        let path = self.history_path(session_id);
        let json =
            serde_json::to_string_pretty(history).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.serializeHistoryFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        atomic_write_text(&path, &json)?;
        Ok(())
    }

    /// 加载历史。
    ///
    /// `session_id` 是会话 ID；返回值是解析后的历史。
    pub fn load_history(&self, session_id: &SessionId) -> Result<SessionHistory, SessionError> {
        let path = self.history_path(session_id);
        let content = crate::private_storage::read_to_string(&path).map_err(|error| {
            SessionError::io(t_with_params("session.readHistoryFailed", &[]), error)
        })?;
        serde_json::from_str(&content).map_err(|error| SessionError::InvalidInput {
            reason: t_with_params(
                "session.parseHistoryFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    /// 获取会话目录路径。
    pub fn session_dir(&self, session_id: &SessionId) -> PathBuf {
        self.effective_base_dir().join(session_id.as_str())
    }

    /// 获取 transcript 文件路径。
    pub fn transcript_path(&self, session_id: &SessionId) -> PathBuf {
        self.session_dir(session_id).join("transcript.jsonl")
    }

    pub fn event_log_path(&self, session_id: &SessionId) -> PathBuf {
        self.session_dir(session_id).join("events.v1.jsonl")
    }

    /// 获取历史文件路径。
    pub fn history_path(&self, session_id: &SessionId) -> PathBuf {
        self.session_dir(session_id).join("history.json")
    }

    /// 获取元数据文件路径。
    pub fn metadata_path(&self, session_id: &SessionId) -> PathBuf {
        self.session_dir(session_id).join("metadata.json")
    }

    /// 保存元数据。
    pub fn save_metadata(
        &self,
        session_id: &SessionId,
        metadata: &SessionMetadata,
    ) -> Result<(), SessionError> {
        let path = self.metadata_path(session_id);
        let json =
            serde_json::to_string_pretty(metadata).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.serializeMetadataFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        atomic_write_text(&path, &json)?;
        Ok(())
    }

    /// 加载元数据。
    pub fn load_metadata(&self, session_id: &SessionId) -> Result<SessionMetadata, SessionError> {
        let path = self.metadata_path(session_id);
        let content = crate::private_storage::read_to_string(&path).map_err(|error| {
            SessionError::io(t_with_params("session.readMetadataFailed", &[]), error)
        })?;
        serde_json::from_str(&content).map_err(|error| SessionError::InvalidInput {
            reason: t_with_params(
                "session.parseMetadataFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    /// 加载旧 TS `bin/data/sessions/<pid>.json` 平铺元数据文件。
    pub fn load_legacy_flat_metadata_file(path: &Path) -> Result<SessionMetadata, SessionError> {
        let content = crate::private_storage::read_to_string(path).map_err(|error| {
            SessionError::io(
                t_with_params("session.readLegacySessionMetadataFailed", &[]),
                error,
            )
        })?;
        serde_json::from_str(&content).map_err(|error| SessionError::InvalidInput {
            reason: t_with_params(
                "session.parseLegacySessionMetadataFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    /// 从旧 TS `bin/data/sessions` 目录按 `sessionId` 查找平铺元数据文件。
    pub fn load_legacy_flat_metadata(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionMetadata, SessionError> {
        if !self.effective_base_dir().exists() {
            return Err(SessionError::InvalidInput {
                reason: t_with_params(
                    "session.legacySessionDirNotFound",
                    &[("path", &self.base_dir.display().to_string())],
                ),
            });
        }

        for entry in fs::read_dir(self.effective_base_dir()).map_err(|error| {
            SessionError::io(
                t_with_params("session.readLegacySessionDirFailed", &[]),
                error,
            )
        })? {
            let entry = entry.map_err(|error| {
                SessionError::io(&t("session.readLegacySessionEntryFailed"), error)
            })?;
            let path = entry.path();
            if !is_json_file(&path) {
                continue;
            }
            let content = crate::private_storage::read_to_string(&path).map_err(|error| {
                SessionError::io(
                    t_with_params("session.readLegacySessionMetadataFailed", &[]),
                    error,
                )
            })?;
            let value: Value =
                serde_json::from_str(&content).map_err(|error| SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.parseLegacySessionMetadataFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
            if value
                .get("sessionId")
                .and_then(Value::as_str)
                .is_some_and(|value| value == session_id.as_str())
            {
                return serde_json::from_value(value).map_err(|error| SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.parseLegacySessionMetadataFailed",
                        &[("error", &error.to_string())],
                    ),
                });
            }
        }

        Err(SessionError::InvalidInput {
            reason: t_with_params(
                "session.legacySessionMetadataNotFound",
                &[("sessionId", session_id.as_str())],
            ),
        })
    }
}

fn is_json_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

#[cfg(test)]
mod tests {
    use super::{FileSessionStore, ProjectionStatus, SessionStorage, SessionStore};
    use crate::{HistoryEvent, SessionHistory, Transcript, TranscriptEntry};
    use poem_protocol::{ContentBlock, Message, MessageRole, SessionId};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }

    /// 校验 transcript 可保存并读取。
    #[test]
    fn saves_and_loads_transcript() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-session-test-{nonce}"));
        let session_id = SessionId::new("session-test").unwrap();
        let mut history = SessionHistory::new(session_id.clone());
        history.push(HistoryEvent::Message(Message::new(
            MessageRole::User,
            vec![ContentBlock::Text {
                text: "你好".to_string(),
            }],
        )));
        let transcript = Transcript::from_history(&history);
        let store = FileSessionStore::new(root);
        let path = store.save_transcript(&session_id, &transcript).unwrap();
        assert!(path.exists());
        assert!(
            store
                .load_transcript_text(&session_id)
                .unwrap()
                .contains("你好")
        );
        assert!(store.event_log_path(&session_id).is_file());
        assert_eq!(store.load_transcript(&session_id).unwrap(), transcript);
    }

    #[test]
    fn finalize_session_compacts_log_without_changing_loaded_transcript() {
        let root = temp_root("poem-session-finalize");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-finalize").unwrap();
        let entries = |len: usize| Transcript {
            entries: (0..len)
                .map(|i| TranscriptEntry {
                    kind: "message".to_string(),
                    text: format!("entry-{i}"),
                })
                .collect(),
        };
        for len in 1..=(crate::event_log::FINALIZE_MIN_STATE_EVENTS + 2) {
            store.save_transcript(&session_id, &entries(len)).unwrap();
        }
        let before = store.load_transcript(&session_id).unwrap();

        assert!(store.finalize_session(&session_id).unwrap());

        assert_eq!(store.load_transcript(&session_id).unwrap(), before);
        let events = crate::SessionEventLog::new(store.event_log_path(&session_id))
            .load_verified()
            .unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "transcript_saved")
                .count(),
            1
        );
        assert!(events.iter().all(|event| event.kind != "transcript_delta"));

        // 收尾后再追加仍正确。
        let next = entries(crate::event_log::FINALIZE_MIN_STATE_EVENTS + 3);
        store.save_transcript(&session_id, &next).unwrap();
        assert_eq!(store.load_transcript(&session_id).unwrap(), next);
    }

    #[test]
    fn canonical_event_log_restores_when_projection_is_missing() {
        let root = temp_root("poem-session-event-recovery");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-event-recovery").unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:recover".to_string(),
            }],
        };
        store.save_transcript(&session_id, &transcript).unwrap();
        std::fs::remove_file(store.transcript_path(&session_id)).unwrap();
        assert_eq!(store.load_transcript(&session_id).unwrap(), transcript);
    }

    #[test]
    fn corrupted_event_log_fails_closed_even_with_projection() {
        let root = temp_root("poem-session-event-corrupt");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-event-corrupt").unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:original".to_string(),
            }],
        };
        store.save_transcript(&session_id, &transcript).unwrap();
        let event_path = store.event_log_path(&session_id);
        let content = crate::private_storage::read_to_string(&event_path)
            .unwrap()
            .replace("assistant:original", "assistant:tampered");
        std::fs::write(event_path, content).unwrap();
        assert!(store.load_transcript(&session_id).is_err());
    }

    #[test]
    fn file_store_rebuild_projection_does_not_append_event() {
        let root = temp_root("poem-session-rebuild-projection");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-rebuild-projection").unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:canonical".to_string(),
            }],
        };
        store.save_transcript(&session_id, &transcript).unwrap();
        let event_path = store.event_log_path(&session_id);
        let event_log_before = std::fs::read(&event_path).unwrap();
        std::fs::remove_file(store.transcript_path(&session_id)).unwrap();

        let rebuilt = store.rebuild_projection(&session_id).unwrap();

        assert!(rebuilt.is_file());
        assert_eq!(store.load_transcript(&session_id).unwrap(), transcript);
        assert_eq!(std::fs::read(event_path).unwrap(), event_log_before);
    }

    #[test]
    fn truncated_projection_recovers_from_canonical_event() {
        let root = temp_root("poem-session-truncated-projection");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-truncated-projection").unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:complete".to_string(),
            }],
        };
        store.save_transcript(&session_id, &transcript).unwrap();
        std::fs::write(store.transcript_path(&session_id), "message\tassistant:").unwrap();

        assert_eq!(store.load_transcript(&session_id).unwrap(), transcript);
    }

    fn single_entry_transcript(text: &str) -> Transcript {
        Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: text.to_string(),
            }],
        }
    }

    #[test]
    fn corrupted_projection_with_valid_event_log_reads_log_and_reports_diverged() {
        let root = temp_root("poem-session-projection-diverged");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-projection-diverged").unwrap();
        let transcript = single_entry_transcript("assistant:from-log");
        store.save_transcript(&session_id, &transcript).unwrap();
        std::fs::write(store.transcript_path(&session_id), "invalid transcript").unwrap();

        assert_eq!(
            store.projection_status(&session_id).unwrap(),
            ProjectionStatus::Diverged
        );
        assert_eq!(
            store.load_transcript_text(&session_id).unwrap(),
            transcript.encode_text()
        );
        assert_eq!(store.load_transcript(&session_id).unwrap(), transcript);
    }

    #[test]
    fn missing_projection_with_valid_event_log_reads_successfully() {
        let root = temp_root("poem-session-projection-missing");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-projection-missing").unwrap();
        let transcript = single_entry_transcript("assistant:no-projection");
        store.save_transcript(&session_id, &transcript).unwrap();
        std::fs::remove_file(store.transcript_path(&session_id)).unwrap();

        assert_eq!(
            store.projection_status(&session_id).unwrap(),
            ProjectionStatus::Missing
        );
        assert_eq!(
            store.load_transcript_text(&session_id).unwrap(),
            transcript.encode_text()
        );
        assert_eq!(store.load_transcript(&session_id).unwrap(), transcript);
    }

    #[test]
    fn matching_projection_reports_in_sync() {
        let root = temp_root("poem-session-projection-in-sync");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-projection-in-sync").unwrap();
        let transcript = single_entry_transcript("assistant:in-sync");
        store.save_transcript(&session_id, &transcript).unwrap();

        assert_eq!(
            store.projection_status(&session_id).unwrap(),
            ProjectionStatus::InSync
        );
        assert_eq!(
            store.load_transcript_text(&session_id).unwrap(),
            transcript.encode_text()
        );
    }

    #[test]
    fn malformed_event_tail_fails_closed() {
        let root = temp_root("poem-session-malformed-tail");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-malformed-tail").unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:original".to_string(),
            }],
        };
        store.save_transcript(&session_id, &transcript).unwrap();
        let event_path = store.event_log_path(&session_id);
        let mut event_log = crate::private_storage::read_to_string(&event_path).unwrap();
        event_log.push_str("{\"schema_version\":1");
        std::fs::write(event_path, event_log).unwrap();

        assert!(store.load_transcript(&session_id).is_err());
    }

    #[test]
    fn repeated_projection_rebuild_preserves_event_log() {
        let root = temp_root("poem-session-repeated-rebuild");
        let store = FileSessionStore::new(root);
        let session_id = SessionId::new("session-repeated-rebuild").unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:stable".to_string(),
            }],
        };
        store.save_transcript(&session_id, &transcript).unwrap();
        let event_path = store.event_log_path(&session_id);
        let event_log_before = std::fs::read(&event_path).unwrap();

        for _ in 0..3 {
            std::fs::remove_file(store.transcript_path(&session_id)).unwrap();
            store.rebuild_projection(&session_id).unwrap();
            assert_eq!(store.load_transcript(&session_id).unwrap(), transcript);
        }

        assert_eq!(std::fs::read(event_path).unwrap(), event_log_before);
    }

    /// 校验文件会话存储可以列出已有 transcript。
    #[test]
    fn lists_sessions_with_transcripts() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-session-list-{nonce}"));
        let store = FileSessionStore::new(root);
        let first = SessionId::new("session-a").unwrap();
        let second = SessionId::new("session-b").unwrap();
        let transcript = Transcript {
            entries: vec![crate::TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:ok".to_string(),
            }],
        };
        store.save_transcript(&second, &transcript).unwrap();
        store.save_transcript(&first, &transcript).unwrap();
        assert_eq!(
            store.list_sessions().unwrap(),
            vec!["session-a", "session-b"]
        );
    }

    /// 校验 SessionStorage 创建和加载会话。
    #[test]
    fn session_storage_create_and_load() {
        let root = temp_root("poem-storage-create");
        let storage = SessionStorage::new(root).unwrap();
        let session_id = SessionId::new("s-create").unwrap();
        let metadata = storage.create_session(&session_id).unwrap();
        assert_eq!(metadata.session_id, session_id);
        assert_eq!(metadata.message_count, 0);
    }

    /// 校验 SessionStorage 保存和加载 transcript。
    #[test]
    fn session_storage_save_load_transcript() {
        let root = temp_root("poem-storage-transcript");
        let storage = SessionStorage::new(root).unwrap();
        let session_id = SessionId::new("s-transcript").unwrap();
        storage.create_session(&session_id).unwrap();
        let transcript = Transcript {
            entries: vec![TranscriptEntry {
                kind: "message".to_string(),
                text: "assistant:你好".to_string(),
            }],
        };
        storage.save_transcript(&session_id, &transcript).unwrap();
        let loaded = storage.load_transcript(&session_id).unwrap();
        assert_eq!(loaded, transcript);
    }

    #[test]
    fn session_storage_queues_transcript_jsonl_until_flush_like_ts() {
        let root = temp_root("poem-storage-transcript-queue");
        let storage = SessionStorage::new(root).unwrap();
        let first = SessionId::new("s-queue-first").unwrap();
        let second = SessionId::new("s-queue-second").unwrap();
        let first_entry = TranscriptEntry {
            kind: "message".to_string(),
            text: "user:first".to_string(),
        };
        let second_entry = TranscriptEntry {
            kind: "message".to_string(),
            text: "assistant:second".to_string(),
        };

        storage
            .enqueue_transcript_entry(&first, &first_entry)
            .unwrap();
        storage
            .enqueue_transcript_entry(&second, &second_entry)
            .unwrap();
        storage
            .enqueue_transcript_entry(
                &first,
                &TranscriptEntry {
                    kind: "usage".to_string(),
                    text: "input=1;output=2".to_string(),
                },
            )
            .unwrap();

        assert_eq!(storage.pending_jsonl_entries(), 3);
        assert!(!storage.transcript_path(&first).exists());
        storage.flush_queued_jsonl().unwrap();

        let first_loaded = storage.load_transcript(&first).unwrap();
        let second_loaded = storage.load_transcript(&second).unwrap();
        assert_eq!(
            first_loaded.entries,
            vec![
                first_entry,
                TranscriptEntry {
                    kind: "usage".to_string(),
                    text: "input=1;output=2".to_string(),
                },
            ]
        );
        assert_eq!(second_loaded.entries, vec![second_entry]);
        assert_eq!(storage.pending_jsonl_entries(), 0);
        assert!(storage.event_log_path(&first).is_file());
        assert!(storage.event_log_path(&second).is_file());
    }

    /// 模拟「日志已写、投影写入失败」的崩溃窗口：条目必须已经在事件日志里，
    /// 且恢复后重放不会重复写入。
    #[test]
    fn flush_commits_log_before_projection_and_does_not_duplicate_on_retry() {
        let root = temp_root("poem-storage-flush-order");
        let storage = SessionStorage::new(root).unwrap();
        let session_id = SessionId::new("s-flush-order").unwrap();
        storage.create_session(&session_id).unwrap();
        // 基线：先通过正常保存建立事件日志与投影（日志是读取的唯一依据）。
        let first = TranscriptEntry {
            kind: "message".to_string(),
            text: "user:baseline".to_string(),
        };
        storage
            .save_transcript(
                &session_id,
                &Transcript {
                    entries: vec![first.clone()],
                },
            )
            .unwrap();

        let entry = TranscriptEntry {
            kind: "message".to_string(),
            text: "user:must-survive".to_string(),
        };
        storage
            .enqueue_transcript_entry(&session_id, &entry)
            .unwrap();

        // 让投影写入失败：把 transcript.jsonl 占成目录（日志仍可读，基底取自日志）。
        let projection = storage.transcript_path(&session_id);
        std::fs::remove_file(&projection).unwrap();
        std::fs::create_dir_all(&projection).unwrap();
        assert!(storage.flush_queued_jsonl().is_err());

        // 日志是 canonical：崩溃窗口内，排队条目必须已经在事件日志里。
        let logged = crate::SessionEventLog::new(storage.event_log_path(&session_id))
            .latest_transcript()
            .unwrap()
            .expect("event log must exist");
        assert_eq!(logged.entries, vec![first.clone(), entry.clone()]);
        // 日志提交成功后，条目不应被放回队列（否则下次会重复写入日志）。
        assert_eq!(storage.pending_jsonl_entries(), 0);

        // 投影恢复后，重建投影与日志一致，且再次刷新不产生重复条目。
        std::fs::remove_dir(&projection).unwrap();
        storage.rebuild_projection(&session_id).unwrap();
        storage.flush_queued_jsonl().unwrap();
        let loaded = storage.load_transcript(&session_id).unwrap();
        assert_eq!(loaded.entries, vec![first, entry]);
        assert_eq!(
            crate::SessionEventLog::new(storage.event_log_path(&session_id))
                .latest_transcript()
                .unwrap()
                .unwrap()
                .entries
                .len(),
            2
        );
    }

    /// 校验 SessionStorage 列出会话。
    #[test]
    fn session_storage_list_sessions() {
        let root = temp_root("poem-storage-list");
        let storage = SessionStorage::new(root).unwrap();
        storage
            .create_session(&SessionId::new("s-list-1").unwrap())
            .unwrap();
        storage
            .create_session(&SessionId::new("s-list-2").unwrap())
            .unwrap();
        let sessions = storage.list_sessions().unwrap();
        assert_eq!(sessions.len(), 2);
    }

    /// 校验 SessionStorage 删除会话。
    #[test]
    fn session_storage_delete_session() {
        let root = temp_root("poem-storage-delete");
        let storage = SessionStorage::new(root).unwrap();
        let session_id = SessionId::new("s-delete").unwrap();
        storage.create_session(&session_id).unwrap();
        assert_eq!(storage.list_sessions().unwrap().len(), 1);
        storage.delete_session(&session_id).unwrap();
        assert_eq!(storage.list_sessions().unwrap().len(), 0);
    }

    /// 校验 SessionStorage 保存和加载历史。
    #[test]
    fn session_storage_save_load_history() {
        let root = temp_root("poem-storage-history");
        let storage = SessionStorage::new(root).unwrap();
        let session_id = SessionId::new("s-history").unwrap();
        storage.create_session(&session_id).unwrap();
        let mut history = SessionHistory::new(session_id.clone());
        history.push(HistoryEvent::Message(Message::text(
            MessageRole::User,
            "hello".to_string(),
        )));
        storage.save_history(&session_id, &history).unwrap();
        let loaded = storage.load_history(&session_id).unwrap();
        assert_eq!(loaded.session_id, session_id);
        assert_eq!(loaded.len(), 1);
    }

    /// 校验 SessionStorage 处理损坏的元数据文件。
    #[test]
    fn session_storage_handles_corrupted_metadata() {
        let root = temp_root("poem-storage-corrupt");
        let storage = SessionStorage::new(root.clone()).unwrap();
        let session_id = SessionId::new("s-corrupt").unwrap();
        let session_dir = root.join(session_id.as_str());
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(session_dir.join("metadata.json"), "not json").unwrap();
        assert!(storage.load_metadata(&session_id).is_err());
    }

    /// 校验 SessionStorage 处理不存在的会话。
    #[test]
    fn session_storage_handles_missing_session() {
        let root = temp_root("poem-storage-missing");
        let storage = SessionStorage::new(root).unwrap();
        let session_id = SessionId::new("s-missing").unwrap();
        assert!(storage.load_transcript(&session_id).is_err());
        assert!(storage.load_history(&session_id).is_err());
    }

    #[test]
    fn session_storage_lists_legacy_flat_pid_metadata_files() {
        let root = temp_root("poem-storage-legacy-flat");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("3952.json"),
            r#"{"pid":3952,"sessionId":"5a34d132-d2c5-4981-8f73-ebd24fed95b4","cwd":"D:\\Desktop\\PoemAI\\PoemAI\\dist","startedAt":1777200708182,"kind":"interactive","entrypoint":"cli"}"#,
        )
        .unwrap();
        let storage = SessionStorage::new(root).unwrap();

        let sessions = storage.list_sessions().unwrap();

        assert_eq!(sessions.len(), 1);
        assert_eq!(
            sessions[0].session_id.as_str(),
            "5a34d132-d2c5-4981-8f73-ebd24fed95b4"
        );
        assert_eq!(sessions[0].legacy_pid, Some(3952));
        assert_eq!(
            sessions[0].legacy_cwd.as_deref(),
            Some(Path::new("D:\\Desktop\\PoemAI\\PoemAI\\dist"))
        );
        assert_eq!(
            sessions[0]
                .legacy_started_at
                .as_ref()
                .and_then(|value| value.as_u64()),
            Some(1777200708182)
        );
        assert_eq!(sessions[0].created_at, 1777200708);
        assert_eq!(sessions[0].legacy_kind.as_deref(), Some("interactive"));
        assert_eq!(sessions[0].legacy_entrypoint.as_deref(), Some("cli"));
    }

    #[test]
    fn session_storage_loads_legacy_flat_metadata_by_session_id() {
        let root = temp_root("poem-storage-legacy-by-id");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("9999.json"),
            r#"{"pid":9999,"sessionId":"legacy-by-id","cwd":"D:/repo","startedAt":"2026-06-05T00:00:00.000Z","kind":"interactive","entrypoint":"cli","unknown":true}"#,
        )
        .unwrap();
        let storage = SessionStorage::new(root).unwrap();

        let metadata = storage
            .load_legacy_flat_metadata(&SessionId::new("legacy-by-id").unwrap())
            .unwrap();

        assert_eq!(metadata.legacy_pid, Some(9999));
        assert_eq!(
            metadata
                .legacy_started_at
                .as_ref()
                .and_then(|value| value.as_str()),
            Some("2026-06-05T00:00:00.000Z")
        );
        assert_eq!(
            metadata
                .legacy_extra
                .get("unknown")
                .and_then(|value| value.as_bool()),
            Some(true)
        );
    }
}
