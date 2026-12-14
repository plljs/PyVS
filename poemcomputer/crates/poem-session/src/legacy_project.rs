//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：legacy_project.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::{
    DeserializedConversation, SessionError, Transcript, atomic_write_text,
    deserialize_messages_with_interrupt_detection,
};
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// TS 恢复选择器读取每个项目 JSONL 文件的前 64 KiB 和后 64 KiB。
const LITE_READ_BUF_SIZE: usize = 65_536;
const MAX_SANITIZED_LENGTH: usize = 200;

/// TS 兼容的项目会话记录存储。
///
/// 旧版 TS 将前台会话存储为：
/// `<config_home>/projects/<sanitizePath(cwd)>/<sessionId>.jsonl`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyProjectSessionStore {
    config_home: PathBuf,
}

impl LegacyProjectSessionStore {
    /// 创建一个以旧版 TS 运行时传入的相同配置主目录为根的存储。
    pub fn new(config_home: impl Into<PathBuf>) -> Self {
        Self {
            config_home: config_home.into(),
        }
    }

    /// 返回 `<config_home>/projects`。
    pub fn projects_dir(&self) -> PathBuf {
        {
            let path = self.config_home.join("projects");
            poem_config::cache_migration::redirected_directory(&path).unwrap_or(path)
        }
    }

    /// 返回给定工作目录的 TS 项目目录。
    pub fn project_dir(&self, cwd: impl AsRef<Path>) -> PathBuf {
        self.projects_dir().join(sanitize_project_path(
            &cwd.as_ref().to_string_lossy().replace('\\', "/"),
        ))
    }

    /// 返回给定工作目录/会话 ID 对应的 TS JSONL 会话记录路径。
    pub fn transcript_path(&self, cwd: impl AsRef<Path>, session_id: &SessionId) -> PathBuf {
        self.project_dir(cwd)
            .join(format!("{}.jsonl", session_id.as_str()))
    }

    /// 将会话记录保存到 TS 项目 JSONL 路径。
    pub fn save_transcript(
        &self,
        cwd: impl AsRef<Path>,
        session_id: &SessionId,
        transcript: &Transcript,
    ) -> Result<PathBuf, SessionError> {
        let path = self.transcript_path(cwd, session_id);
        atomic_write_text(&path, &transcript.encode_jsonl())?;
        Ok(path)
    }

    /// 通过工作目录/会话 ID 加载 TS 项目 JSONL 会话记录。
    pub fn load_transcript(
        &self,
        cwd: impl AsRef<Path>,
        session_id: &SessionId,
    ) -> Result<Transcript, SessionError> {
        let path = self.transcript_path(cwd, session_id);
        let content = fs::read_to_string(&path).map_err(|error| {
            SessionError::io(&t("session.readTsProjectTranscriptFailed"), error)
        })?;
        Transcript::decode_jsonl(&content)
    }

    /// 通过 TS `loadMessagesFromJsonlPath()` / `getLastSessionLog()` 使用的相同恢复链加载 TS 项目 JSONL 记录，
    /// 然后应用 `conversationRecovery.ts` 中确定性的恢复清理。
    pub fn load_resumable_conversation(
        &self,
        cwd: impl AsRef<Path>,
        session_id: &SessionId,
    ) -> Result<DeserializedConversation, SessionError> {
        let cwd = cwd.as_ref();
        let path = self.transcript_path(cwd, session_id);
        self.load_resumable_conversation_from_path_with_cwd(&path, Some(cwd))
    }

    /// 从显式路径加载 `.jsonl` 记录，对应 TS
    /// `--resume <path.jsonl>` 路由，此时尚未添加高层恢复流程的
    /// 钩子、文件历史、归因快照和技能恢复。
    pub fn load_resumable_conversation_from_path(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<DeserializedConversation, SessionError> {
        self.load_resumable_conversation_from_path_with_cwd(path, None)
    }

    fn load_resumable_conversation_from_path_with_cwd(
        &self,
        path: impl AsRef<Path>,
        cwd: Option<&Path>,
    ) -> Result<DeserializedConversation, SessionError> {
        let content = fs::read_to_string(path.as_ref()).map_err(|error| {
            SessionError::io(&t("session.readTsProjectResumeTranscriptFailed"), error)
        })?;
        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain_with_cwd(&content, cwd)?;
        let messages = transcript.restored_messages()?;
        Ok(deserialize_messages_with_interrupt_detection(&messages))
    }

    /// 加载 TS 项目 JSONL 会话记录及会话级恢复元数据。
    ///
    /// 这是 TS `loadConversationForResume()` 返回的元数据切片的
    /// Rust 边界：消息清理仍遵循 `load_resumable_conversation()`，
    /// 而仅含元数据的 JSONL 条目则以最后写入优先的语义从同一文件中解析。
    pub fn load_resumable_conversation_with_metadata(
        &self,
        cwd: impl AsRef<Path>,
        session_id: &SessionId,
    ) -> Result<LegacyResumableConversation, SessionError> {
        let cwd = cwd.as_ref();
        let path = self.transcript_path(cwd, session_id);
        self.load_resumable_conversation_with_metadata_from_path_and_cwd(
            &path,
            Some(session_id),
            Some(cwd),
        )
    }

    /// 从显式路径加载 `.jsonl` 会话记录及会话元数据。
    ///
    /// 对于跨目录的 `--resume <path.jsonl>`，会从最新的非侧链叶子消息推断会话 ID，
    /// 与 TS `loadMessagesFromJsonlPath()` 使用的链选择逻辑一致。
    pub fn load_resumable_conversation_with_metadata_from_path(
        &self,
        path: impl AsRef<Path>,
        preferred_session_id: Option<&SessionId>,
    ) -> Result<LegacyResumableConversation, SessionError> {
        self.load_resumable_conversation_with_metadata_from_path_and_cwd(
            path,
            preferred_session_id,
            None,
        )
    }

    fn load_resumable_conversation_with_metadata_from_path_and_cwd(
        &self,
        path: impl AsRef<Path>,
        preferred_session_id: Option<&SessionId>,
        cwd: Option<&Path>,
    ) -> Result<LegacyResumableConversation, SessionError> {
        let path = path.as_ref();
        let content = fs::read_to_string(path).map_err(|error| {
            SessionError::io(&t("session.readTsProjectResumeTranscriptFailed"), error)
        })?;
        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain_with_cwd(&content, cwd)?;
        let messages = transcript.restored_messages()?;
        let conversation = deserialize_messages_with_interrupt_detection(&messages);
        let (session_id, leaf_uuid, metadata) =
            parse_legacy_resume_metadata(&content, preferred_session_id)?;
        Ok(LegacyResumableConversation {
            conversation,
            session_id,
            leaf_uuid,
            metadata,
            full_path: path.to_path_buf(),
        })
    }

    /// 列出给定工作目录及同级 worktree 路径的可见可恢复日志。
    ///
    /// 这对应 TS 选择器的本地行为：扫描项目 JSONL 文件，
    /// 按修改时间降序排列，从头/尾部元数据中提取信息，然后过滤
    /// 侧链和团队会话。
    pub fn list_same_repo_lite_logs(
        &self,
        cwd: impl AsRef<Path>,
        worktree_paths: &[PathBuf],
        limit: Option<usize>,
    ) -> Result<Vec<LegacyLiteSessionLog>, SessionError> {
        let cwd_path = cwd.as_ref().to_path_buf();
        let mut project_paths = vec![cwd_path.clone()];
        for path in worktree_paths {
            if !project_paths.iter().any(|existing| existing == path) {
                project_paths.push(path.clone());
            }
        }

        let mut logs = Vec::new();
        for project_path in project_paths {
            logs.extend(self.list_project_lite_logs(project_path, None)?);
        }
        logs = deduplicate_by_session_id(logs);
        logs.sort_by(compare_logs_newest_first);
        if let Some(limit) = limit {
            logs.truncate(limit);
        }
        Ok(logs)
    }

    /// 列出所有项目目录中的可见可恢复日志。
    pub fn list_all_projects_lite_logs(
        &self,
        limit: Option<usize>,
    ) -> Result<Vec<LegacyLiteSessionLog>, SessionError> {
        let projects_dir = self.projects_dir();
        if !projects_dir.exists() {
            return Ok(Vec::new());
        }
        let mut logs = Vec::new();
        for entry in fs::read_dir(&projects_dir)
            .map_err(|error| SessionError::io(&t("session.readTsProjectsDirFailed"), error))?
        {
            let entry = entry
                .map_err(|error| SessionError::io(&t("session.readTsProjectEntryFailed"), error))?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            logs.extend(self.list_project_dir_lite_logs(&path, None)?);
        }
        logs = deduplicate_by_session_id(logs);
        logs.sort_by(compare_logs_newest_first);
        if let Some(limit) = limit {
            logs.truncate(limit);
        }
        Ok(logs)
    }

    /// 在 cwd、worktree 及所有项目目录中查找最新的匹配会话 JSONL。
    pub fn find_last_session_log(
        &self,
        session_id: &SessionId,
        cwd: Option<&Path>,
        worktree_paths: &[PathBuf],
    ) -> Result<Option<LegacyLiteSessionLog>, SessionError> {
        let file_name = format!("{}.jsonl", session_id.as_str());
        let mut candidates = Vec::new();

        if let Some(cwd) = cwd {
            candidates.push(self.project_dir(cwd).join(&file_name));
            for worktree in worktree_paths {
                candidates.push(self.project_dir(worktree).join(&file_name));
            }
        }

        let projects_dir = self.projects_dir();
        if projects_dir.exists() {
            for entry in fs::read_dir(&projects_dir)
                .map_err(|error| SessionError::io(&t("session.readTsProjectsDirFailed"), error))?
            {
                let entry = entry.map_err(|error| {
                    SessionError::io(&t("session.readTsProjectEntryFailed"), error)
                })?;
                let path = entry.path();
                if path.is_dir() {
                    candidates.push(path.join(&file_name));
                }
            }
        }

        let mut logs = Vec::new();
        for candidate in candidates {
            if candidate.is_file()
                && let Some(log) = read_lite_log_from_file(&candidate, session_id.as_str(), None)?
                && !log.is_sidechain
                && log.team_name.is_none()
            {
                logs.push(log);
            }
        }
        logs.sort_by(compare_logs_newest_first);
        Ok(logs.into_iter().next())
    }

    fn list_project_lite_logs(
        &self,
        project_path: PathBuf,
        limit: Option<usize>,
    ) -> Result<Vec<LegacyLiteSessionLog>, SessionError> {
        let project_dir = self.project_dir(&project_path);
        self.list_project_dir_lite_logs(&project_dir, limit)
    }

    fn list_project_dir_lite_logs(
        &self,
        project_dir: &Path,
        limit: Option<usize>,
    ) -> Result<Vec<LegacyLiteSessionLog>, SessionError> {
        if !project_dir.exists() {
            return Ok(Vec::new());
        }

        let mut logs = Vec::new();
        for entry in fs::read_dir(project_dir)
            .map_err(|error| SessionError::io(&t("session.readTsProjectSessionDirFailed"), error))?
        {
            let entry = entry.map_err(|error| {
                SessionError::io(&t("session.readTsProjectSessionEntryFailed"), error)
            })?;
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|value| value.to_str()) != Some("jsonl")
            {
                continue;
            }
            let Some(session_id) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            if !is_uuid_like(session_id) {
                continue;
            }
            let Some(log) = read_lite_log_from_file(&path, session_id, None)? else {
                continue;
            };
            if log.is_sidechain || log.team_name.is_some() {
                continue;
            }
            logs.push(log);
        }
        logs.sort_by(compare_logs_newest_first);
        if let Some(limit) = limit {
            logs.truncate(limit);
        }
        Ok(logs)
    }
}

/// 从 TS 项目 JSONL 中提取的轻量恢复/列表条目，无需加载完整消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyLiteSessionLog {
    pub session_id: SessionId,
    pub full_path: PathBuf,
    pub created: SystemTime,
    pub modified: SystemTime,
    pub file_size: u64,
    pub first_prompt: String,
    pub git_branch: Option<String>,
    pub is_sidechain: bool,
    pub project_path: Option<PathBuf>,
    pub team_name: Option<String>,
    pub custom_title: Option<String>,
    pub summary: Option<String>,
    pub tag: Option<String>,
    pub agent_setting: Option<String>,
    pub pr_number: Option<u64>,
    pub pr_url: Option<String>,
    pub pr_repository: Option<String>,
}

/// TS 兼容的恢复结果，包含会话消息和元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyResumableConversation {
    pub conversation: DeserializedConversation,
    pub session_id: Option<SessionId>,
    pub leaf_uuid: Option<String>,
    pub metadata: LegacyResumeMetadata,
    pub full_path: PathBuf,
}

/// 从旧版 TS JSONL 元数据条目恢复的会话级元数据。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegacyResumeMetadata {
    pub custom_title: Option<String>,
    pub plan_slug: Option<String>,
    pub recovered_plan_content: Option<String>,
    pub tag: Option<String>,
    pub agent_name: Option<String>,
    pub agent_color: Option<String>,
    pub agent_setting: Option<String>,
    pub mode: Option<LegacySessionMode>,
    pub worktree_state: LegacyWorktreeState,
    pub pr_number: Option<u64>,
    pub pr_url: Option<String>,
    pub pr_repository: Option<String>,
    pub content_replacements: Vec<LegacyContentReplacementRecord>,
    pub agent_content_replacements: BTreeMap<String, Vec<LegacyContentReplacementRecord>>,
    pub file_history_snapshots: Vec<LegacyFileHistorySnapshot>,
    pub attribution_snapshots: Vec<LegacyAttributionSnapshot>,
    pub context_collapse_commits: Vec<LegacyContextCollapseCommitEntry>,
    pub context_collapse_snapshot: Option<LegacyContextCollapseSnapshotEntry>,
    pub restored_todos: Vec<LegacyTodoItem>,
}

/// TS `TodoWrite` 待办事项条目，由 `sessionRestore.ts` 恢复。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyTodoItem {
    pub content: String,
    pub status: LegacyTodoStatus,
    pub active_form: String,
}

/// TS `TodoStatusSchema` 枚举值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyTodoStatus {
    Pending,
    InProgress,
    Completed,
}

/// TS `AttributionSnapshotMessage`，从 `attribution-snapshot` 条目恢复。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAttributionSnapshot {
    pub message_id: String,
    pub surface: String,
    pub file_states: BTreeMap<String, LegacyFileAttributionState>,
    pub prompt_count: Option<u64>,
    pub prompt_count_at_last_commit: Option<u64>,
    pub permission_prompt_count: Option<u64>,
    pub permission_prompt_count_at_last_commit: Option<u64>,
    pub escape_count: Option<u64>,
    pub escape_count_at_last_commit: Option<u64>,
}

/// TS `FileAttributionState` 载荷，位于归因快照内部。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyFileAttributionState {
    pub content_hash: String,
    pub poemai_contribution: u64,
    pub mtime: serde_json::Number,
}

/// TS `FileHistorySnapshot`，从 `file-history-snapshot` 会话记录条目恢复。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyFileHistorySnapshot {
    pub message_id: String,
    pub tracked_file_backups: BTreeMap<String, LegacyFileHistoryBackup>,
    pub timestamp: String,
}

/// TS `FileHistoryBackup` 载荷，位于文件历史快照内部。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyFileHistoryBackup {
    pub backup_file_name: Option<String>,
    pub version: u64,
    pub backup_time: String,
}

/// TS `ContentReplacementRecord`，持久化在 `content-replacement` 条目中。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyContentReplacementRecord {
    ToolResult {
        tool_use_id: String,
        replacement: String,
    },
}

/// TS `ContextCollapseCommitEntry`，以 `marble-origami-commit` 形式持久化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyContextCollapseCommitEntry {
    pub collapse_id: String,
    pub summary_uuid: String,
    pub summary_content: String,
    pub summary: String,
    pub first_archived_uuid: String,
    pub last_archived_uuid: String,
}

/// TS `ContextCollapseSnapshotEntry`，以 `marble-origami-snapshot` 形式持久化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyContextCollapseSnapshotEntry {
    pub staged: Vec<LegacyContextCollapseStagedEntry>,
    pub armed: bool,
    pub last_spawn_tokens: serde_json::Number,
}

/// 来自 TS `ContextCollapseSnapshotEntry` 的一个暂存上下文折叠跨度。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyContextCollapseStagedEntry {
    pub start_uuid: String,
    pub end_uuid: String,
    pub summary: String,
    pub risk: serde_json::Number,
    pub staged_at: serde_json::Number,
}

/// TS `mode` 条目值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacySessionMode {
    Coordinator,
    Normal,
}

/// 最后写入的 TS `worktree-state` 条目。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LegacyWorktreeState {
    #[default]
    NeverRecorded,
    Exited,
    Active(PersistedWorktreeSession),
}

/// TS `PersistedWorktreeSession` 载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedWorktreeSession {
    pub original_cwd: String,
    pub worktree_path: String,
    pub worktree_name: String,
    pub worktree_branch: Option<String>,
    pub original_branch: Option<String>,
    pub original_head_commit: Option<String>,
    pub session_id: String,
    pub tmux_session_name: Option<String>,
    pub hook_based: Option<bool>,
}

/// TS `sanitizePath`：将每个非字母数字字符替换为 `-`；过长的值
/// 会被截断为 200 个字符，并附加 Node 回退 djb2 哈希值。
pub fn sanitize_project_path(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    if sanitized.len() <= MAX_SANITIZED_LENGTH {
        return sanitized;
    }
    format!(
        "{}-{}",
        &sanitized[..MAX_SANITIZED_LENGTH],
        djb2_hash_base36(name)
    )
}

fn read_lite_log_from_file(
    path: &Path,
    session_id: &str,
    project_path_override: Option<PathBuf>,
) -> Result<Option<LegacyLiteSessionLog>, SessionError> {
    let metadata = fs::metadata(path)
        .map_err(|error| SessionError::io(&t("session.readTsSessionStatFailed"), error))?;
    if metadata.len() == 0 {
        return Ok(None);
    }
    let (head, tail) = read_head_and_tail(path, metadata.len())?;
    if head.is_empty() {
        return Ok(None);
    }

    let first_prompt = extract_last_json_string_field(&tail, "lastPrompt")
        .or_else(|| extract_first_prompt_from_chunk(&head))
        .or_else(|| extract_json_string_field_prefix(&head, "content", 200))
        .or_else(|| extract_json_string_field_prefix(&head, "text", 200))
        .unwrap_or_else(|| "(session)".to_string());
    let custom_title = extract_last_json_string_field(&tail, "customTitle")
        .or_else(|| extract_last_json_string_field(&head, "customTitle"))
        .or_else(|| extract_last_json_string_field(&tail, "aiTitle"))
        .or_else(|| extract_last_json_string_field(&head, "aiTitle"));

    Ok(Some(LegacyLiteSessionLog {
        session_id: SessionId::new(session_id).map_err(|error| SessionError::InvalidInput {
            reason: error.to_string(),
        })?,
        full_path: path.to_path_buf(),
        created: metadata.created().unwrap_or(SystemTime::UNIX_EPOCH),
        modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        file_size: metadata.len(),
        first_prompt,
        git_branch: extract_last_json_string_field(&tail, "gitBranch")
            .or_else(|| extract_json_string_field(&head, "gitBranch")),
        is_sidechain: head.contains(r#""isSidechain":true"#)
            || head.contains(r#""isSidechain": true"#),
        project_path: project_path_override
            .or_else(|| extract_json_string_field(&head, "cwd").map(PathBuf::from)),
        team_name: extract_json_string_field(&head, "teamName"),
        custom_title,
        summary: extract_last_json_string_field(&tail, "summary"),
        tag: extract_last_json_string_field(&tail, "tag"),
        agent_setting: extract_json_string_field(&head, "agentSetting"),
        pr_number: extract_last_json_string_field(&tail, "prNumber")
            .and_then(|value| value.parse::<u64>().ok())
            .or_else(|| extract_last_json_number_field(&tail, "prNumber")),
        pr_url: extract_last_json_string_field(&tail, "prUrl"),
        pr_repository: extract_last_json_string_field(&tail, "prRepository"),
    }))
}

fn parse_legacy_resume_metadata(
    source: &str,
    preferred_session_id: Option<&SessionId>,
) -> Result<(Option<SessionId>, Option<String>, LegacyResumeMetadata), SessionError> {
    let preferred_session_text = preferred_session_id.map(SessionId::as_str);
    let leaf = newest_non_sidechain_leaf_message(source, preferred_session_text)?;
    let target_session_id = match preferred_session_id {
        Some(session_id) => Some(session_id.clone()),
        None => leaf
            .as_ref()
            .map(|leaf| SessionId::new(&leaf.session_id))
            .transpose()
            .map_err(|error| SessionError::InvalidInput {
                reason: error.to_string(),
            })?,
    };
    let leaf_uuid = leaf
        .as_ref()
        .filter(|leaf| {
            target_session_id
                .as_ref()
                .is_some_and(|session_id| leaf.session_id == session_id.as_str())
        })
        .map(|leaf| leaf.uuid.clone());
    let Some(session_id) = target_session_id else {
        return Ok((None, None, LegacyResumeMetadata::default()));
    };

    let mut metadata = LegacyResumeMetadata::default();
    let main_chain_uuids = legacy_main_chain_uuids(source)?;
    let main_chain_uuid_set = main_chain_uuids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut file_history_snapshot_entries =
        BTreeMap::<String, LegacyFileHistorySnapshotMessage>::new();
    let mut attribution_snapshot_entries = Vec::<LegacyAttributionSnapshot>::new();
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(trimmed).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.jsonlLineParseFailed",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        let Some(entry_session_id) = value.get("sessionId").and_then(Value::as_str) else {
            if value.get("type").and_then(Value::as_str) == Some("file-history-snapshot")
                && let Some(entry) = parse_legacy_file_history_snapshot_message(&value)
            {
                file_history_snapshot_entries.insert(entry.message_id.clone(), entry);
            }
            if value.get("type").and_then(Value::as_str) == Some("attribution-snapshot")
                && let Some(snapshot) = parse_legacy_attribution_snapshot(&value)
            {
                upsert_legacy_attribution_snapshot(&mut attribution_snapshot_entries, snapshot);
            }
            continue;
        };
        if metadata.plan_slug.is_none()
            && let Some(uuid) = value.get("uuid").and_then(Value::as_str)
            && main_chain_uuid_set.contains(uuid)
            && let Some(slug) = value.get("slug").and_then(Value::as_str)
        {
            metadata.plan_slug = Some(slug.to_string());
        }
        if entry_session_id != session_id.as_str() {
            continue;
        }
        match value.get("type").and_then(Value::as_str) {
            Some("system") if is_legacy_compact_boundary(&value) => {
                metadata.context_collapse_commits.clear();
                metadata.context_collapse_snapshot = None;
            }
            Some("custom-title") => {
                if let Some(value) = value.get("customTitle").and_then(Value::as_str) {
                    metadata.custom_title = Some(value.to_string());
                }
            }
            Some("tag") => {
                if let Some(value) = value.get("tag").and_then(Value::as_str) {
                    metadata.tag = Some(value.to_string());
                }
            }
            Some("agent-name") => {
                if let Some(value) = value.get("agentName").and_then(Value::as_str) {
                    metadata.agent_name = Some(value.to_string());
                }
            }
            Some("agent-color") => {
                if let Some(value) = value.get("agentColor").and_then(Value::as_str) {
                    metadata.agent_color = Some(value.to_string());
                }
            }
            Some("agent-setting") => {
                if let Some(value) = value.get("agentSetting").and_then(Value::as_str) {
                    metadata.agent_setting = Some(value.to_string());
                }
            }
            Some("mode") => {
                metadata.mode = value
                    .get("mode")
                    .and_then(Value::as_str)
                    .and_then(parse_legacy_session_mode);
            }
            Some("worktree-state") => {
                metadata.worktree_state = parse_legacy_worktree_state(&value);
            }
            Some("pr-link") => {
                metadata.pr_number = value.get("prNumber").and_then(Value::as_u64);
                metadata.pr_url = value
                    .get("prUrl")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                metadata.pr_repository = value
                    .get("prRepository")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
            Some("content-replacement") => {
                if let Some(agent_id) = value.get("agentId").and_then(Value::as_str) {
                    metadata
                        .agent_content_replacements
                        .entry(agent_id.to_string())
                        .or_default()
                        .extend(parse_legacy_content_replacements(&value));
                } else {
                    metadata
                        .content_replacements
                        .extend(parse_legacy_content_replacements(&value));
                }
            }
            Some("marble-origami-commit") => {
                if let Some(commit) = parse_legacy_context_collapse_commit(&value) {
                    metadata.context_collapse_commits.push(commit);
                }
            }
            Some("marble-origami-snapshot") => {
                metadata.context_collapse_snapshot = parse_legacy_context_collapse_snapshot(&value);
            }
            Some("file-history-snapshot") => {
                if let Some(entry) = parse_legacy_file_history_snapshot_message(&value) {
                    file_history_snapshot_entries.insert(entry.message_id.clone(), entry);
                }
            }
            Some("attribution-snapshot") => {
                if let Some(snapshot) = parse_legacy_attribution_snapshot(&value) {
                    upsert_legacy_attribution_snapshot(&mut attribution_snapshot_entries, snapshot);
                }
            }
            _ => {}
        }
    }
    metadata.file_history_snapshots =
        build_legacy_file_history_snapshot_chain(&file_history_snapshot_entries, &main_chain_uuids);
    metadata.attribution_snapshots = attribution_snapshot_entries;
    metadata.recovered_plan_content =
        recover_legacy_plan_content(source, &main_chain_uuids, &main_chain_uuid_set)?;
    metadata.restored_todos = extract_legacy_todos_from_main_chain(source, &main_chain_uuids)?;
    Ok((Some(session_id), leaf_uuid, metadata))
}

fn recover_legacy_plan_content(
    source: &str,
    main_chain_uuids: &[String],
    main_chain_uuid_set: &BTreeSet<&str>,
) -> Result<Option<String>, SessionError> {
    let mut messages = BTreeMap::<String, Value>::new();
    let mut latest_snapshot_plan = None;
    let mut has_snapshot = false;
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(trimmed).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.jsonlLineParseFailed",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        if value.get("type").and_then(Value::as_str) == Some("system")
            && value.get("subtype").and_then(Value::as_str) == Some("file_snapshot")
            && value
                .get("snapshotFiles")
                .and_then(Value::as_array)
                .is_some()
        {
            has_snapshot = true;
            latest_snapshot_plan = legacy_file_snapshot_plan_content(&value);
        }
        if let Some(uuid) = value.get("uuid").and_then(Value::as_str)
            && main_chain_uuid_set.contains(uuid)
        {
            messages.insert(uuid.to_string(), value);
        }
    }

    if has_snapshot && let Some(content) = latest_snapshot_plan {
        return Ok(Some(content));
    }

    for uuid in main_chain_uuids.iter().rev() {
        let Some(message) = messages.get(uuid) else {
            continue;
        };
        if let Some(content) = recover_legacy_plan_content_from_message(message) {
            return Ok(Some(content));
        }
    }
    Ok(None)
}

fn legacy_file_snapshot_plan_content(value: &Value) -> Option<String> {
    let files = value.get("snapshotFiles")?.as_array()?;
    for file in files {
        if file.get("key").and_then(Value::as_str) == Some("plan")
            && let Some(content) = non_empty_string_field(file, "content")
        {
            return Some(content);
        }
    }
    None
}

fn recover_legacy_plan_content_from_message(value: &Value) -> Option<String> {
    match value.get("type").and_then(Value::as_str)? {
        "assistant" => recover_legacy_plan_content_from_assistant(value),
        "user" => non_empty_string_field(value, "planContent"),
        "attachment" => recover_legacy_plan_content_from_attachment(value),
        _ => None,
    }
}

fn recover_legacy_plan_content_from_assistant(value: &Value) -> Option<String> {
    let content = value.get("message")?.get("content")?.as_array()?;
    for block in content {
        if block.get("type").and_then(Value::as_str) == Some("tool_use")
            && block.get("name").and_then(Value::as_str) == Some("ExitPlanMode")
            && let Some(plan) = block
                .get("input")
                .and_then(|input| non_empty_string_field(input, "plan"))
        {
            return Some(plan);
        }
    }
    None
}

fn recover_legacy_plan_content_from_attachment(value: &Value) -> Option<String> {
    let attachment = value.get("attachment")?;
    if attachment.get("type").and_then(Value::as_str) != Some("plan_file_reference") {
        return None;
    }
    non_empty_string_field(attachment, "planContent")
}

fn extract_legacy_todos_from_main_chain(
    source: &str,
    main_chain_uuids: &[String],
) -> Result<Vec<LegacyTodoItem>, SessionError> {
    let mut messages = BTreeMap::<String, Value>::new();
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(trimmed).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.jsonlLineParseFailed",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        if value.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(uuid) = value.get("uuid").and_then(Value::as_str) else {
            continue;
        };
        messages.insert(uuid.to_string(), value);
    }

    for uuid in main_chain_uuids.iter().rev() {
        let Some(message) = messages.get(uuid) else {
            continue;
        };
        if let Some(todos) = extract_legacy_todos_from_assistant_message(message) {
            return Ok(todos);
        }
    }
    Ok(Vec::new())
}

fn extract_legacy_todos_from_assistant_message(value: &Value) -> Option<Vec<LegacyTodoItem>> {
    let content = value.get("message")?.get("content")?.as_array()?;
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("tool_use")
            || block.get("name").and_then(Value::as_str) != Some("TodoWrite")
        {
            continue;
        }
        return Some(parse_legacy_todo_list(
            block.get("input").and_then(|input| input.get("todos")),
        ));
    }
    None
}

fn parse_legacy_todo_list(value: Option<&Value>) -> Vec<LegacyTodoItem> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut todos = Vec::with_capacity(items.len());
    for item in items {
        let Some(todo) = parse_legacy_todo_item(item) else {
            return Vec::new();
        };
        todos.push(todo);
    }
    todos
}

fn parse_legacy_todo_item(value: &Value) -> Option<LegacyTodoItem> {
    Some(LegacyTodoItem {
        content: non_empty_string_field(value, "content")?,
        status: parse_legacy_todo_status(value.get("status")?.as_str()?)?,
        active_form: non_empty_string_field(value, "activeForm")?,
    })
}

fn parse_legacy_todo_status(value: &str) -> Option<LegacyTodoStatus> {
    match value {
        "pending" => Some(LegacyTodoStatus::Pending),
        "in_progress" => Some(LegacyTodoStatus::InProgress),
        "completed" => Some(LegacyTodoStatus::Completed),
        _ => None,
    }
}

fn upsert_legacy_attribution_snapshot(
    snapshots: &mut Vec<LegacyAttributionSnapshot>,
    snapshot: LegacyAttributionSnapshot,
) {
    if let Some(existing) = snapshots
        .iter_mut()
        .find(|existing| existing.message_id == snapshot.message_id)
    {
        *existing = snapshot;
    } else {
        snapshots.push(snapshot);
    }
}

fn parse_legacy_attribution_snapshot(value: &Value) -> Option<LegacyAttributionSnapshot> {
    let file_states = value
        .get("fileStates")?
        .as_object()?
        .iter()
        .filter_map(|(path, file_state)| {
            Some((
                path.clone(),
                LegacyFileAttributionState {
                    content_hash: file_state.get("contentHash")?.as_str()?.to_string(),
                    poemai_contribution: file_state.get("poemaiContribution")?.as_u64()?,
                    mtime: file_state.get("mtime")?.as_number()?.clone(),
                },
            ))
        })
        .collect();
    Some(LegacyAttributionSnapshot {
        message_id: value.get("messageId")?.as_str()?.to_string(),
        surface: value.get("surface")?.as_str()?.to_string(),
        file_states,
        prompt_count: value.get("promptCount").and_then(Value::as_u64),
        prompt_count_at_last_commit: value.get("promptCountAtLastCommit").and_then(Value::as_u64),
        permission_prompt_count: value.get("permissionPromptCount").and_then(Value::as_u64),
        permission_prompt_count_at_last_commit: value
            .get("permissionPromptCountAtLastCommit")
            .and_then(Value::as_u64),
        escape_count: value.get("escapeCount").and_then(Value::as_u64),
        escape_count_at_last_commit: value.get("escapeCountAtLastCommit").and_then(Value::as_u64),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LegacyFileHistorySnapshotMessage {
    message_id: String,
    snapshot: LegacyFileHistorySnapshot,
    is_snapshot_update: bool,
}

fn parse_legacy_file_history_snapshot_message(
    value: &Value,
) -> Option<LegacyFileHistorySnapshotMessage> {
    let message_id = value.get("messageId")?.as_str()?.to_string();
    let snapshot_value = value.get("snapshot")?;
    Some(LegacyFileHistorySnapshotMessage {
        message_id,
        snapshot: parse_legacy_file_history_snapshot(snapshot_value)?,
        is_snapshot_update: value
            .get("isSnapshotUpdate")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_legacy_file_history_snapshot(value: &Value) -> Option<LegacyFileHistorySnapshot> {
    let backups = value
        .get("trackedFileBackups")?
        .as_object()?
        .iter()
        .filter_map(|(path, backup)| {
            Some((
                path.clone(),
                LegacyFileHistoryBackup {
                    backup_file_name: match backup.get("backupFileName")? {
                        Value::Null => None,
                        Value::String(value) => Some(value.clone()),
                        _ => return None,
                    },
                    version: backup.get("version")?.as_u64()?,
                    backup_time: backup.get("backupTime")?.as_str()?.to_string(),
                },
            ))
        })
        .collect();
    Some(LegacyFileHistorySnapshot {
        message_id: value.get("messageId")?.as_str()?.to_string(),
        tracked_file_backups: backups,
        timestamp: value.get("timestamp")?.as_str()?.to_string(),
    })
}

fn build_legacy_file_history_snapshot_chain(
    file_history_snapshots: &BTreeMap<String, LegacyFileHistorySnapshotMessage>,
    conversation_chain_uuids: &[String],
) -> Vec<LegacyFileHistorySnapshot> {
    let mut snapshots = Vec::<LegacyFileHistorySnapshot>::new();
    let mut index_by_snapshot_message_id = BTreeMap::<String, usize>::new();
    for message_uuid in conversation_chain_uuids {
        let Some(snapshot_message) = file_history_snapshots.get(message_uuid) else {
            continue;
        };
        let existing_index = snapshot_message
            .is_snapshot_update
            .then(|| index_by_snapshot_message_id.get(&snapshot_message.snapshot.message_id))
            .flatten()
            .copied();
        if let Some(index) = existing_index {
            snapshots[index] = snapshot_message.snapshot.clone();
        } else {
            index_by_snapshot_message_id.insert(
                snapshot_message.snapshot.message_id.clone(),
                snapshots.len(),
            );
            snapshots.push(snapshot_message.snapshot.clone());
        }
    }
    snapshots
}

fn parse_legacy_content_replacements(
    value: &Value,
) -> impl Iterator<Item = LegacyContentReplacementRecord> + '_ {
    value
        .get("replacements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|replacement| {
            if replacement.get("kind").and_then(Value::as_str) != Some("tool-result") {
                return None;
            }
            Some(LegacyContentReplacementRecord::ToolResult {
                tool_use_id: replacement.get("toolUseId")?.as_str()?.to_string(),
                replacement: replacement.get("replacement")?.as_str()?.to_string(),
            })
        })
}

fn parse_legacy_context_collapse_commit(value: &Value) -> Option<LegacyContextCollapseCommitEntry> {
    Some(LegacyContextCollapseCommitEntry {
        collapse_id: value.get("collapseId")?.as_str()?.to_string(),
        summary_uuid: value.get("summaryUuid")?.as_str()?.to_string(),
        summary_content: value.get("summaryContent")?.as_str()?.to_string(),
        summary: value.get("summary")?.as_str()?.to_string(),
        first_archived_uuid: value.get("firstArchivedUuid")?.as_str()?.to_string(),
        last_archived_uuid: value.get("lastArchivedUuid")?.as_str()?.to_string(),
    })
}

fn parse_legacy_context_collapse_snapshot(
    value: &Value,
) -> Option<LegacyContextCollapseSnapshotEntry> {
    let staged = value
        .get("staged")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(LegacyContextCollapseStagedEntry {
                start_uuid: entry.get("startUuid")?.as_str()?.to_string(),
                end_uuid: entry.get("endUuid")?.as_str()?.to_string(),
                summary: entry.get("summary")?.as_str()?.to_string(),
                risk: entry.get("risk")?.as_number()?.clone(),
                staged_at: entry.get("stagedAt")?.as_number()?.clone(),
            })
        })
        .collect();
    Some(LegacyContextCollapseSnapshotEntry {
        staged,
        armed: value.get("armed")?.as_bool()?,
        last_spawn_tokens: value.get("lastSpawnTokens")?.as_number()?.clone(),
    })
}

fn is_legacy_compact_boundary(value: &Value) -> bool {
    value.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
}

fn newest_non_sidechain_leaf_message(
    source: &str,
    target_session_id: Option<&str>,
) -> Result<Option<LegacyResumeLeafMessage>, SessionError> {
    let mut messages = Vec::<LegacyResumeLeafMessage>::new();
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(trimmed).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.jsonlLineParseFailed",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        let Some(type_text) = value.get("type").and_then(Value::as_str) else {
            continue;
        };
        if !matches!(type_text, "user" | "assistant" | "system" | "attachment") {
            continue;
        }
        let Some(uuid) = value.get("uuid").and_then(Value::as_str) else {
            continue;
        };
        let Some(session_id) = value.get("sessionId").and_then(Value::as_str) else {
            continue;
        };
        messages.push(LegacyResumeLeafMessage {
            message_type: type_text.to_string(),
            uuid: uuid.to_string(),
            parent_uuid: value
                .get("parentUuid")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            session_id: session_id.to_string(),
            is_sidechain: value
                .get("isSidechain")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            timestamp_ms: value
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(parse_legacy_project_timestamp_ms),
            line_index: index,
        });
    }
    Ok(newest_non_sidechain_conversation_leaf(
        messages.iter(),
        target_session_id,
    ))
}

fn legacy_main_chain_uuids(source: &str) -> Result<Vec<String>, SessionError> {
    let mut messages = BTreeMap::<String, LegacyResumeLeafMessage>::new();
    let mut progress_bridge = HashMap::<String, Option<String>>::new();
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(trimmed).map_err(|error| SessionError::InvalidInput {
                reason: t_with_params(
                    "session.jsonlLineParseFailed",
                    &[
                        ("line", &(index + 1).to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            })?;
        if let Some((uuid, parent_uuid)) = parse_legacy_progress_bridge(&value) {
            let bridged_parent = parent_uuid
                .as_deref()
                .and_then(|parent| progress_bridge.get(parent))
                .cloned()
                .unwrap_or(parent_uuid);
            progress_bridge.insert(uuid, bridged_parent);
            continue;
        }
        let Some(type_text) = value.get("type").and_then(Value::as_str) else {
            continue;
        };
        if !matches!(type_text, "user" | "assistant" | "system" | "attachment") {
            continue;
        }
        let Some(uuid) = value.get("uuid").and_then(Value::as_str) else {
            continue;
        };
        let Some(session_id) = value.get("sessionId").and_then(Value::as_str) else {
            continue;
        };
        let mut parent_uuid = value
            .get("parentUuid")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if let Some(parent) = parent_uuid.as_deref()
            && let Some(bridged_parent) = progress_bridge.get(parent)
        {
            parent_uuid = bridged_parent.clone();
        }
        messages.insert(
            uuid.to_string(),
            LegacyResumeLeafMessage {
                message_type: type_text.to_string(),
                uuid: uuid.to_string(),
                parent_uuid,
                session_id: session_id.to_string(),
                is_sidechain: value
                    .get("isSidechain")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                timestamp_ms: value
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(parse_legacy_project_timestamp_ms),
                line_index: index,
            },
        );
    }

    let Some(leaf) = newest_non_sidechain_conversation_leaf(messages.values(), None) else {
        return Ok(Vec::new());
    };

    let mut chain = Vec::new();
    let mut seen = BTreeSet::<String>::new();
    let mut current_uuid = Some(leaf.uuid.as_str());
    while let Some(uuid) = current_uuid {
        if !seen.insert(uuid.to_string()) {
            break;
        }
        let Some(message) = messages.get(uuid) else {
            break;
        };
        chain.push(message.uuid.clone());
        current_uuid = message.parent_uuid.as_deref();
    }
    chain.reverse();
    Ok(chain)
}

#[derive(Debug, Clone)]
struct LegacyResumeLeafMessage {
    message_type: String,
    uuid: String,
    parent_uuid: Option<String>,
    session_id: String,
    is_sidechain: bool,
    timestamp_ms: Option<i64>,
    line_index: usize,
}

impl LegacyResumeLeafMessage {
    fn is_user_or_assistant(&self) -> bool {
        matches!(self.message_type.as_str(), "user" | "assistant")
    }
}

fn newest_non_sidechain_conversation_leaf<'a>(
    messages: impl IntoIterator<Item = &'a LegacyResumeLeafMessage>,
    target_session_id: Option<&str>,
) -> Option<LegacyResumeLeafMessage> {
    let messages = messages.into_iter().collect::<Vec<_>>();
    let messages_by_uuid = messages
        .iter()
        .map(|message| (message.uuid.as_str(), *message))
        .collect::<BTreeMap<_, _>>();
    let parent_uuids = messages
        .iter()
        .filter_map(|message| message.parent_uuid.as_deref())
        .collect::<BTreeSet<_>>();
    let mut leaves = Vec::<&LegacyResumeLeafMessage>::new();
    for terminal in messages
        .iter()
        .copied()
        .filter(|message| !parent_uuids.contains(message.uuid.as_str()))
    {
        let mut seen = BTreeSet::<&str>::new();
        let mut current = Some(terminal);
        while let Some(message) = current {
            if !seen.insert(message.uuid.as_str()) {
                break;
            }
            if message.is_user_or_assistant() {
                if !message.is_sidechain
                    && target_session_id.is_none_or(|session_id| message.session_id == session_id)
                {
                    leaves.push(message);
                }
                break;
            }
            current = message
                .parent_uuid
                .as_deref()
                .and_then(|parent_uuid| messages_by_uuid.get(parent_uuid).copied());
        }
    }
    leaves
        .into_iter()
        .max_by(|left, right| {
            left.timestamp_ms
                .cmp(&right.timestamp_ms)
                .then_with(|| left.line_index.cmp(&right.line_index))
                .then_with(|| left.uuid.cmp(&right.uuid))
        })
        .cloned()
}

fn parse_legacy_progress_bridge(value: &Value) -> Option<(String, Option<String>)> {
    if value.get("type").and_then(Value::as_str)? != "progress" {
        return None;
    }
    let uuid = value.get("uuid").and_then(Value::as_str)?;
    let parent_uuid = value
        .get("parentUuid")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Some((uuid.to_string(), parent_uuid))
}

fn parse_legacy_session_mode(value: &str) -> Option<LegacySessionMode> {
    match value {
        "coordinator" => Some(LegacySessionMode::Coordinator),
        "normal" => Some(LegacySessionMode::Normal),
        _ => None,
    }
}

fn parse_legacy_worktree_state(value: &Value) -> LegacyWorktreeState {
    match value.get("worktreeSession") {
        Some(Value::Null) => LegacyWorktreeState::Exited,
        Some(worktree_session) => parse_persisted_worktree_session(worktree_session)
            .map(LegacyWorktreeState::Active)
            .unwrap_or(LegacyWorktreeState::NeverRecorded),
        None => LegacyWorktreeState::NeverRecorded,
    }
}

fn parse_persisted_worktree_session(value: &Value) -> Option<PersistedWorktreeSession> {
    Some(PersistedWorktreeSession {
        original_cwd: value.get("originalCwd")?.as_str()?.to_string(),
        worktree_path: value.get("worktreePath")?.as_str()?.to_string(),
        worktree_name: value.get("worktreeName")?.as_str()?.to_string(),
        worktree_branch: optional_string_field(value, "worktreeBranch"),
        original_branch: optional_string_field(value, "originalBranch"),
        original_head_commit: optional_string_field(value, "originalHeadCommit"),
        session_id: value.get("sessionId")?.as_str()?.to_string(),
        tmux_session_name: optional_string_field(value, "tmuxSessionName"),
        hook_based: value.get("hookBased").and_then(Value::as_bool),
    })
}

fn optional_string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn non_empty_string_field(value: &Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.to_string();
    (!text.is_empty()).then_some(text)
}

fn parse_legacy_project_timestamp_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|timestamp| timestamp.timestamp_millis())
}

fn read_head_and_tail(path: &Path, file_size: u64) -> Result<(String, String), SessionError> {
    let content = fs::read(path)
        .map_err(|error| SessionError::io(&t("session.readTsSessionHeadTailFailed"), error))?;
    let head_len = content.len().min(LITE_READ_BUF_SIZE);
    let tail_start = content.len().saturating_sub(LITE_READ_BUF_SIZE);
    let head = String::from_utf8_lossy(&content[..head_len]).to_string();
    let tail = if file_size as usize <= LITE_READ_BUF_SIZE {
        head.clone()
    } else {
        String::from_utf8_lossy(&content[tail_start..]).to_string()
    };
    Ok((head, tail))
}

fn extract_json_string_field(text: &str, key: &str) -> Option<String> {
    for pattern in [format!(r#""{key}":""#), format!(r#""{key}": ""#)] {
        let Some(idx) = text.find(&pattern) else {
            continue;
        };
        let value_start = idx + pattern.len();
        if let Some(value) = scan_json_string_value(text, value_start) {
            return Some(value);
        }
    }
    None
}

fn extract_last_json_string_field(text: &str, key: &str) -> Option<String> {
    let mut last = None;
    for pattern in [format!(r#""{key}":""#), format!(r#""{key}": ""#)] {
        let mut search_from = 0;
        while let Some(relative_idx) = text[search_from..].find(&pattern) {
            let idx = search_from + relative_idx;
            let value_start = idx + pattern.len();
            if let Some(value) = scan_json_string_value(text, value_start) {
                last = Some(value);
            }
            search_from = next_char_boundary(text, value_start.saturating_add(1));
        }
    }
    last
}

fn next_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn extract_json_string_field_prefix(text: &str, key: &str, max_len: usize) -> Option<String> {
    for pattern in [format!(r#""{key}":""#), format!(r#""{key}": ""#)] {
        let Some(idx) = text.find(&pattern) else {
            continue;
        };
        let value_start = idx + pattern.len();
        let mut result = String::new();
        let mut escaped = false;
        for ch in text[value_start..].chars() {
            if escaped {
                result.push(match ch {
                    'n' | 't' | 'r' => ' ',
                    other => other,
                });
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' || result.len() >= max_len {
                break;
            }
            result.push(ch);
        }
        let trimmed = result.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

fn extract_last_json_number_field(text: &str, key: &str) -> Option<u64> {
    let pattern = format!(r#""{key}":"#);
    let idx = text.rfind(&pattern)?;
    let mut digits = String::new();
    for ch in text[idx + pattern.len()..].chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() || !ch.is_whitespace() {
            break;
        }
    }
    digits.parse().ok()
}

fn scan_json_string_value(text: &str, value_start: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = value_start;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if byte == b'\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if byte == b'"' {
            let raw = &text[value_start..index];
            return serde_json::from_str::<String>(&format!(r#""{raw}""#))
                .ok()
                .or_else(|| Some(raw.to_string()));
        }
        index += 1;
    }
    None
}

fn extract_first_prompt_from_chunk(chunk: &str) -> Option<String> {
    let mut command_fallback = None;
    for line in chunk.lines() {
        if !line.contains(r#""type":"user""#) && !line.contains(r#""type": "user""#) {
            continue;
        }
        if line.contains(r#""tool_result""#)
            || line.contains(r#""isMeta":true"#)
            || line.contains(r#""isMeta": true"#)
            || line.contains(r#""isCompactSummary":true"#)
            || line.contains(r#""isCompactSummary": true"#)
        {
            continue;
        }

        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("user") {
            continue;
        }
        for text in user_message_texts(&value) {
            let result = text.replace('\n', " ").trim().to_string();
            if result.is_empty() {
                continue;
            }
            if let Some(command_name) = extract_xml_tag(&result, "command-name") {
                if command_fallback.is_none() {
                    command_fallback = Some(command_name);
                }
                continue;
            }
            if let Some(bash_input) = extract_xml_tag(&result, "bash-input") {
                return Some(format!("! {}", bash_input.trim()));
            }
            if should_skip_first_prompt(&result) {
                continue;
            }
            return Some(truncate_prompt(result));
        }
    }
    command_fallback
}

fn user_message_texts(value: &Value) -> Vec<String> {
    let Some(message) = value.get("message") else {
        return Vec::new();
    };
    let Some(content) = message.get("content") else {
        return Vec::new();
    };
    if let Some(text) = content.as_str() {
        return vec![text.to_string()];
    }
    let Some(items) = content.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            if item.get("type").and_then(Value::as_str) == Some("text") {
                item.get("text")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            } else {
                None
            }
        })
        .collect()
}

fn extract_xml_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(text[start..end].to_string())
}

fn should_skip_first_prompt(text: &str) -> bool {
    let trimmed = text.trim_start();
    if trimmed.starts_with("[Request interrupted by user") {
        return true;
    }
    let mut chars = trimmed.chars();
    if chars.next() != Some('<') {
        return false;
    }
    matches!(chars.next(), Some(ch) if ch.is_ascii_lowercase())
}

fn truncate_prompt(mut text: String) -> String {
    if text.chars().count() <= 200 {
        return text;
    }
    text = text
        .chars()
        .take(200)
        .collect::<String>()
        .trim()
        .to_string();
    text.push('…');
    text
}

fn deduplicate_by_session_id(logs: Vec<LegacyLiteSessionLog>) -> Vec<LegacyLiteSessionLog> {
    let mut deduped: Vec<LegacyLiteSessionLog> = Vec::new();
    for log in logs {
        if let Some(existing) = deduped
            .iter_mut()
            .find(|item| item.session_id == log.session_id)
        {
            if log.modified > existing.modified {
                *existing = log;
            }
        } else {
            deduped.push(log);
        }
    }
    deduped
}

fn compare_logs_newest_first(
    left: &LegacyLiteSessionLog,
    right: &LegacyLiteSessionLog,
) -> std::cmp::Ordering {
    right
        .modified
        .cmp(&left.modified)
        .then_with(|| right.created.cmp(&left.created))
        .then_with(|| left.session_id.as_str().cmp(right.session_id.as_str()))
}

fn is_uuid_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            _ => {
                if !byte.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

fn djb2_hash_base36(source: &str) -> String {
    let mut hash: i32 = 5381;
    for byte in source.as_bytes() {
        hash = hash.wrapping_mul(33).wrapping_add(*byte as i32);
    }
    let magnitude = i64::from(hash).abs();
    to_base36(magnitude)
}

fn to_base36(mut value: i64) -> String {
    if value == 0 {
        return "0".to_string();
    }
    let mut chars = Vec::new();
    while value > 0 {
        let digit = (value % 36) as u8;
        chars.push(match digit {
            0..=9 => (b'0' + digit) as char,
            _ => (b'a' + digit - 10) as char,
        });
        value /= 36;
    }
    chars.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::{
        LegacyContentReplacementRecord, LegacyContextCollapseCommitEntry,
        LegacyFileAttributionState, LegacyFileHistoryBackup, LegacyFileHistorySnapshot,
        LegacyProjectSessionStore, LegacySessionMode, LegacyTodoItem, LegacyTodoStatus,
        LegacyWorktreeState, sanitize_project_path,
    };
    use crate::{NO_RESPONSE_REQUESTED, TurnInterruptionState};
    use poem_protocol::{MessageRole, SessionId};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    const FIRST_ID: &str = "11111111-1111-4111-8111-111111111111";
    const SECOND_ID: &str = "22222222-2222-4222-8222-222222222222";
    const SIDECHAIN_ID: &str = "33333333-3333-4333-8333-333333333333";
    const TEAM_ID: &str = "44444444-4444-4444-8444-444444444444";

    fn temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }

    fn write_jsonl(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    fn user_line(session_id: &str, cwd: &str, prompt: &str) -> String {
        format!(
            r#"{{"type":"user","uuid":"u-{session_id}","sessionId":"{session_id}","cwd":"{cwd}","timestamp":"2026-06-05T00:00:00.000Z","message":{{"role":"user","content":"{prompt}"}}}}"#
        )
    }

    #[test]
    fn sanitize_project_path_matches_ts_replacement_and_hash_fallback() {
        assert_eq!(
            sanitize_project_path("D:/Desktop/PoemAI/PoemAI"),
            "D--Desktop-PoemAI-PoemAI"
        );
        let long = format!("{}!", "a".repeat(220));
        let sanitized = sanitize_project_path(&long);
        assert!(sanitized.starts_with(&"a".repeat(200)));
        assert!(sanitized.len() > 201);
    }

    #[test]
    fn project_store_uses_ts_projects_cwd_session_jsonl_path() {
        let root = temp_root("poem-legacy-project-path");
        let store = LegacyProjectSessionStore::new(&root);
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path("D:/repo/name", &session_id);
        assert_eq!(
            path,
            root.join("projects")
                .join("D--repo-name")
                .join(format!("{FIRST_ID}.jsonl"))
        );
    }

    #[test]
    fn lite_logs_read_head_tail_metadata_and_filter_sidechain_team_sessions() {
        let root = temp_root("poem-legacy-project-lite");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let project_dir = store.project_dir(&cwd);
        write_jsonl(
            &project_dir.join(format!("{FIRST_ID}.jsonl")),
            &format!(
                "{}\n{}\n{}\n",
                user_line(FIRST_ID, "D:/repo", "hello from head"),
                r#"{"type":"summary","sessionId":"11111111-1111-4111-8111-111111111111","summary":"tail summary"}"#,
                r#"{"type":"session-metadata","sessionId":"11111111-1111-4111-8111-111111111111","customTitle":"Custom title","tag":"work","gitBranch":"main","prNumber":42,"prUrl":"https://example.test/pr/42","prRepository":"owner/repo"}"#
            ),
        );
        write_jsonl(
            &project_dir.join(format!("{SIDECHAIN_ID}.jsonl")),
            &format!(
                "{}\n",
                user_line(SIDECHAIN_ID, "D:/repo", "hidden").replace(
                    r#""cwd":"D:/repo""#,
                    r#""cwd":"D:/repo","isSidechain":true"#
                )
            ),
        );
        write_jsonl(
            &project_dir.join(format!("{TEAM_ID}.jsonl")),
            &format!(
                "{}\n",
                user_line(TEAM_ID, "D:/repo", "team").replace(
                    r#""cwd":"D:/repo""#,
                    r#""cwd":"D:/repo","teamName":"alpha""#
                )
            ),
        );
        write_jsonl(&project_dir.join("not-a-session.jsonl"), "{}\n");

        let logs = store
            .list_same_repo_lite_logs(&cwd, &[], None)
            .expect("legacy project logs");
        assert_eq!(logs.len(), 1);
        let log = &logs[0];
        assert_eq!(log.session_id.as_str(), FIRST_ID);
        assert_eq!(log.first_prompt, "hello from head");
        assert_eq!(log.custom_title.as_deref(), Some("Custom title"));
        assert_eq!(log.summary.as_deref(), Some("tail summary"));
        assert_eq!(log.tag.as_deref(), Some("work"));
        assert_eq!(log.git_branch.as_deref(), Some("main"));
        assert_eq!(log.pr_number, Some(42));
        assert_eq!(log.pr_url.as_deref(), Some("https://example.test/pr/42"));
        assert_eq!(log.pr_repository.as_deref(), Some("owner/repo"));
        assert_eq!(log.project_path.as_deref(), Some(Path::new("D:/repo")));
    }

    #[test]
    fn same_repo_logs_include_worktree_project_dirs_and_deduplicate_newest() {
        let root = temp_root("poem-legacy-project-worktree");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo-main");
        let worktree = PathBuf::from("D:/repo-worktree");
        let main_project = store.project_dir(&cwd);
        let wt_project = store.project_dir(&worktree);
        write_jsonl(
            &main_project.join(format!("{FIRST_ID}.jsonl")),
            &format!("{}\n", user_line(FIRST_ID, "D:/repo-main", "old prompt")),
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        write_jsonl(
            &wt_project.join(format!("{FIRST_ID}.jsonl")),
            &format!(
                "{}\n",
                user_line(FIRST_ID, "D:/repo-worktree", "new prompt")
            ),
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        write_jsonl(
            &wt_project.join(format!("{SECOND_ID}.jsonl")),
            &format!("{}\n", user_line(SECOND_ID, "D:/repo-worktree", "second")),
        );

        let logs = store
            .list_same_repo_lite_logs(&cwd, std::slice::from_ref(&worktree), None)
            .unwrap();
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].session_id.as_str(), SECOND_ID);
        assert!(logs.iter().any(|log| log.first_prompt == "new prompt"));
        assert!(!logs.iter().any(|log| log.first_prompt == "old prompt"));
    }

    #[test]
    fn direct_session_lookup_falls_back_to_all_projects() {
        let root = temp_root("poem-legacy-project-direct");
        let store = LegacyProjectSessionStore::new(&root);
        let other_cwd = PathBuf::from("D:/other");
        let project_dir = store.project_dir(&other_cwd);
        write_jsonl(
            &project_dir.join(format!("{SECOND_ID}.jsonl")),
            &format!("{}\n", user_line(SECOND_ID, "D:/other", "direct")),
        );

        let session_id = SessionId::new(SECOND_ID).unwrap();
        let log = store
            .find_last_session_log(&session_id, Some(Path::new("D:/repo")), &[])
            .unwrap()
            .expect("direct log");
        assert_eq!(log.session_id.as_str(), SECOND_ID);
        assert_eq!(log.first_prompt, "direct");
    }

    #[test]
    fn first_prompt_matches_ts_skip_rules_for_commands_and_bash_input() {
        let root = temp_root("poem-legacy-project-prompt");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let project_dir = store.project_dir(&cwd);
        write_jsonl(
            &project_dir.join(format!("{FIRST_ID}.jsonl")),
            &format!(
                "{}\n{}\n",
                user_line(FIRST_ID, "D:/repo", "<command-name>/clear</command-name>"),
                user_line(FIRST_ID, "D:/repo", "<bash-input>git status</bash-input>")
            ),
        );

        let logs = store.list_same_repo_lite_logs(&cwd, &[], None).unwrap();
        assert_eq!(logs[0].first_prompt, "! git status");
    }

    #[test]
    fn resumable_conversation_uses_ts_parent_chain_and_recovery_cleanup() {
        let root = temp_root("poem-legacy-project-resume-chain");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"assistant","uuid":"old","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"old branch"}}
{"type":"user","uuid":"latest","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"latest prompt"}}
"#,
        );

        let conversation = store
            .load_resumable_conversation(&cwd, &session_id)
            .expect("resume conversation");

        assert_eq!(conversation.messages.len(), 3);
        assert_eq!(conversation.messages[0].role, MessageRole::User);
        assert_eq!(conversation.messages[0].text_content(), "root prompt");
        assert_eq!(conversation.messages[1].role, MessageRole::User);
        assert_eq!(conversation.messages[1].text_content(), "latest prompt");
        assert_eq!(conversation.messages[2].role, MessageRole::Assistant);
        assert_eq!(
            conversation.messages[2].text_content(),
            NO_RESPONSE_REQUESTED
        );
        assert!(matches!(
            conversation.turn_interruption_state,
            TurnInterruptionState::InterruptedPrompt { .. }
        ));
    }
    #[test]
    fn legacy_project_skill_context_survives_actual_file_resume() {
        let temp = tempfile::tempdir().unwrap();
        let store = LegacyProjectSessionStore::new(temp.path());
        let cwd = temp.path().join("workspace");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        let mut message = poem_protocol::Message::text(
            poem_protocol::MessageRole::User,
            "loaded Skill instructions",
        )
        .with_meta(true);
        message
            .skill_context
            .push(poem_protocol::SkillContextBinding {
                schema_version: 1,
                name: "review".into(),
                catalog_revision: "a".repeat(64),
                expanded_content_revision: Some("b".repeat(64)),
            });
        let source = serde_json::json!({"type":"user","uuid":"skill-context","parentUuid":null,"sessionId":FIRST_ID,"message":message}).to_string();
        write_jsonl(&path, &source);
        let restored = store
            .load_resumable_conversation(&cwd, &session_id)
            .unwrap();
        assert!(
            restored
                .messages
                .iter()
                .any(|restored| restored == &message)
        );
        let exported =
            crate::Transcript::from_query_events(&[poem_protocol::QueryEvent::Message {
                message: restored
                    .messages
                    .iter()
                    .find(|restored| !restored.skill_context.is_empty())
                    .unwrap()
                    .clone(),
            }]);
        assert_eq!(
            crate::Transcript::decode_jsonl(&exported.encode_jsonl())
                .unwrap()
                .restored_messages()
                .unwrap(),
            vec![message]
        );
    }

    #[test]
    fn resumable_conversation_from_explicit_jsonl_path_matches_ts_resume_path() {
        let root = temp_root("poem-legacy-project-resume-path");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        );

        let conversation = store
            .load_resumable_conversation_from_path(&path)
            .expect("path resume conversation");

        assert_eq!(conversation.messages.len(), 2);
        assert_eq!(conversation.messages[0].text_content(), "hello");
        assert_eq!(conversation.messages[1].text_content(), "done");
        assert!(matches!(
            conversation.turn_interruption_state,
            TurnInterruptionState::None
        ));
    }

    #[test]
    fn resumable_conversation_with_metadata_restores_ts_session_entries() {
        let root = temp_root("poem-legacy-project-resume-metadata");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"custom-title","sessionId":"11111111-1111-4111-8111-111111111111","customTitle":"old title"}
{"type":"tag","sessionId":"11111111-1111-4111-8111-111111111111","tag":"migration"}
{"type":"agent-name","sessionId":"11111111-1111-4111-8111-111111111111","agentName":"Navigator"}
{"type":"agent-color","sessionId":"11111111-1111-4111-8111-111111111111","agentColor":"cyan"}
{"type":"agent-setting","sessionId":"11111111-1111-4111-8111-111111111111","agentSetting":"researcher"}
{"type":"mode","sessionId":"11111111-1111-4111-8111-111111111111","mode":"coordinator"}
{"type":"worktree-state","sessionId":"11111111-1111-4111-8111-111111111111","worktreeSession":{"originalCwd":"D:/repo","worktreePath":"D:/repo-wt","worktreeName":"feature-wt","worktreeBranch":"feature/a","originalBranch":"main","originalHeadCommit":"abc123","sessionId":"11111111-1111-4111-8111-111111111111","tmuxSessionName":"poem-wt","hookBased":true}}
{"type":"pr-link","sessionId":"11111111-1111-4111-8111-111111111111","prNumber":42,"prUrl":"https://example.test/pr/42","prRepository":"owner/repo","timestamp":"2026-06-05T00:01:00.000Z"}
{"type":"custom-title","sessionId":"11111111-1111-4111-8111-111111111111","customTitle":"new title wins"}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume conversation with metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), FIRST_ID);
        assert_eq!(restored.full_path, path);
        assert_eq!(restored.conversation.messages.len(), 2);
        assert_eq!(restored.conversation.messages[0].text_content(), "hello");
        assert_eq!(restored.conversation.messages[1].text_content(), "done");
        assert_eq!(
            restored.metadata.custom_title.as_deref(),
            Some("new title wins")
        );
        assert_eq!(restored.metadata.plan_slug, None);
        assert_eq!(restored.metadata.tag.as_deref(), Some("migration"));
        assert_eq!(restored.metadata.agent_name.as_deref(), Some("Navigator"));
        assert_eq!(restored.metadata.agent_color.as_deref(), Some("cyan"));
        assert_eq!(
            restored.metadata.agent_setting.as_deref(),
            Some("researcher")
        );
        assert_eq!(restored.metadata.mode, Some(LegacySessionMode::Coordinator));
        assert_eq!(restored.metadata.pr_number, Some(42));
        assert_eq!(
            restored.metadata.pr_url.as_deref(),
            Some("https://example.test/pr/42")
        );
        assert_eq!(
            restored.metadata.pr_repository.as_deref(),
            Some("owner/repo")
        );
        let LegacyWorktreeState::Active(worktree) = restored.metadata.worktree_state else {
            panic!("expected active worktree state");
        };
        assert_eq!(worktree.original_cwd, "D:/repo");
        assert_eq!(worktree.worktree_path, "D:/repo-wt");
        assert_eq!(worktree.worktree_name, "feature-wt");
        assert_eq!(worktree.worktree_branch.as_deref(), Some("feature/a"));
        assert_eq!(worktree.original_branch.as_deref(), Some("main"));
        assert_eq!(worktree.original_head_commit.as_deref(), Some("abc123"));
        assert_eq!(worktree.session_id, FIRST_ID);
        assert_eq!(worktree.tmux_session_name.as_deref(), Some("poem-wt"));
        assert_eq!(worktree.hook_based, Some(true));
    }

    #[test]
    fn resumable_metadata_restores_first_plan_slug_like_legacy_ts() {
        let root = temp_root("poem-legacy-project-resume-plan-slug");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","slug":"later-slug-ignored","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume conversation with plan slug");

        assert_eq!(
            restored.metadata.plan_slug.as_deref(),
            Some("amber-coding-river")
        );
        assert_eq!(restored.conversation.messages.len(), 2);
    }

    #[test]
    fn resumable_path_metadata_uses_first_main_chain_plan_slug_across_session_ids_like_ts() {
        let root = temp_root("poem-legacy-project-resume-cross-session-plan-slug");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"root-plan-slug","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"user","uuid":"side","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","isSidechain":true,"slug":"side-plan-slug","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"user","content":"side prompt"}}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","slug":"leaf-plan-slug","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path resume metadata with cross-session plan slug");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), SECOND_ID);
        assert_eq!(restored.leaf_uuid.as_deref(), Some("leaf"));
        assert_eq!(
            restored.metadata.plan_slug.as_deref(),
            Some("root-plan-slug")
        );
    }

    #[test]
    fn resumable_metadata_recovers_plan_from_latest_file_snapshot_before_messages_like_ts() {
        let root = temp_root("poem-legacy-project-resume-plan-snapshot");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"exit-old","name":"ExitPlanMode","input":{"plan":"assistant plan"}}]}}
{"type":"system","subtype":"file_snapshot","content":"File snapshot","level":"info","isMeta":true,"snapshotFiles":[{"key":"plan","path":"plans/amber-coding-river.md","content":"snapshot plan"}]}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume conversation with snapshot plan");

        assert_eq!(
            restored.metadata.recovered_plan_content.as_deref(),
            Some("snapshot plan")
        );
    }

    #[test]
    fn resumable_metadata_uses_message_plan_when_latest_snapshot_has_no_plan_like_ts() {
        let root = temp_root("poem-legacy-project-resume-plan-snapshot-fallback");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"system","subtype":"file_snapshot","content":"File snapshot","level":"info","isMeta":true,"snapshotFiles":[{"key":"plan","path":"plans/old.md","content":"old snapshot plan"}]}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"exit-new","name":"ExitPlanMode","input":{"plan":"assistant fallback plan"}}]}}
{"type":"system","subtype":"file_snapshot","content":"File snapshot","level":"info","isMeta":true,"snapshotFiles":[{"key":"todos","path":"todos.json","content":"[]"}]}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume conversation with latest snapshot lacking plan");

        assert_eq!(
            restored.metadata.recovered_plan_content.as_deref(),
            Some("assistant fallback plan")
        );
    }

    #[test]
    fn resumable_metadata_recovers_plan_from_messages_in_reverse_order_like_ts() {
        let root = temp_root("poem-legacy-project-resume-plan-messages");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"amber-coding-river","planContent":"old user plan","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"attachment","uuid":"attach","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:30.000Z","attachment":{"type":"plan_file_reference","planContent":"attachment plan"}}
{"type":"assistant","uuid":"a1","parentUuid":"attach","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"exit-first","name":"ExitPlanMode","input":{"plan":"first block plan"}},{"type":"tool_use","id":"exit-second","name":"ExitPlanMode","input":{"plan":"second block plan"}}]}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path resume metadata with message plan");

        assert_eq!(
            restored.metadata.recovered_plan_content.as_deref(),
            Some("first block plan")
        );
    }

    #[test]
    fn resumable_conversation_with_metadata_uses_leaf_session_for_explicit_jsonl_path() {
        let root = temp_root("poem-legacy-project-resume-path-metadata");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
{"type":"custom-title","sessionId":"11111111-1111-4111-8111-111111111111","customTitle":"source title"}
{"type":"custom-title","sessionId":"22222222-2222-4222-8222-222222222222","customTitle":"leaf title"}
{"type":"worktree-state","sessionId":"22222222-2222-4222-8222-222222222222","worktreeSession":null}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path resume metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), SECOND_ID);
        assert_eq!(restored.leaf_uuid.as_deref(), Some("leaf"));
        assert_eq!(
            restored.metadata.custom_title.as_deref(),
            Some("leaf title")
        );
        assert_eq!(
            restored.metadata.worktree_state,
            LegacyWorktreeState::Exited
        );
        assert_eq!(
            restored.conversation.messages[0].text_content(),
            "source root"
        );
        assert_eq!(
            restored.conversation.messages[1].text_content(),
            "fork leaf"
        );
    }

    #[test]
    fn resumable_leaf_selection_ignores_terminal_system_and_attachment_like_ts() {
        let root = temp_root("poem-legacy-project-resume-terminal-metadata");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","slug":"source-plan","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"assistant","uuid":"answer","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","slug":"answer-plan","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"assistant answer"}}
{"type":"attachment","uuid":"attachment-tail","parentUuid":"answer","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:02:00.000Z","attachment":{"type":"new_file","filename":"D:/repo/generated.rs"}}
{"type":"system","uuid":"system-tail","parentUuid":"attachment-tail","sessionId":"22222222-2222-4222-8222-222222222222","slug":"wrong-plan","timestamp":"2026-06-05T00:03:00.000Z","message":{"role":"system","content":"tail metadata"}}
{"type":"custom-title","sessionId":"11111111-1111-4111-8111-111111111111","customTitle":"source title"}
{"type":"custom-title","sessionId":"22222222-2222-4222-8222-222222222222","customTitle":"system title"}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path resume metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), FIRST_ID);
        assert_eq!(restored.leaf_uuid.as_deref(), Some("answer"));
        assert_eq!(
            restored.metadata.custom_title.as_deref(),
            Some("source title")
        );
        assert_eq!(restored.metadata.plan_slug.as_deref(), Some("source-plan"));
        assert!(
            restored
                .conversation
                .messages
                .iter()
                .any(|message| message.text_content() == "assistant answer")
        );
    }

    #[test]
    fn resumable_metadata_exposes_leaf_uuid_for_ts_jsonl_append() {
        let root = temp_root("poem-legacy-project-resume-leaf-uuid");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"assistant","uuid":"source-leaf","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"source branch"}}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
{"type":"custom-title","sessionId":"22222222-2222-4222-8222-222222222222","customTitle":"leaf title"}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path resume metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), SECOND_ID);
        assert_eq!(restored.leaf_uuid.as_deref(), Some("leaf"));
    }

    #[test]
    fn resumable_metadata_reports_preferred_session_leaf_uuid_for_ts_jsonl_append() {
        let root = temp_root("poem-legacy-project-resume-preferred-nonleaf-uuid");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        let source_session_id = SessionId::new(FIRST_ID).unwrap();
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"assistant","uuid":"source-leaf","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"source branch"}}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
{"type":"custom-title","sessionId":"11111111-1111-4111-8111-111111111111","customTitle":"source title"}
{"type":"custom-title","sessionId":"22222222-2222-4222-8222-222222222222","customTitle":"leaf title"}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, Some(&source_session_id))
            .expect("preferred source metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), FIRST_ID);
        assert_eq!(restored.leaf_uuid.as_deref(), Some("source-leaf"));
        assert_eq!(
            restored.metadata.custom_title.as_deref(),
            Some("source title")
        );
    }

    #[test]
    fn resumable_metadata_restores_last_main_chain_todowrite_like_legacy_ts() {
        let root = temp_root("poem-legacy-project-resume-todos");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"start"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"todo-old","name":"TodoWrite","input":{"todos":[{"content":"Old task","status":"pending","activeForm":"Tracking old task"}]}}]}}
{"type":"assistant","uuid":"side","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","isSidechain":true,"timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"todo-side","name":"TodoWrite","input":{"todos":[{"content":"Side task","status":"completed","activeForm":"Ignoring side task"}]}}]}}
{"type":"assistant","uuid":"a2","parentUuid":"a1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:03:00.000Z","message":{"role":"assistant","content":[{"type":"text","text":"before update"},{"type":"tool_use","id":"todo-new","name":"TodoWrite","input":{"todos":[{"content":"Implement session todo restore","status":"in_progress","activeForm":"Restoring session todos"},{"content":"Verify focused tests","status":"pending","activeForm":"Verifying focused tests"}]}}]}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume conversation with todos");

        assert_eq!(
            restored.metadata.restored_todos,
            vec![
                LegacyTodoItem {
                    content: "Implement session todo restore".to_string(),
                    status: LegacyTodoStatus::InProgress,
                    active_form: "Restoring session todos".to_string(),
                },
                LegacyTodoItem {
                    content: "Verify focused tests".to_string(),
                    status: LegacyTodoStatus::Pending,
                    active_form: "Verifying focused tests".to_string(),
                },
            ]
        );
    }

    #[test]
    fn resumable_conversation_with_metadata_restores_main_thread_content_replacements() {
        let root = temp_root("poem-legacy-project-resume-content-replacements");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"content-replacement","sessionId":"22222222-2222-4222-8222-222222222222","replacements":[{"kind":"tool-result","toolUseId":"other-session","replacement":"other session stub"}]}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","agentId":"agent-1","replacements":[{"kind":"tool-result","toolUseId":"agent-tool","replacement":"agent stub"}]}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","replacements":[{"kind":"tool-result","toolUseId":"tool-1","replacement":"first stub"},{"kind":"future-kind","toolUseId":"ignored","replacement":"ignored"}]}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","replacements":[{"kind":"tool-result","toolUseId":"tool-2","replacement":"second stub"}]}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume conversation with content replacements");

        assert_eq!(
            restored.metadata.content_replacements,
            vec![
                LegacyContentReplacementRecord::ToolResult {
                    tool_use_id: "tool-1".to_string(),
                    replacement: "first stub".to_string(),
                },
                LegacyContentReplacementRecord::ToolResult {
                    tool_use_id: "tool-2".to_string(),
                    replacement: "second stub".to_string(),
                },
            ]
        );
    }

    #[test]
    fn resumable_metadata_groups_agent_content_replacements_like_legacy_ts() {
        let root = temp_root("poem-legacy-project-resume-agent-replacements");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"content-replacement","sessionId":"22222222-2222-4222-8222-222222222222","agentId":"agent-a","replacements":[{"kind":"tool-result","toolUseId":"other-session-agent","replacement":"other session agent stub"}]}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","agentId":"agent-a","replacements":[{"kind":"tool-result","toolUseId":"agent-a-tool-1","replacement":"agent a first stub"}]}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","agentId":"agent-b","replacements":[{"kind":"tool-result","toolUseId":"agent-b-tool","replacement":"agent b stub"}]}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","agentId":"agent-a","replacements":[{"kind":"future-kind","toolUseId":"ignored","replacement":"ignored"},{"kind":"tool-result","toolUseId":"agent-a-tool-2","replacement":"agent a second stub"}]}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume conversation with agent content replacements");

        assert!(restored.metadata.content_replacements.is_empty());
        assert_eq!(
            restored.metadata.agent_content_replacements.get("agent-a"),
            Some(&vec![
                LegacyContentReplacementRecord::ToolResult {
                    tool_use_id: "agent-a-tool-1".to_string(),
                    replacement: "agent a first stub".to_string(),
                },
                LegacyContentReplacementRecord::ToolResult {
                    tool_use_id: "agent-a-tool-2".to_string(),
                    replacement: "agent a second stub".to_string(),
                },
            ])
        );
        assert_eq!(
            restored.metadata.agent_content_replacements.get("agent-b"),
            Some(&vec![LegacyContentReplacementRecord::ToolResult {
                tool_use_id: "agent-b-tool".to_string(),
                replacement: "agent b stub".to_string(),
            }])
        );
        assert!(
            !restored
                .metadata
                .agent_content_replacements
                .contains_key("other-session-agent")
        );
    }

    #[test]
    fn resumable_conversation_restores_legacy_tool_blocks_before_recovery_like_ts() {
        let root = temp_root("poem-legacy-project-structured-tool-blocks");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            &format!(
                r#"
{{"type":"user","uuid":"root","parentUuid":null,"sessionId":"{FIRST_ID}","timestamp":"2026-06-05T00:00:00.000Z","message":{{"role":"user","content":"root prompt"}}}}
{{"type":"assistant","uuid":"brief-tool","parentUuid":"root","sessionId":"{FIRST_ID}","timestamp":"2026-06-05T00:01:00.000Z","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"toolu_brief","name":"Brief","input":{{"prompt":"Summarize"}}}}]}}}}
{{"type":"user","uuid":"brief-result","parentUuid":"brief-tool","sessionId":"{FIRST_ID}","timestamp":"2026-06-05T00:02:00.000Z","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"toolu_brief","content":"sent","is_error":false}}]}}}}
"#
            ),
        );

        let restored = store
            .load_resumable_conversation(&cwd, &session_id)
            .unwrap();

        assert_eq!(restored.messages.len(), 4);
        assert!(matches!(
            &restored.messages[1].content[0],
            poem_protocol::ContentBlock::ToolUse { id, name, .. }
                if id.as_str() == "toolu_brief" && name == "Brief"
        ));
        assert!(matches!(
            &restored.messages[2].content[0],
            poem_protocol::ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error
            } if tool_use_id.as_str() == "toolu_brief" && content == "sent" && !is_error
        ));
        assert_eq!(
            restored.turn_interruption_state,
            crate::TurnInterruptionState::None
        );
        assert!(
            !restored
                .messages
                .iter()
                .any(|message| message.text_content() == crate::CONTINUE_FROM_INTERRUPTION_PROMPT)
        );
        assert_eq!(
            restored.messages[3].text_content(),
            crate::NO_RESPONSE_REQUESTED
        );
    }

    #[test]
    fn resumable_conversation_treats_trailing_attachment_as_interrupted_turn_like_ts() {
        let root = temp_root("poem-legacy-project-resume-attachment");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            &format!(
                r#"
{{"type":"user","uuid":"root","parentUuid":null,"sessionId":"{FIRST_ID}","timestamp":"2026-06-05T00:00:00.000Z","message":{{"role":"user","content":"inspect created file"}}}}
{{"type":"attachment","uuid":"attachment-leaf","parentUuid":"root","sessionId":"{FIRST_ID}","timestamp":"2026-06-05T00:01:00.000Z","attachment":{{"type":"new_file","filename":"D:/repo/src/generated.rs"}}}}
"#
            ),
        );

        let restored = store
            .load_resumable_conversation(&cwd, &session_id)
            .unwrap();

        assert_eq!(restored.messages.len(), 4);
        assert_eq!(restored.messages[0].text_content(), "inspect created file");
        assert_eq!(
            restored.messages[1].text_content(),
            "[legacy_attachment:file] src/generated.rs"
        );
        assert_eq!(
            restored.messages[2].text_content(),
            crate::CONTINUE_FROM_INTERRUPTION_PROMPT
        );
        assert!(restored.messages[2].is_meta);
        assert_eq!(
            restored.messages[3].text_content(),
            crate::NO_RESPONSE_REQUESTED
        );
        assert!(matches!(
            restored.turn_interruption_state,
            crate::TurnInterruptionState::InterruptedPrompt { .. }
        ));
    }

    #[test]
    fn resumable_conversation_backfills_legacy_attachment_display_path_like_ts() {
        let root = temp_root("poem-legacy-project-resume-attachment-display-path");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            &format!(
                r#"
{{"type":"user","uuid":"root","parentUuid":null,"sessionId":"{FIRST_ID}","timestamp":"2026-06-05T00:00:00.000Z","message":{{"role":"user","content":"inspect created directory"}}}}
{{"type":"attachment","uuid":"dir-leaf","parentUuid":"root","sessionId":"{FIRST_ID}","timestamp":"2026-06-05T00:01:00.000Z","attachment":{{"type":"new_directory","path":"D:/repo/generated/assets"}}}}
"#
            ),
        );

        let restored = store
            .load_resumable_conversation(&cwd, &session_id)
            .unwrap();

        assert_eq!(restored.messages.len(), 4);
        assert_eq!(
            restored.messages[1].text_content(),
            "[legacy_attachment:directory] generated/assets"
        );
        assert_eq!(
            restored.messages[2].text_content(),
            crate::CONTINUE_FROM_INTERRUPTION_PROMPT
        );
        assert!(restored.messages[2].is_meta);
    }

    #[test]
    fn resumable_path_metadata_uses_leaf_session_for_content_replacements() {
        let root = temp_root("poem-legacy-project-resume-path-content-replacements");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
{"type":"content-replacement","sessionId":"11111111-1111-4111-8111-111111111111","replacements":[{"kind":"tool-result","toolUseId":"source-tool","replacement":"source stub"}]}
{"type":"content-replacement","sessionId":"22222222-2222-4222-8222-222222222222","replacements":[{"kind":"tool-result","toolUseId":"leaf-tool","replacement":"leaf stub"}]}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path resume metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), SECOND_ID);
        assert_eq!(
            restored.metadata.content_replacements,
            vec![LegacyContentReplacementRecord::ToolResult {
                tool_use_id: "leaf-tool".to_string(),
                replacement: "leaf stub".to_string(),
            }]
        );
    }

    #[test]
    fn resumable_conversation_with_metadata_restores_file_history_snapshot_chain() {
        let root = temp_root("poem-legacy-project-resume-file-history");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"file-history-snapshot","messageId":"u1","snapshot":{"messageId":"u1","trackedFileBackups":{"src/main.ts":{"backupFileName":"main-v1","version":1,"backupTime":"2026-06-05T00:00:01.000Z"}},"timestamp":"2026-06-05T00:00:02.000Z"},"isSnapshotUpdate":false}
{"type":"assistant","uuid":"dead","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:03.000Z","message":{"role":"assistant","content":"dead branch"}}
{"type":"file-history-snapshot","messageId":"dead","snapshot":{"messageId":"dead","trackedFileBackups":{"src/dead.ts":{"backupFileName":"dead-v1","version":1,"backupTime":"2026-06-05T00:00:04.000Z"}},"timestamp":"2026-06-05T00:00:05.000Z"},"isSnapshotUpdate":false}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
{"type":"file-history-snapshot","messageId":"a1","snapshot":{"messageId":"u1","trackedFileBackups":{"src/main.ts":{"backupFileName":"main-v2","version":2,"backupTime":"2026-06-05T00:01:01.000Z"},"src/deleted.ts":{"backupFileName":null,"version":3,"backupTime":"2026-06-05T00:01:02.000Z"}},"timestamp":"2026-06-05T00:01:03.000Z"},"isSnapshotUpdate":true}
{"type":"file-history-snapshot","messageId":"missing","snapshot":{"messageId":"missing","trackedFileBackups":{"src/missing.ts":{"backupFileName":"missing-v1","version":1,"backupTime":"2026-06-05T00:01:04.000Z"}},"timestamp":"2026-06-05T00:01:05.000Z"},"isSnapshotUpdate":false}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume file history metadata");

        assert_eq!(restored.metadata.file_history_snapshots.len(), 1);
        assert_eq!(
            restored.metadata.file_history_snapshots[0],
            LegacyFileHistorySnapshot {
                message_id: "u1".to_string(),
                tracked_file_backups: [
                    (
                        "src/deleted.ts".to_string(),
                        LegacyFileHistoryBackup {
                            backup_file_name: None,
                            version: 3,
                            backup_time: "2026-06-05T00:01:02.000Z".to_string(),
                        },
                    ),
                    (
                        "src/main.ts".to_string(),
                        LegacyFileHistoryBackup {
                            backup_file_name: Some("main-v2".to_string()),
                            version: 2,
                            backup_time: "2026-06-05T00:01:01.000Z".to_string(),
                        },
                    ),
                ]
                .into_iter()
                .collect(),
                timestamp: "2026-06-05T00:01:03.000Z".to_string(),
            }
        );
    }

    #[test]
    fn resumable_path_metadata_uses_leaf_chain_for_file_history_snapshots() {
        let root = temp_root("poem-legacy-project-resume-path-file-history");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"file-history-snapshot","messageId":"root","snapshot":{"messageId":"root","trackedFileBackups":{"src/root.ts":{"backupFileName":"root-v1","version":1,"backupTime":"2026-06-05T00:00:01.000Z"}},"timestamp":"2026-06-05T00:00:02.000Z"},"isSnapshotUpdate":false}
{"type":"user","uuid":"source-leaf","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"user","content":"source branch"}}
{"type":"file-history-snapshot","messageId":"source-leaf","snapshot":{"messageId":"source-leaf","trackedFileBackups":{"src/source.ts":{"backupFileName":"source-v1","version":1,"backupTime":"2026-06-05T00:01:01.000Z"}},"timestamp":"2026-06-05T00:01:02.000Z"},"isSnapshotUpdate":false}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
{"type":"file-history-snapshot","messageId":"leaf","snapshot":{"messageId":"leaf","trackedFileBackups":{"src/leaf.ts":{"backupFileName":"leaf-v1","version":7,"backupTime":"2026-06-05T00:02:01.000Z"}},"timestamp":"2026-06-05T00:02:02.000Z"},"isSnapshotUpdate":false}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path file history metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), SECOND_ID);
        assert_eq!(restored.metadata.file_history_snapshots.len(), 2);
        assert_eq!(
            restored.metadata.file_history_snapshots[0].message_id,
            "root"
        );
        assert_eq!(
            restored.metadata.file_history_snapshots[1].message_id,
            "leaf"
        );
        assert!(
            restored.metadata.file_history_snapshots[1]
                .tracked_file_backups
                .contains_key("src/leaf.ts")
        );
        assert!(
            !restored
                .metadata
                .file_history_snapshots
                .iter()
                .any(|snapshot| snapshot.message_id == "source-leaf")
        );
    }

    #[test]
    fn resumable_metadata_bridges_legacy_progress_parent_links() {
        let root = temp_root("poem-legacy-project-resume-progress-bridge");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"file-history-snapshot","messageId":"root","snapshot":{"messageId":"root","trackedFileBackups":{"src/root.ts":{"backupFileName":"root-v1","version":1,"backupTime":"2026-06-05T00:00:01.000Z"}},"timestamp":"2026-06-05T00:00:02.000Z"},"isSnapshotUpdate":false}
{"type":"progress","uuid":"p1","parentUuid":"root"}
{"type":"progress","uuid":"p2","parentUuid":"p1"}
{"type":"assistant","uuid":"answer","parentUuid":"p2","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
{"type":"file-history-snapshot","messageId":"answer","snapshot":{"messageId":"answer","trackedFileBackups":{"src/answer.ts":{"backupFileName":"answer-v1","version":2,"backupTime":"2026-06-05T00:01:01.000Z"}},"timestamp":"2026-06-05T00:01:02.000Z"},"isSnapshotUpdate":false}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume progress bridge metadata");

        assert_eq!(restored.conversation.messages.len(), 2);
        assert_eq!(restored.conversation.messages[0].role, MessageRole::User);
        assert_eq!(
            restored.conversation.messages[1].role,
            MessageRole::Assistant
        );
        assert_eq!(restored.metadata.file_history_snapshots.len(), 2);
        assert_eq!(
            restored.metadata.file_history_snapshots[0].message_id,
            "root"
        );
        assert_eq!(
            restored.metadata.file_history_snapshots[1].message_id,
            "answer"
        );
    }

    #[test]
    fn resumable_conversation_with_metadata_restores_attribution_snapshot_chain() {
        let root = temp_root("poem-legacy-project-resume-attribution");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"attribution-snapshot","messageId":"u1","surface":"cli","fileStates":{"src/main.ts":{"contentHash":"hash-v1","poemaiContribution":11,"mtime":1717560000000}},"promptCount":1,"promptCountAtLastCommit":0,"permissionPromptCount":2,"permissionPromptCountAtLastCommit":1,"escapeCount":3,"escapeCountAtLastCommit":2}
{"type":"assistant","uuid":"dead","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:03.000Z","message":{"role":"assistant","content":"dead branch"}}
{"type":"attribution-snapshot","messageId":"dead","surface":"cli","fileStates":{"src/dead.ts":{"contentHash":"dead-hash","poemaiContribution":99,"mtime":1717560000100}},"promptCount":99}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
{"type":"attribution-snapshot","messageId":"a1","surface":"ide","fileStates":{"src/main.ts":{"contentHash":"hash-v2","poemaiContribution":17,"mtime":1717560000200},"src/other.ts":{"contentHash":"other-hash","poemaiContribution":5,"mtime":1717560000300}},"promptCount":4,"promptCountAtLastCommit":1,"permissionPromptCount":6,"permissionPromptCountAtLastCommit":2,"escapeCount":8,"escapeCountAtLastCommit":3}
{"type":"attribution-snapshot","messageId":"missing","surface":"cli","fileStates":{"src/missing.ts":{"contentHash":"missing-hash","poemaiContribution":1,"mtime":1717560000400}},"promptCount":5}
{"type":"attribution-snapshot","messageId":"dead","surface":"ide","fileStates":{"src/dead.ts":{"contentHash":"dead-hash-new","poemaiContribution":100,"mtime":1717560000500}},"promptCount":100}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume attribution metadata");

        assert_eq!(restored.metadata.attribution_snapshots.len(), 4);
        assert_eq!(restored.metadata.attribution_snapshots[0].message_id, "u1");
        assert_eq!(restored.metadata.attribution_snapshots[0].surface, "cli");
        assert_eq!(
            restored.metadata.attribution_snapshots[0]
                .file_states
                .get("src/main.ts")
                .expect("main attribution"),
            &LegacyFileAttributionState {
                content_hash: "hash-v1".to_string(),
                poemai_contribution: 11,
                mtime: serde_json::Number::from(1717560000000_u64),
            }
        );

        let latest = restored
            .metadata
            .attribution_snapshots
            .iter()
            .find(|snapshot| snapshot.message_id == "a1")
            .expect("latest attribution snapshot");
        assert_eq!(latest.message_id, "a1");
        assert_eq!(latest.surface, "ide");
        assert_eq!(latest.prompt_count, Some(4));
        assert_eq!(latest.prompt_count_at_last_commit, Some(1));
        assert_eq!(latest.permission_prompt_count, Some(6));
        assert_eq!(latest.permission_prompt_count_at_last_commit, Some(2));
        assert_eq!(latest.escape_count, Some(8));
        assert_eq!(latest.escape_count_at_last_commit, Some(3));
        assert_eq!(
            latest
                .file_states
                .get("src/other.ts")
                .expect("other attribution")
                .poemai_contribution,
            5
        );
        assert_eq!(
            restored.metadata.attribution_snapshots[1].message_id,
            "dead"
        );
        assert_eq!(
            restored.metadata.attribution_snapshots[1].prompt_count,
            Some(100)
        );
        assert_eq!(
            restored.metadata.attribution_snapshots[3].message_id,
            "missing"
        );
    }

    #[test]
    fn resumable_path_metadata_keeps_all_attribution_snapshots_like_ts() {
        let root = temp_root("poem-legacy-project-resume-path-attribution");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"attribution-snapshot","messageId":"root","surface":"cli","fileStates":{"src/root.ts":{"contentHash":"root-hash","poemaiContribution":1,"mtime":1717560000000}},"promptCount":1}
{"type":"user","uuid":"source-leaf","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"user","content":"source branch"}}
{"type":"attribution-snapshot","messageId":"source-leaf","surface":"cli","fileStates":{"src/source.ts":{"contentHash":"source-hash","poemaiContribution":2,"mtime":1717560000100}},"promptCount":2}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
{"type":"attribution-snapshot","messageId":"leaf","surface":"api","fileStates":{"src/leaf.ts":{"contentHash":"leaf-hash","poemaiContribution":7,"mtime":1717560000200}},"promptCount":3}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path attribution metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), SECOND_ID);
        assert_eq!(restored.metadata.attribution_snapshots.len(), 3);
        assert_eq!(
            restored.metadata.attribution_snapshots[0].message_id,
            "root"
        );
        assert_eq!(
            restored.metadata.attribution_snapshots[1].message_id,
            "source-leaf"
        );
        assert_eq!(
            restored.metadata.attribution_snapshots[2].message_id,
            "leaf"
        );
        assert_eq!(restored.metadata.attribution_snapshots[2].surface, "api");
        assert!(
            restored.metadata.attribution_snapshots[2]
                .file_states
                .contains_key("src/leaf.ts")
        );
    }

    #[test]
    fn resumable_conversation_with_metadata_restores_context_collapse_entries() {
        let root = temp_root("poem-legacy-project-resume-context-collapse");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"marble-origami-commit","sessionId":"22222222-2222-4222-8222-222222222222","collapseId":"0000000000000099","summaryUuid":"other-summary","summaryContent":"<collapsed id=\"99\">other</collapsed>","summary":"other","firstArchivedUuid":"other-first","lastArchivedUuid":"other-last"}
{"type":"marble-origami-commit","sessionId":"11111111-1111-4111-8111-111111111111","collapseId":"0000000000000001","summaryUuid":"summary-1","summaryContent":"<collapsed id=\"1\">first</collapsed>","summary":"first","firstArchivedUuid":"u1","lastArchivedUuid":"a1"}
{"type":"marble-origami-snapshot","sessionId":"11111111-1111-4111-8111-111111111111","staged":[{"startUuid":"u1","endUuid":"a1","summary":"old staged","risk":0.25,"stagedAt":1000}],"armed":true,"lastSpawnTokens":120}
{"type":"marble-origami-commit","sessionId":"11111111-1111-4111-8111-111111111111","collapseId":"0000000000000002","summaryUuid":"summary-2","summaryContent":"<collapsed id=\"2\">second</collapsed>","summary":"second","firstArchivedUuid":"u2","lastArchivedUuid":"a2"}
{"type":"marble-origami-snapshot","sessionId":"22222222-2222-4222-8222-222222222222","staged":[{"startUuid":"other-start","endUuid":"other-end","summary":"other staged","risk":1,"stagedAt":2000}],"armed":false,"lastSpawnTokens":250}
{"type":"marble-origami-snapshot","sessionId":"11111111-1111-4111-8111-111111111111","staged":[{"startUuid":"u2","endUuid":"a2","summary":"new staged","risk":0.75,"stagedAt":3000}],"armed":false,"lastSpawnTokens":450}
{"type":"assistant","uuid":"a2","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume context collapse metadata");

        assert_eq!(restored.metadata.context_collapse_commits.len(), 2);
        assert_eq!(
            restored.metadata.context_collapse_commits[0],
            LegacyContextCollapseCommitEntry {
                collapse_id: "0000000000000001".to_string(),
                summary_uuid: "summary-1".to_string(),
                summary_content: r#"<collapsed id="1">first</collapsed>"#.to_string(),
                summary: "first".to_string(),
                first_archived_uuid: "u1".to_string(),
                last_archived_uuid: "a1".to_string(),
            }
        );
        assert_eq!(
            restored.metadata.context_collapse_commits[1].collapse_id,
            "0000000000000002"
        );
        let snapshot = restored
            .metadata
            .context_collapse_snapshot
            .expect("last snapshot");
        assert!(!snapshot.armed);
        assert_eq!(snapshot.last_spawn_tokens.as_u64(), Some(450));
        assert_eq!(snapshot.staged.len(), 1);
        assert_eq!(snapshot.staged[0].start_uuid, "u2");
        assert_eq!(snapshot.staged[0].end_uuid, "a2");
        assert_eq!(snapshot.staged[0].summary, "new staged");
        assert_eq!(snapshot.staged[0].risk.as_f64(), Some(0.75));
        assert_eq!(snapshot.staged[0].staged_at.as_u64(), Some(3000));
    }

    #[test]
    fn resumable_conversation_with_metadata_discards_precompact_context_collapse_entries() {
        let root = temp_root("poem-legacy-project-resume-context-collapse-compact");
        let store = LegacyProjectSessionStore::new(&root);
        let cwd = PathBuf::from("D:/repo");
        let session_id = SessionId::new(FIRST_ID).unwrap();
        let path = store.transcript_path(&cwd, &session_id);
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
{"type":"marble-origami-commit","sessionId":"11111111-1111-4111-8111-111111111111","collapseId":"0000000000000001","summaryUuid":"old-summary","summaryContent":"<collapsed id=\"1\">old</collapsed>","summary":"old","firstArchivedUuid":"old-first","lastArchivedUuid":"old-last"}
{"type":"marble-origami-snapshot","sessionId":"11111111-1111-4111-8111-111111111111","staged":[{"startUuid":"old-start","endUuid":"old-end","summary":"old staged","risk":0.1,"stagedAt":1000}],"armed":true,"lastSpawnTokens":120}
{"type":"system","uuid":"compact","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","subtype":"compact_boundary","content":"Conversation compacted"}
{"type":"marble-origami-commit","sessionId":"11111111-1111-4111-8111-111111111111","collapseId":"0000000000000002","summaryUuid":"new-summary","summaryContent":"<collapsed id=\"2\">new</collapsed>","summary":"new","firstArchivedUuid":"new-first","lastArchivedUuid":"new-last"}
{"type":"marble-origami-snapshot","sessionId":"11111111-1111-4111-8111-111111111111","staged":[{"startUuid":"new-start","endUuid":"new-end","summary":"new staged","risk":0.9,"stagedAt":2000}],"armed":false,"lastSpawnTokens":450}
{"type":"assistant","uuid":"a1","parentUuid":"compact","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"assistant","content":"done"}}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata(&cwd, &session_id)
            .expect("resume compacted context collapse metadata");

        assert_eq!(restored.metadata.context_collapse_commits.len(), 1);
        assert_eq!(
            restored.metadata.context_collapse_commits[0].collapse_id,
            "0000000000000002"
        );
        assert_eq!(
            restored.metadata.context_collapse_commits[0].summary_uuid,
            "new-summary"
        );
        let snapshot = restored
            .metadata
            .context_collapse_snapshot
            .expect("post-compact snapshot");
        assert!(!snapshot.armed);
        assert_eq!(snapshot.last_spawn_tokens.as_u64(), Some(450));
        assert_eq!(snapshot.staged.len(), 1);
        assert_eq!(snapshot.staged[0].start_uuid, "new-start");
        assert_eq!(snapshot.staged[0].end_uuid, "new-end");
    }

    #[test]
    fn resumable_path_metadata_uses_leaf_session_for_context_collapse_entries() {
        let root = temp_root("poem-legacy-project-resume-path-context-collapse");
        let store = LegacyProjectSessionStore::new(&root);
        let path = root.join("external-session.jsonl");
        write_jsonl(
            &path,
            r#"
{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"source root"}}
{"type":"user","uuid":"leaf","parentUuid":"root","sessionId":"22222222-2222-4222-8222-222222222222","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"fork leaf"}}
{"type":"marble-origami-commit","sessionId":"11111111-1111-4111-8111-111111111111","collapseId":"0000000000000001","summaryUuid":"source-summary","summaryContent":"<collapsed id=\"1\">source</collapsed>","summary":"source","firstArchivedUuid":"source-first","lastArchivedUuid":"source-last"}
{"type":"marble-origami-commit","sessionId":"22222222-2222-4222-8222-222222222222","collapseId":"0000000000000002","summaryUuid":"leaf-summary","summaryContent":"<collapsed id=\"2\">leaf</collapsed>","summary":"leaf","firstArchivedUuid":"leaf-first","lastArchivedUuid":"leaf-last"}
{"type":"marble-origami-snapshot","sessionId":"11111111-1111-4111-8111-111111111111","staged":[{"startUuid":"source-start","endUuid":"source-end","summary":"source staged","risk":0.1,"stagedAt":10}],"armed":true,"lastSpawnTokens":20}
{"type":"marble-origami-snapshot","sessionId":"22222222-2222-4222-8222-222222222222","staged":[{"startUuid":"leaf-start","endUuid":"leaf-end","summary":"leaf staged","risk":0.9,"stagedAt":30}],"armed":false,"lastSpawnTokens":40}
"#,
        );

        let restored = store
            .load_resumable_conversation_with_metadata_from_path(&path, None)
            .expect("path context collapse metadata");

        assert_eq!(restored.session_id.as_ref().unwrap().as_str(), SECOND_ID);
        assert_eq!(restored.metadata.context_collapse_commits.len(), 1);
        assert_eq!(
            restored.metadata.context_collapse_commits[0].summary_uuid,
            "leaf-summary"
        );
        let snapshot = restored
            .metadata
            .context_collapse_snapshot
            .expect("leaf snapshot");
        assert_eq!(snapshot.staged[0].start_uuid, "leaf-start");
        assert_eq!(snapshot.staged[0].end_uuid, "leaf-end");
        assert_eq!(snapshot.staged[0].risk.as_f64(), Some(0.9));
        assert_eq!(snapshot.last_spawn_tokens.as_u64(), Some(40));
    }
}
