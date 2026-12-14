//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

//! PoemAI 会话与 transcript 存储。
//!
//! 本 crate 提供会话元数据、历史事件、恢复索引、输入历史和原子写入边界。

pub mod activity;
pub mod atomic_write;
pub mod bundle;
pub mod concurrent;
pub mod conversation_recovery;
pub mod crash_recovery;
pub mod error;
pub mod event_log;
pub mod goal;
pub mod history;
pub mod input_history;
pub mod input_queue;
pub mod interrupt;
pub mod jsonl_queue;
pub mod legacy_project;
pub mod plans;
pub mod private_storage;
pub mod prompt_history;
pub mod resume;
pub mod resume_persistent;
pub mod retention;
pub mod rollback;
pub mod session;
pub mod session_manager;
pub mod session_url;
#[cfg(feature = "sqlite-backend")]
pub mod sqlite_backend;
pub mod storage;
pub mod timestamps;
pub mod title;
pub mod transcript;
mod transcript_patch;
pub mod workflow_continuation;

/// 会话事件类型。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionEvent {
    /// 用户输入。
    UserInput(String),
    /// 助手响应。
    AssistantResponse(String),
    /// 工具调用。
    ToolCall {
        /// 工具名称。
        name: String,
        /// 工具输入。
        input: String,
    },
    /// 工具结果。
    ToolResult {
        /// 工具名称。
        name: String,
        /// 结果内容。
        result: String,
    },
    /// 会话开始。
    SessionStart,
    /// 会话结束。
    SessionEnd,
}

/// 会话类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionType {
    /// 普通会话。
    Normal,
    /// 调试会话。
    Debug,
    /// 测试会话。
    Test,
}

pub use activity::{IDLE_THRESHOLD_MS, IdleSession, SessionActivityRecord, SessionActivityTracker};
pub use atomic_write::{
    append_jsonl_line, append_jsonl_value, atomic_write_bytes, atomic_write_text,
    enqueue_and_flush_jsonl_value,
};
pub use bundle::{
    ImportedSessionBundle, SESSION_BUNDLE_SCHEMA_VERSION, SessionBundleEnvelope, SessionBundleV1,
    import_bundle_atomically, metadata_from_bundle,
};
pub use concurrent::{ConcurrentSessionManager, DEFAULT_MAX_CONCURRENT_SESSIONS};
pub use conversation_recovery::{
    CONTINUE_FROM_INTERRUPTION_PROMPT, DeserializedConversation, NO_RESPONSE_REQUESTED,
    TurnInterruptionState, deserialize_messages, deserialize_messages_with_interrupt_detection,
};
pub use crash_recovery::{
    CrashRecoveryHandler, RECOVERY_POINTER_FILE, RecoveryPointer, check_crash_recovery,
    clear_recovery_pointer,
};
pub use error::SessionError;
pub use event_log::{
    COMPACTION_MAX_LOG_BYTES, COMPACTION_MAX_STATE_EVENTS, CanonicalSessionEvent,
    SESSION_EVENT_SCHEMA_VERSION, SessionEventLog, SessionEventTailRecovery,
};
pub use history::{HistoryEvent, SessionHistory};
pub use input_history::{HistoryEntry, InputHistory};
pub use jsonl_queue::JsonlWriteQueue;
pub use legacy_project::{
    LegacyAttributionSnapshot, LegacyContentReplacementRecord, LegacyContextCollapseCommitEntry,
    LegacyContextCollapseSnapshotEntry, LegacyContextCollapseStagedEntry,
    LegacyFileAttributionState, LegacyFileHistoryBackup, LegacyFileHistorySnapshot,
    LegacyLiteSessionLog, LegacyProjectSessionStore, LegacyResumableConversation,
    LegacyResumeMetadata, LegacySessionMode, LegacyWorktreeState, PersistedWorktreeSession,
    sanitize_project_path,
};
pub use plans::{DefaultWordSlugGenerator, ForkedPlanCopy, PlanSlugCache, WordSlugGenerator};
pub use prompt_history::{
    PromptHistoryEntry, PromptHistoryStore, PromptPastedContent, PromptPastedContentType,
    TimestampedPromptHistoryEntry, hash_pasted_text,
};
pub use resume::{ResumeIndex, ResumePointer};
pub use resume_persistent::{
    PersistentResumeIndex, ResumeIndexError, ResumeIndexManager, ResumePointerExt, ValidationResult,
};
pub use retention::{
    QuarantinedSession, RetentionReport, list_quarantined, restore_quarantined,
    spawn_retention_sweep, sweep_expired_sessions,
};
pub use rollback::{RollbackPlan, RollbackReversibility, RollbackStatus, RollbackWarning};
pub use session::Session;
pub use session_manager::{ActiveSession, SessionManager, SessionMetadata, SessionState};
pub use session_url::{ParsedSessionIdentifier, parse_session_identifier};
pub use storage::{FileSessionStore, SessionStorage, SessionStore, flush_session_storage};
pub use title::{extract_title_from_input, generate_session_title};
pub use transcript::{CanonicalMessageRecord, Transcript, TranscriptEntry};
pub use workflow_continuation::{
    WorkflowContinuationAction, WorkflowContinuationProjection, WorkflowContinuationStatus,
    WorkflowContinuationView, execute_workflow_continuation_action,
    load_workflow_continuation_projection, project_workflow_continuations,
    record_workflow_continuation_resume_result,
};

pub mod root_registry;

pub mod agent_archive;
