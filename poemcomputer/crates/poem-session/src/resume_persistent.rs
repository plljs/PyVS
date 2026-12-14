//! ResumeIndex 持久化扩展。
//!
//! 扩展 ResumeIndex 支持磁盘持久化。
//! 对齐 TS 的会话恢复索引存储逻辑。
//!
//! # 功能
//! - 索引保存到磁盘
//! - 从磁盘加载索引
//! - 索引完整性校验
//! - 自动清理过期会话

use poem_protocol::SessionId;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tracing::{info, warn};

/// 恢复指针（扩展版）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumePointerExt {
    /// 会话 ID。
    pub session_id: SessionId,
    /// Transcript 文件路径。
    pub transcript_path: PathBuf,
    /// 创建时间戳。
    pub created_at: u64,
    /// 最后访问时间戳。
    pub last_accessed: u64,
    /// 会话摘要（可选）。
    pub summary: Option<String>,
}

impl ResumePointerExt {
    /// 创建新的恢复指针。
    pub fn new(session_id: SessionId, transcript_path: PathBuf) -> Self {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs();

        Self {
            session_id,
            transcript_path,
            created_at: now,
            last_accessed: now,
            summary: None,
        }
    }

    /// 添加摘要。
    pub fn with_summary(mut self, summary: String) -> Self {
        self.summary = Some(summary);
        self
    }

    /// 更新访问时间。
    pub fn touch(&mut self) {
        self.last_accessed = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs();
    }

    /// 检查是否过期。
    pub fn is_expired(&self, max_age: Duration) -> bool {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs();

        Duration::from_secs(now.saturating_sub(self.last_accessed)) > max_age
    }
}

/// 恢复索引（持久化版）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistentResumeIndex {
    /// 可恢复会话列表。
    pub sessions: Vec<ResumePointerExt>,
    /// 索引版本。
    pub version: u32,
    /// 索引创建时间。
    pub created_at: u64,
}

impl PersistentResumeIndex {
    /// 创建新的持久化索引。
    pub fn new() -> Self {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs();

        Self {
            sessions: Vec::new(),
            version: 1,
            created_at: now,
        }
    }

    /// 记录可恢复会话。
    pub fn remember(&mut self, pointer: ResumePointerExt) {
        // 移除同 ID 的旧记录
        self.sessions
            .retain(|item| item.session_id != pointer.session_id);
        // 添加新记录
        self.sessions.push(pointer);
        // 按最后访问时间排序（最新的在前）
        self.sessions
            .sort_by(|a, b| b.last_accessed.cmp(&a.last_accessed));
    }

    /// 查找可恢复会话。
    pub fn find(&self, session_id: &SessionId) -> Option<&ResumePointerExt> {
        self.sessions
            .iter()
            .find(|item| &item.session_id == session_id)
    }

    /// 查找并更新访问时间。
    pub fn find_and_touch(&mut self, session_id: &SessionId) -> Option<&ResumePointerExt> {
        let position = self
            .sessions
            .iter()
            .position(|item| &item.session_id == session_id)?;
        self.sessions[position].touch();
        self.sessions
            .sort_by(|a, b| b.last_accessed.cmp(&a.last_accessed));
        self.find(session_id)
    }

    /// 移除会话。
    pub fn forget(&mut self, session_id: &SessionId) -> Option<ResumePointerExt> {
        let pos = self
            .sessions
            .iter()
            .position(|item| &item.session_id == session_id)?;
        Some(self.sessions.remove(pos))
    }

    /// 清理过期会话。
    pub fn cleanup_expired(&mut self, max_age: Duration) -> Vec<ResumePointerExt> {
        let expired: Vec<ResumePointerExt> = self
            .sessions
            .iter()
            .filter(|item| item.is_expired(max_age))
            .cloned()
            .collect();

        self.sessions.retain(|item| !item.is_expired(max_age));

        info!("Cleaned up {} expired sessions", expired.len());
        expired
    }

    /// 限制最大会话数。
    pub fn limit_sessions(&mut self, max_sessions: usize) -> Vec<ResumePointerExt> {
        if self.sessions.len() <= max_sessions {
            return Vec::new();
        }

        let removed = self.sessions.split_off(max_sessions);
        info!(
            "Limited sessions to {}, removed {}",
            max_sessions,
            removed.len()
        );
        removed
    }

    /// 获取会话数量。
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// 获取最近会话。
    pub fn get_recent(&self, limit: usize) -> Vec<&ResumePointerExt> {
        self.sessions.iter().take(limit).collect()
    }

    /// 保存索引到磁盘。
    pub fn save(&self, path: &Path) -> Result<(), ResumeIndexError> {
        let content = serde_json::to_string_pretty(&self)
            .map_err(|e| ResumeIndexError::SerializationError(e.to_string()))?;
        crate::atomic_write_text(path, &content)
            .map_err(|e| ResumeIndexError::IoError(e.to_string()))?;

        info!("Resume index saved to {:?}", path);
        Ok(())
    }

    /// 从磁盘加载索引。
    pub fn load(path: &Path) -> Result<Self, ResumeIndexError> {
        if !path.exists() {
            info!("Resume index file not found, creating new index");
            return Ok(Self::new());
        }

        let content =
            std::fs::read_to_string(path).map_err(|e| ResumeIndexError::IoError(e.to_string()))?;

        let index: PersistentResumeIndex = serde_json::from_str(&content)
            .map_err(|e| ResumeIndexError::DeserializationError(e.to_string()))?;

        // 验证版本
        if index.version != 1 {
            warn!(
                "Resume index version mismatch: expected 1, got {}",
                index.version
            );
            return Ok(Self::new());
        }

        info!(
            "Resume index loaded from {:?}, {} sessions",
            path,
            index.sessions.len()
        );
        Ok(index)
    }

    /// 验证索引完整性。
    pub fn validate(&self) -> ValidationResult {
        let mut result = ValidationResult::default();

        for pointer in &self.sessions {
            // 检查 transcript 文件是否存在
            if !pointer.transcript_path.exists() {
                result
                    .missing_transcripts
                    .push(pointer.session_id.as_str().to_string());
                continue;
            }

            // 检查 transcript 文件是否可读
            if let Err(e) = crate::private_storage::read_to_string(&pointer.transcript_path) {
                result
                    .corrupted_transcripts
                    .push(pointer.session_id.as_str().to_string());
                warn!(
                    "Corrupted transcript {}: {}",
                    pointer.transcript_path.display(),
                    e
                );
            }
        }

        result.valid_sessions = self.sessions.len()
            - result.missing_transcripts.len()
            - result.corrupted_transcripts.len();
        result
    }
}

/// 恢复索引错误。
#[derive(Debug, Clone)]
pub enum ResumeIndexError {
    IoError(String),
    SerializationError(String),
    DeserializationError(String),
}

impl ResumeIndexError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-session resume 索引子范围 0xP0018001–0xP0018003。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::IoError(_) => "0xP0018001",
            Self::SerializationError(_) => "0xP0018002",
            Self::DeserializationError(_) => "0xP0018003",
        }
    }
}

impl std::fmt::Display for ResumeIndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            Self::IoError(msg) => write!(f, "[{code}] IO error: {}", msg),
            Self::SerializationError(msg) => write!(f, "[{code}] Serialization error: {}", msg),
            Self::DeserializationError(msg) => write!(f, "[{code}] Deserialization error: {}", msg),
        }
    }
}

impl std::error::Error for ResumeIndexError {}

/// 验证结果。
#[derive(Debug, Clone, Default)]
pub struct ValidationResult {
    /// 有效会话数。
    pub valid_sessions: usize,
    /// 缺失 transcript 的会话。
    pub missing_transcripts: Vec<String>,
    /// 损坏 transcript 的会话。
    pub corrupted_transcripts: Vec<String>,
}

impl ValidationResult {
    /// 检查是否完全有效。
    pub fn is_valid(&self) -> bool {
        self.missing_transcripts.is_empty() && self.corrupted_transcripts.is_empty()
    }

    /// 获取无效会话总数。
    pub fn invalid_count(&self) -> usize {
        self.missing_transcripts.len() + self.corrupted_transcripts.len()
    }
}

/// ResumeIndex 管理器。
pub struct ResumeIndexManager {
    /// 索引。
    index: PersistentResumeIndex,
    /// 索引文件路径。
    index_path: PathBuf,
    /// 最大会话数。
    max_sessions: usize,
    /// 会话最大存活时间。
    max_age: Duration,
}

impl ResumeIndexManager {
    /// 创建新的管理器。
    pub fn new(index_path: PathBuf, max_sessions: usize, max_age: Duration) -> Self {
        Self {
            index: PersistentResumeIndex::new(),
            index_path,
            max_sessions,
            max_age,
        }
    }

    /// 从磁盘加载并初始化。
    pub fn load_or_create(
        index_path: PathBuf,
        max_sessions: usize,
        max_age: Duration,
    ) -> Result<Self, ResumeIndexError> {
        let index = PersistentResumeIndex::load(&index_path)?;
        Ok(Self {
            index,
            index_path,
            max_sessions,
            max_age,
        })
    }

    /// 记录会话。
    pub fn remember(&mut self, pointer: ResumePointerExt) -> Result<(), ResumeIndexError> {
        self.index.remember(pointer);
        self.index.save(&self.index_path)?;
        Ok(())
    }

    /// 查找会话。
    pub fn find(&self, session_id: &SessionId) -> Option<&ResumePointerExt> {
        self.index.find(session_id)
    }

    /// 移除会话。
    pub fn forget(
        &mut self,
        session_id: &SessionId,
    ) -> Result<Option<ResumePointerExt>, ResumeIndexError> {
        let removed = self.index.forget(session_id);
        self.index.save(&self.index_path)?;
        Ok(removed)
    }

    /// 清理过期会话。
    pub fn cleanup(&mut self) -> Result<Vec<ResumePointerExt>, ResumeIndexError> {
        let expired = self.index.cleanup_expired(self.max_age);
        let removed = self.index.limit_sessions(self.max_sessions);
        let all_removed: Vec<ResumePointerExt> =
            expired.into_iter().chain(removed.into_iter()).collect();
        self.index.save(&self.index_path)?;
        Ok(all_removed)
    }

    /// 验证索引。
    pub fn validate(&self) -> ValidationResult {
        self.index.validate()
    }

    /// 获取最近会话。
    pub fn get_recent(&self, limit: usize) -> Vec<&ResumePointerExt> {
        self.index.get_recent(limit)
    }

    /// 同步保存。
    pub fn sync(&self) -> Result<(), ResumeIndexError> {
        self.index.save(&self.index_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_id(value: &str) -> SessionId {
        SessionId::new(value.to_string()).unwrap()
    }

    #[test]
    fn test_resume_pointer_new() {
        let pointer =
            ResumePointerExt::new(session_id("test-session"), PathBuf::from("/test/path"));
        assert_eq!(pointer.session_id.as_str(), "test-session");
        assert!(pointer.created_at > 0);
    }

    #[test]
    fn test_resume_pointer_with_summary() {
        let pointer = ResumePointerExt::new(session_id("test"), PathBuf::from("/test"))
            .with_summary("Test summary".to_string());
        assert_eq!(pointer.summary, Some("Test summary".to_string()));
    }

    #[test]
    fn test_persistent_resume_index_new() {
        let index = PersistentResumeIndex::new();
        assert_eq!(index.version, 1);
        assert!(index.sessions.is_empty());
    }

    #[test]
    fn test_persistent_resume_index_remember() {
        let mut index = PersistentResumeIndex::new();
        let pointer = ResumePointerExt::new(session_id("test"), PathBuf::from("/test"));

        index.remember(pointer);
        assert_eq!(index.session_count(), 1);
    }

    #[test]
    fn test_persistent_resume_index_find() {
        let mut index = PersistentResumeIndex::new();
        let id = session_id("test");
        let pointer = ResumePointerExt::new(id.clone(), PathBuf::from("/test"));

        index.remember(pointer);

        let found = index.find(&id);
        assert!(found.is_some());

        let not_found = index.find(&session_id("other"));
        assert!(not_found.is_none());
    }

    #[test]
    fn test_persistent_resume_index_forget() {
        let mut index = PersistentResumeIndex::new();
        let id = session_id("test");
        let pointer = ResumePointerExt::new(id.clone(), PathBuf::from("/test"));

        index.remember(pointer);
        let removed = index.forget(&id);

        assert!(removed.is_some());
        assert_eq!(index.session_count(), 0);
    }

    #[test]
    fn test_validation_result() {
        let result = ValidationResult::default();
        assert!(result.is_valid());

        let result = ValidationResult {
            valid_sessions: 5,
            missing_transcripts: vec!["s1".to_string()],
            corrupted_transcripts: vec![],
        };
        assert!(!result.is_valid());
        assert_eq!(result.invalid_count(), 1);
    }

    #[test]
    fn test_resume_index_manager_persists_and_restores() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("resume-index.json");
        let id = session_id("test");
        let mut manager = ResumeIndexManager::new(path.clone(), 10, Duration::from_secs(86400));
        manager
            .remember(ResumePointerExt::new(
                id.clone(),
                root.path().join("test.jsonl"),
            ))
            .unwrap();
        assert!(manager.find(&id).is_some());

        let restored =
            ResumeIndexManager::load_or_create(path, 10, Duration::from_secs(86400)).unwrap();
        assert!(restored.find(&id).is_some());
    }
}
