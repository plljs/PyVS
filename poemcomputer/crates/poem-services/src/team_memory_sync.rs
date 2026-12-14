//! 团队记忆同步服务。
//!
//! 本模块对齐 TS `services/teamMemorySync/`，提供团队记忆同步功能。

use crate::oauth::OAuthService;
use poem_memory::TeamMemoryPaths;
use poem_security::secret_scan::CuratedSecretScanner;
use poem_utils::git::github_repo_from_remote_url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// 单个团队记忆条目的最大 UTF-8 字节数。
///
/// TS `services/teamMemorySync/index.ts` 使用相同上限在上传和拉取落盘前跳过超大条目。
pub const MAX_ENTRY_SIZE_BYTES: usize = 250_000;

/// 单次 PUT 请求体的软上限字节数。
///
/// TS `batchDeltaByBytes()` 使用该值把 delta 拆成多个 upsert 批次，避免 API gateway body-size 限制。
pub const MAX_PUT_BODY_BYTES: usize = 200_000;

/// TS `MAX_CONFLICT_RETRIES`。
pub const MAX_CONFLICT_RETRIES: usize = 2;

/// TS `MAX_RETRIES` for fetch retry wrapper.
pub const MAX_RETRIES: usize = 3;

/// TS `TEAM_MEMORY_SYNC_TIMEOUT_MS`。
pub const TEAM_MEMORY_SYNC_TIMEOUT_MS: u64 = 30_000;

/// TS `POEM_AI_INFERENCE_SCOPE`。
pub const POEM_AI_INFERENCE_SCOPE: &str = "user:inference";

/// TS `POEM_AI_PROFILE_SCOPE`。
pub const POEM_AI_PROFILE_SCOPE: &str = "user:profile";

/// TS `OAUTH_BETA_HEADER`。
pub const OAUTH_BETA_HEADER: &str = "oauth-2025-04-20";

const BASE_RETRY_DELAY_MS: u64 = 500;
const MAX_RETRY_DELAY_MS: u64 = 32_000;

/// 权限级别。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionLevel {
    /// 只读。
    Read,
    /// 读写。
    ReadWrite,
    /// 管理员。
    Admin,
}

/// 团队成员。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamMember {
    /// 成员 ID。
    pub id: String,
    /// 成员名称。
    pub name: String,
    /// 权限级别。
    pub permission: PermissionLevel,
    /// 是否活跃。
    pub active: bool,
}

/// 合并策略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeStrategy {
    /// 使用最新版本。
    Latest,
    /// 使用本地版本。
    Local,
    /// 使用远程版本。
    Remote,
    /// 手动合并。
    Manual,
}

/// 团队记忆条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamMemoryEntry {
    /// 键。
    pub key: String,
    /// 值。
    pub value: String,
    /// 作者。
    pub author: String,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// 版本。
    pub version: u64,
    /// 标签。
    pub tags: Vec<String>,
    /// 是否共享。
    pub shared: bool,
}

/// 秘密扫描结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretScanResult {
    /// 是否包含秘密。
    pub has_secrets: bool,
    /// 秘密类型。
    pub secret_types: Vec<String>,
    /// 建议。
    pub suggestions: Vec<String>,
    /// 风险级别（0-10）。
    pub risk_level: u8,
}

/// 因包含 secret 被跳过的团队记忆文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedSecretFile {
    /// 相对团队记忆目录的路径。
    pub path: String,
    /// 高置信规则 ID。
    pub rule_id: String,
    /// 展示标签。
    pub label: String,
}

/// 本地团队记忆读取结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalTeamMemoryRead {
    /// 可上传的本地条目。
    pub entries: HashMap<String, String>,
    /// 因 secret 被跳过的条目。
    pub skipped_secrets: Vec<SkippedSecretFile>,
    /// 因超过单条大小上限被跳过的条目数。
    pub skipped_oversized: usize,
}

/// 团队记忆路径校验错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathTraversalError {
    message: String,
}

impl PathTraversalError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-services team_memory_sync 路径子范围 0xP0014015。
    pub fn error_code(&self) -> &'static str {
        "0xP0014015"
    }
}

impl std::fmt::Display for PathTraversalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.error_code(), self.message)
    }
}

impl std::error::Error for PathTraversalError {}

/// 团队记忆同步配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamMemorySyncConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 是否启用秘密扫描。
    pub secret_scan: bool,
    /// 合并策略。
    pub merge_strategy: MergeStrategy,
    /// 是否启用版本控制。
    pub versioning: bool,
    /// 最大条目数。
    pub max_entries: usize,
}

impl Default for TeamMemorySyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            secret_scan: true,
            merge_strategy: MergeStrategy::Latest,
            versioning: true,
            max_entries: 1000,
        }
    }
}

/// 同步结果。
#[derive(Debug, Clone)]
pub struct SyncResult {
    /// 新增数。
    pub added: usize,
    /// 更新数。
    pub updated: usize,
    /// 冲突数。
    pub conflicts: usize,
    /// 跳过数（无权限）。
    pub skipped: usize,
    /// 因检测到 secret 跳过的条目数。
    pub skipped_secrets: usize,
    /// 因超过单条大小上限跳过的条目数。
    pub skipped_oversized: usize,
}

/// 上传错误分类。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TeamMemoryUploadErrorType {
    /// 认证失败。
    Auth,
    /// 请求超时。
    Timeout,
    /// 网络错误。
    Network,
    /// 未知错误。
    Unknown,
}

/// 服务端结构化“条目过多”错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryTooManyEntries {
    /// 服务端错误码。
    pub error_code: String,
    /// 服务端允许的最大条目数。
    pub max_entries: usize,
    /// 本次请求合并后会达到的条目数。
    pub received_entries: usize,
}

/// 上传结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryUploadResult {
    /// 是否成功。
    pub success: bool,
    /// 成功响应返回的 checksum。
    pub checksum: Option<String>,
    /// 成功响应返回的最后修改时间。
    pub last_modified: Option<String>,
    /// 是否是 412 冲突。
    pub conflict: bool,
    /// 错误消息。
    pub error: Option<String>,
    /// 错误分类。
    pub error_type: Option<TeamMemoryUploadErrorType>,
    /// HTTP 状态码。
    pub http_status: Option<u16>,
    /// 结构化 413 的错误码。
    pub server_error_code: Option<String>,
    /// 结构化 413 的服务端最大条目数。
    pub server_max_entries: Option<usize>,
    /// 结构化 413 的服务端接收条目数。
    pub server_received_entries: Option<usize>,
}

/// 轻量级服务端 hash probe 结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryHashesResult {
    /// 是否成功。
    pub success: bool,
    /// 服务端 checksum/ETag。
    pub checksum: Option<String>,
    /// 每个 key 的内容 hash。
    pub entry_checksums: Option<HashMap<String, String>>,
    /// 错误消息。
    pub error: Option<String>,
}

/// team memory 服务端数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMemoryData {
    /// organization id。
    pub organization_id: String,
    /// repo slug。
    pub repo: String,
    /// 服务端版本。
    pub version: u64,
    /// ISO 8601 lastModified。
    pub last_modified: String,
    /// 服务端 checksum/ETag。
    pub checksum: String,
    /// flat key-value 内容。
    pub entries: HashMap<String, String>,
    /// 可选 per-key checksums，老服务端可能缺失。
    pub entry_checksums: Option<HashMap<String, String>>,
}

/// TS 服务端返回的 content 部分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemoryContentData {
    /// flat entries。
    pub entries: HashMap<String, String>,
    /// 每个条目的内容 hash。
    #[serde(default)]
    pub entry_checksums: HashMap<String, String>,
}

/// TS 服务端返回的 team memory 响应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemoryResponseData {
    /// organization id。
    pub organization_id: String,
    /// repo slug。
    pub repo: String,
    /// 服务端版本。
    pub version: u64,
    /// ISO 8601 lastModified。
    pub last_modified: String,
    /// 服务端 checksum。
    pub checksum: String,
    /// 嵌套 content。
    pub content: TeamMemoryContentData,
}

impl TeamMemoryResponseData {
    /// 转换成内部 flat 表示。
    pub fn into_team_memory_data(self) -> TeamMemoryData {
        let entry_checksums = if self.content.entry_checksums.is_empty() {
            None
        } else {
            Some(self.content.entry_checksums)
        };
        TeamMemoryData {
            organization_id: self.organization_id,
            repo: self.repo,
            version: self.version,
            last_modified: self.last_modified,
            checksum: self.checksum,
            entries: self.content.entries,
            entry_checksums,
        }
    }
}

/// fetch/pull 的远端结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryFetchResult {
    /// 是否成功。
    pub success: bool,
    /// 成功响应数据。
    pub data: Option<TeamMemoryData>,
    /// 404/no remote data。
    pub is_empty: bool,
    /// 304/not modified。
    pub not_modified: bool,
    /// 响应 checksum/ETag。
    pub checksum: Option<String>,
    /// 错误消息。
    pub error: Option<String>,
    /// 是否跳过重试。
    pub skip_retry: bool,
    /// 错误分类。
    pub error_type: Option<String>,
    /// HTTP 状态码。
    pub http_status: Option<u16>,
}

impl TeamMemoryFetchResult {
    /// 构造 200 数据响应。
    pub fn data(data: TeamMemoryData) -> Self {
        let checksum = Some(data.checksum.clone());
        Self {
            success: true,
            data: Some(data),
            is_empty: false,
            not_modified: false,
            checksum,
            error: None,
            skip_retry: false,
            error_type: None,
            http_status: Some(200),
        }
    }

    /// 构造 304 未变化响应。
    pub fn not_modified(checksum: Option<String>) -> Self {
        Self {
            success: true,
            data: None,
            is_empty: false,
            not_modified: true,
            checksum,
            error: None,
            skip_retry: false,
            error_type: None,
            http_status: Some(304),
        }
    }

    /// 构造 404 空远端响应。
    pub fn empty() -> Self {
        Self {
            success: true,
            data: None,
            is_empty: true,
            not_modified: false,
            checksum: None,
            error: None,
            skip_retry: false,
            error_type: None,
            http_status: Some(404),
        }
    }

    /// 构造失败响应。
    pub fn failure(error: impl Into<String>, error_type: impl Into<String>) -> Self {
        Self {
            success: false,
            data: None,
            is_empty: false,
            not_modified: false,
            checksum: None,
            error: Some(error.into()),
            skip_retry: false,
            error_type: Some(error_type.into()),
            http_status: None,
        }
    }

    fn failure_with_status(
        error: impl Into<String>,
        error_type: impl Into<String>,
        http_status: Option<u16>,
        skip_retry: bool,
    ) -> Self {
        Self {
            success: false,
            data: None,
            is_empty: false,
            not_modified: false,
            checksum: None,
            error: Some(error.into()),
            skip_retry,
            error_type: Some(error_type.into()),
            http_status,
        }
    }
}

/// pull 结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryPullResult {
    /// 是否成功。
    pub success: bool,
    /// 实际写入文件数。
    pub files_written: usize,
    /// 服务端返回的 entry 数量。
    pub entry_count: usize,
    /// 是否 304 未变化。
    pub not_modified: bool,
    /// 错误消息。
    pub error: Option<String>,
}

impl TeamMemoryPullResult {
    fn success(files_written: usize, entry_count: usize, not_modified: bool) -> Self {
        Self {
            success: true,
            files_written,
            entry_count,
            not_modified,
            error: None,
        }
    }

    fn failure(error: impl Into<String>) -> Self {
        Self {
            success: false,
            files_written: 0,
            entry_count: 0,
            not_modified: false,
            error: Some(error.into()),
        }
    }
}

/// 双向同步结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryBidirectionalSyncResult {
    /// 是否成功。
    pub success: bool,
    /// pull 阶段写入的文件数。
    pub files_pulled: usize,
    /// push 阶段上传的文件数。
    pub files_pushed: usize,
    /// 错误消息。
    pub error: Option<String>,
}

impl TeamMemoryBidirectionalSyncResult {
    fn success(files_pulled: usize, files_pushed: usize) -> Self {
        Self {
            success: true,
            files_pulled,
            files_pushed,
            error: None,
        }
    }

    fn failure(files_pulled: usize, error: impl Into<String>) -> Self {
        Self {
            success: false,
            files_pulled,
            files_pushed: 0,
            error: Some(error.into()),
        }
    }
}

/// TS 公共 API 层的 push 结果。
///
/// 底层 `TeamMemoryPushResult` 使用上传错误枚举；公共层需要保留 TS 的
/// `no_oauth`/`no_repo` 等字符串错误类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryPublicPushResult {
    /// 是否成功。
    pub success: bool,
    /// 已上传文件数。
    pub files_uploaded: usize,
    /// 成功响应 checksum。
    pub checksum: Option<String>,
    /// 是否遇到冲突。
    pub conflict: bool,
    /// 错误消息。
    pub error: Option<String>,
    /// TS 风格错误类型。
    pub error_type: Option<String>,
    /// HTTP 状态码。
    pub http_status: Option<u16>,
    /// 冲突重试次数。
    pub conflict_retries: usize,
    /// PUT 批次数，仅多批时记录。
    pub put_batches: Option<usize>,
    /// 结构化 413 的错误码。
    pub server_error_code: Option<String>,
    /// 结构化 413 的服务端最大条目数。
    pub server_max_entries: Option<usize>,
    /// 结构化 413 的服务端接收条目数。
    pub server_received_entries: Option<usize>,
    /// 因 secret 跳过的文件。
    pub skipped_secrets: Vec<SkippedSecretFile>,
}

impl TeamMemoryPublicPushResult {
    fn from_push_result(result: TeamMemoryPushResult) -> Self {
        Self {
            success: result.success,
            files_uploaded: result.files_uploaded,
            checksum: result.checksum,
            conflict: result.conflict,
            error: result.error,
            error_type: result.error_type.map(|error_type| match error_type {
                TeamMemoryUploadErrorType::Auth => "auth".to_string(),
                TeamMemoryUploadErrorType::Timeout => "timeout".to_string(),
                TeamMemoryUploadErrorType::Network => "network".to_string(),
                TeamMemoryUploadErrorType::Unknown => "unknown".to_string(),
            }),
            http_status: result.http_status,
            conflict_retries: result.conflict_retries,
            put_batches: result.put_batches,
            server_error_code: result.server_error_code,
            server_max_entries: result.server_max_entries,
            server_received_entries: result.server_received_entries,
            skipped_secrets: result.skipped_secrets,
        }
    }

    fn failure(error: impl Into<String>, error_type: impl Into<String>) -> Self {
        Self {
            success: false,
            files_uploaded: 0,
            checksum: None,
            conflict: false,
            error: Some(error.into()),
            error_type: Some(error_type.into()),
            http_status: None,
            conflict_retries: 0,
            put_batches: None,
            server_error_code: None,
            server_max_entries: None,
            server_received_entries: None,
            skipped_secrets: Vec::new(),
        }
    }
}

/// TS `logPull()` 对应的 telemetry 事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryPullTelemetry {
    /// 是否成功。
    pub success: bool,
    /// 写入文件数。
    pub files_written: usize,
    /// 是否 304 未变化。
    pub not_modified: bool,
    /// 错误类型。
    pub error_type: Option<String>,
    /// HTTP 状态码。
    pub status: Option<u16>,
    /// 同步耗时毫秒。
    pub duration_ms: u64,
}

impl TeamMemoryPullTelemetry {
    fn success(files_written: usize, not_modified: bool, duration_ms: u64) -> Self {
        Self {
            success: true,
            files_written,
            not_modified,
            error_type: None,
            status: None,
            duration_ms,
        }
    }

    fn failure(error_type: impl Into<String>, status: Option<u16>, duration_ms: u64) -> Self {
        Self {
            success: false,
            files_written: 0,
            not_modified: false,
            error_type: Some(error_type.into()),
            status,
            duration_ms,
        }
    }
}

/// TS `logPush()` 对应的 telemetry 事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryPushTelemetry {
    /// 是否成功。
    pub success: bool,
    /// 上传文件数。
    pub files_uploaded: usize,
    /// 是否遇到冲突。
    pub conflict: bool,
    /// 冲突重试次数。
    pub conflict_retries: usize,
    /// 错误类型。
    pub error_type: Option<String>,
    /// HTTP 状态码。
    pub status: Option<u16>,
    /// PUT 批次数，仅多批时记录。
    pub put_batches: Option<usize>,
    /// 结构化 413 的错误码。
    pub error_code: Option<String>,
    /// 结构化 413 的服务端最大条目数。
    pub server_max_entries: Option<usize>,
    /// 结构化 413 的服务端接收条目数。
    pub server_received_entries: Option<usize>,
    /// 同步耗时毫秒。
    pub duration_ms: u64,
}

impl TeamMemoryPushTelemetry {
    fn from_public_result(result: &TeamMemoryPublicPushResult, duration_ms: u64) -> Self {
        Self {
            success: result.success,
            files_uploaded: result.files_uploaded,
            conflict: result.conflict,
            conflict_retries: result.conflict_retries,
            error_type: result.error_type.clone(),
            status: result.http_status,
            put_batches: result.put_batches,
            error_code: result.server_error_code.clone(),
            server_max_entries: result.server_max_entries,
            server_received_entries: result.server_received_entries,
            duration_ms,
        }
    }
}

/// TS `tengu_team_mem_sync_started` 对应的 watcher 启动事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryWatcherStartedTelemetry {
    /// 初始 pull 是否成功。
    pub initial_pull_success: bool,
    /// 初始 pull 写入的文件数。
    pub initial_files_pulled: usize,
    /// 文件 watcher 是否已启动。
    pub watcher_started: bool,
    /// 服务端是否已有 team memory 内容。
    pub server_has_content: bool,
}

/// TS `tengu_team_mem_push_suppressed` 对应的 watcher 抑制事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryWatcherSuppressedTelemetry {
    /// 抑制原因，例如 `no_oauth` 或 `http_413`。
    pub reason: String,
    /// 如果来自 HTTP 响应，则记录状态码。
    pub status: Option<u16>,
}

/// telemetry 计时器。
pub trait TeamMemoryTelemetryClock {
    /// 当前毫秒时间戳，调用方只依赖差值。
    fn now_ms(&mut self) -> u64;
}

/// 基于 `Instant` 的默认计时器。
#[derive(Debug)]
pub struct InstantTeamMemoryTelemetryClock {
    start: Instant,
}

impl Default for InstantTeamMemoryTelemetryClock {
    fn default() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl TeamMemoryTelemetryClock for InstantTeamMemoryTelemetryClock {
    fn now_ms(&mut self) -> u64 {
        self.start
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}

/// TS watcher debounce 延迟。
pub const TEAM_MEMORY_WATCHER_DEBOUNCE_MS: u64 = 2_000;

/// watcher 触发原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamMemoryWatcherEvent {
    /// 文件新增或修改。
    Write,
    /// 文件删除，可能是 too-many-entries 的恢复动作。
    Unlink,
    /// fs.watch 无 filename 或无法区分的普通变更。
    Unknown,
}

/// watcher 状态机要求宿主执行的动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamMemoryWatcherAction {
    /// 安排/重置 debounce timer。
    ArmDebounce { delay_ms: u64 },
    /// 取消 debounce timer。
    ClearDebounce,
    /// 立即执行 push。
    ExecutePush,
    /// 关闭底层文件 watcher。
    CloseWatcher,
    /// 记录 push 被永久失败抑制。
    LogPushSuppressed { reason: String, status: Option<u16> },
    /// 记录 unlink 清除了抑制。
    LogSuppressionCleared { reason: String },
}

/// TS watcher 的平台无关状态机核心。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TeamMemoryWatcherState {
    /// 是否已拥有 watcher sync state。
    pub has_sync_state: bool,
    /// debounce timer 是否存在。
    pub debounce_armed: bool,
    /// push 是否正在执行。
    pub push_in_progress: bool,
    /// 是否有等待推送的本地变化。
    pub has_pending_changes: bool,
    /// watcher 是否已启动或尝试启动。
    pub watcher_started: bool,
    /// 永久失败后的抑制原因。
    pub push_suppressed_reason: Option<String>,
}

impl TeamMemoryWatcherState {
    /// 创建 watcher state，等价 TS `createSyncState()` 后 watcher 持有状态。
    pub fn started() -> Self {
        Self {
            has_sync_state: true,
            watcher_started: true,
            ..Self::default()
        }
    }

    /// 判断 push 失败是否是永久失败。
    pub fn is_permanent_failure(result: &TeamMemoryPublicPushResult) -> bool {
        if matches!(result.error_type.as_deref(), Some("no_oauth" | "no_repo")) {
            return true;
        }
        if let Some(status) = result.http_status {
            return (400..500).contains(&status) && status != 409 && status != 429;
        }
        false
    }

    /// 处理文件 watcher 事件。
    pub fn on_file_event(&mut self, event: TeamMemoryWatcherEvent) -> Vec<TeamMemoryWatcherAction> {
        if self.push_suppressed_reason.is_some() {
            if event == TeamMemoryWatcherEvent::Unlink {
                let reason = self.push_suppressed_reason.take().unwrap_or_default();
                let mut actions = vec![TeamMemoryWatcherAction::LogSuppressionCleared { reason }];
                actions.extend(self.schedule_push());
                return actions;
            }
            return Vec::new();
        }
        self.schedule_push()
    }

    /// PostToolUse 显式通知 team memory 文件已写。
    pub fn notify_write(&mut self) -> Vec<TeamMemoryWatcherAction> {
        if !self.has_sync_state {
            return Vec::new();
        }
        self.schedule_push()
    }

    /// debounce timer 到期。
    pub fn on_debounce_elapsed(&mut self) -> Vec<TeamMemoryWatcherAction> {
        self.debounce_armed = false;
        if self.push_in_progress {
            return self.schedule_push();
        }
        vec![TeamMemoryWatcherAction::ExecutePush]
    }

    /// push 开始执行。
    pub fn on_push_started(&mut self) {
        self.push_in_progress = true;
    }

    /// push 完成。
    pub fn on_push_finished(
        &mut self,
        result: &TeamMemoryPublicPushResult,
    ) -> Vec<TeamMemoryWatcherAction> {
        self.push_in_progress = false;
        if result.success {
            self.has_pending_changes = false;
            return Vec::new();
        }
        if Self::is_permanent_failure(result) && self.push_suppressed_reason.is_none() {
            let reason = result
                .http_status
                .map(|status| format!("http_{status}"))
                .or_else(|| result.error_type.clone())
                .unwrap_or_else(|| "unknown".to_string());
            self.push_suppressed_reason = Some(reason.clone());
            return vec![TeamMemoryWatcherAction::LogPushSuppressed {
                reason,
                status: result.http_status,
            }];
        }
        Vec::new()
    }

    /// 停止 watcher，取消 timer、关闭文件 watcher，并按 TS 语义尽力 flush。
    pub fn stop(&mut self) -> Vec<TeamMemoryWatcherAction> {
        let mut actions = Vec::new();
        if self.debounce_armed {
            self.debounce_armed = false;
            actions.push(TeamMemoryWatcherAction::ClearDebounce);
        }
        if self.watcher_started {
            self.watcher_started = false;
            actions.push(TeamMemoryWatcherAction::CloseWatcher);
        }
        if self.has_pending_changes && self.has_sync_state && self.push_suppressed_reason.is_none()
        {
            actions.push(TeamMemoryWatcherAction::ExecutePush);
        }
        actions
    }

    fn schedule_push(&mut self) -> Vec<TeamMemoryWatcherAction> {
        if self.push_suppressed_reason.is_some() {
            return Vec::new();
        }
        self.has_pending_changes = true;
        self.debounce_armed = true;
        vec![TeamMemoryWatcherAction::ArmDebounce {
            delay_ms: TEAM_MEMORY_WATCHER_DEBOUNCE_MS,
        }]
    }
}

/// team memory 公共 API 的可注入副作用。
///
/// TS 版本直接调用 analytics 和 `clearMemoryFileCaches()`；Rust 迁移阶段用 trait
/// 承载这些边界，便于测试且避免在同步核心里伪造全局运行时。
pub trait TeamMemorySideEffects {
    /// 记录 pull telemetry。
    fn log_pull(&mut self, event: TeamMemoryPullTelemetry);
    /// 记录 push telemetry。
    fn log_push(&mut self, event: TeamMemoryPushTelemetry);
    /// 记录 watcher 启动 telemetry。
    fn log_watcher_started(&mut self, _event: TeamMemoryWatcherStartedTelemetry) {}
    /// 记录 watcher 永久失败抑制 telemetry。
    fn log_watcher_push_suppressed(&mut self, _event: TeamMemoryWatcherSuppressedTelemetry) {}
    /// 记录 unlink 清除 watcher 抑制，默认仅作为 debug 边界。
    fn log_watcher_suppression_cleared(&mut self, _reason: String) {}
    /// pull 写入本地文件后清理 memory file cache。
    fn clear_memory_file_caches(&mut self);
}

/// 空 side effects，用于保持现有调用方无需接入 analytics runtime。
#[derive(Debug, Default)]
pub struct NoopTeamMemorySideEffects;

impl TeamMemorySideEffects for NoopTeamMemorySideEffects {
    fn log_pull(&mut self, _event: TeamMemoryPullTelemetry) {}

    fn log_push(&mut self, _event: TeamMemoryPushTelemetry) {}

    fn clear_memory_file_caches(&mut self) {}
}

/// 将 watcher 状态机动作映射到可注入副作用。
///
/// 定时器、真实文件 watcher 和 push 执行仍由宿主 runtime 负责；本函数只承载 TS
/// `logEvent()` 可观测边界，避免 runtime 接入时遗漏业务 telemetry。
pub fn apply_team_memory_watcher_side_effects(
    actions: &[TeamMemoryWatcherAction],
    side_effects: &mut impl TeamMemorySideEffects,
) {
    for action in actions {
        match action {
            TeamMemoryWatcherAction::LogPushSuppressed { reason, status } => {
                side_effects.log_watcher_push_suppressed(TeamMemoryWatcherSuppressedTelemetry {
                    reason: reason.clone(),
                    status: *status,
                });
            }
            TeamMemoryWatcherAction::LogSuppressionCleared { reason } => {
                side_effects.log_watcher_suppression_cleared(reason.clone());
            }
            TeamMemoryWatcherAction::ArmDebounce { .. }
            | TeamMemoryWatcherAction::ClearDebounce
            | TeamMemoryWatcherAction::ExecutePush
            | TeamMemoryWatcherAction::CloseWatcher => {}
        }
    }
}

/// 记录 watcher 启动事件。
///
/// 对齐 TS `startTeamMemoryWatcher()` 末尾的 `tengu_team_mem_sync_started`。
pub fn log_team_memory_watcher_started(
    side_effects: &mut impl TeamMemorySideEffects,
    initial_pull: &TeamMemoryPullResult,
    watcher_started: bool,
) {
    side_effects.log_watcher_started(TeamMemoryWatcherStartedTelemetry {
        initial_pull_success: initial_pull.success,
        initial_files_pulled: if initial_pull.success {
            initial_pull.files_written
        } else {
            0
        },
        watcher_started,
        server_has_content: initial_pull.success && initial_pull.entry_count > 0,
    });
}

/// 执行 team memory 同步所需的显式运行时上下文。
///
/// TS 版本从全局 OAuth、git remote、配置和 UA 中隐式读取这些值。Rust 迁移阶段先用
/// 显式结构体承载，避免在 OAuth/repo 运行时未接入前伪造业务环境。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemorySyncContext {
    /// team memory 本地根目录。
    pub team_root: PathBuf,
    /// team memory API base URL。
    pub base_url: String,
    /// GitHub `owner/repo` slug。
    pub repo_slug: String,
    /// OAuth access token。
    pub access_token: String,
    /// User-Agent header。
    pub user_agent: String,
    /// `poemai-beta` header。
    pub beta_header: String,
}

/// 从宿主运行时构造 team memory 同步上下文所需的显式输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryRuntimeInput {
    /// team memory 本地根目录。
    pub team_root: PathBuf,
    /// team memory API base URL。
    pub base_url: String,
    /// git remote.origin.url。
    pub remote_url: String,
    /// 是否为 TS `firstParty` provider。
    pub is_first_party_provider: bool,
    /// 是否命中 TS `isFirstPartyAnthropicBaseUrl()`。
    pub is_first_party_anthropic_base_url: bool,
    /// User-Agent header。
    pub user_agent: String,
    /// 可覆盖的 beta header，默认使用 TS OAuth beta。
    pub beta_header: Option<String>,
}

/// TS `startTeamMemoryWatcher()` 的可注入启动输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryWatcherStartupInput {
    /// 同步 runtime 输入。
    pub runtime: TeamMemoryRuntimeInput,
    /// TS `feature('TEAMMEM')` 结果。
    pub feature_enabled: bool,
    /// TS `isTeamMemoryEnabled()` 结果。
    pub team_memory_enabled: bool,
}

impl TeamMemoryWatcherStartupInput {
    /// 构造 watcher 启动输入。
    pub fn new(
        runtime: TeamMemoryRuntimeInput,
        feature_enabled: bool,
        team_memory_enabled: bool,
    ) -> Self {
        Self {
            runtime,
            feature_enabled,
            team_memory_enabled,
        }
    }
}

/// TS `startTeamMemoryWatcher()` 的可注入启动结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryWatcherStartupResult {
    /// 是否启动或尝试启动文件 watcher。
    pub started: bool,
    /// 如果未启动，记录跳过原因。
    pub skipped_reason: Option<String>,
    /// watcher 持有的同步状态；未启动时为 `None`。
    pub watcher_state: Option<TeamMemoryWatcherState>,
    /// 初始 pull 结果；门禁未通过时为 `None`。
    pub initial_pull: Option<TeamMemoryPullResult>,
}

impl TeamMemoryWatcherStartupResult {
    fn skipped(reason: impl Into<String>) -> Self {
        Self {
            started: false,
            skipped_reason: Some(reason.into()),
            watcher_state: None,
            initial_pull: None,
        }
    }

    fn started(initial_pull: TeamMemoryPullResult) -> Self {
        Self {
            started: true,
            skipped_reason: None,
            watcher_state: Some(TeamMemoryWatcherState::started()),
            initial_pull: Some(initial_pull),
        }
    }
}

/// 可执行的 team memory watcher 会话。
///
/// 本结构持有 TS watcher 的三类核心状态：`SyncState`、运行时同步上下文和 watcher
/// 状态机。真实 OS 文件监听与定时器由上层 runtime 负责；上层把文件事件、显式写入通知、
/// debounce 到期和停止事件转发给本会话，本会话负责执行 push 生命周期和永久失败抑制逻辑。
pub struct TeamMemoryWatcherSession {
    /// watcher 共享的同步状态。
    pub sync_state: SyncState,
    /// watcher 使用的同步上下文。
    pub context: TeamMemorySyncContext,
    /// 平台无关 watcher 状态机。
    pub watcher_state: TeamMemoryWatcherState,
}

impl TeamMemoryWatcherSession {
    /// 创建已启动 watcher 会话。
    pub fn started(context: TeamMemorySyncContext, sync_state: SyncState) -> Self {
        Self {
            sync_state,
            context,
            watcher_state: TeamMemoryWatcherState::started(),
        }
    }

    /// 处理文件系统事件。
    ///
    /// 写入和未知事件只会安排 debounce；unlink 可能清除永久失败抑制并重新安排 debounce。
    pub fn on_file_event(
        &mut self,
        event: TeamMemoryWatcherEvent,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> Vec<TeamMemoryWatcherAction> {
        let actions = self.watcher_state.on_file_event(event);
        apply_team_memory_watcher_side_effects(&actions, side_effects);
        actions
    }

    /// 处理 PostToolUse 等显式 team memory 写入通知。
    pub fn notify_write(
        &mut self,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> Vec<TeamMemoryWatcherAction> {
        let actions = self.watcher_state.notify_write();
        apply_team_memory_watcher_side_effects(&actions, side_effects);
        actions
    }

    /// 处理 debounce timer 到期。
    ///
    /// 如果当前没有 push 在执行，会立即执行一次 push；如果已有 push 在执行，则按 TS
    /// 语义重新安排 debounce。
    pub fn on_debounce_elapsed(
        &mut self,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<Vec<TeamMemoryWatcherAction>> {
        let actions = self.watcher_state.on_debounce_elapsed();
        self.apply_actions_with_push(transport, side_effects, clock, actions)
    }

    /// 停止 watcher 并按 TS 语义尽力 flush 已 debounce 但尚未推送的变化。
    pub fn stop(
        &mut self,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<Vec<TeamMemoryWatcherAction>> {
        let actions = self.watcher_state.stop();
        self.apply_actions_with_push(transport, side_effects, clock, actions)
    }

    /// 立即执行一次 watcher push。
    pub fn execute_push(
        &mut self,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<TeamMemoryPublicPushResult> {
        self.watcher_state.on_push_started();
        let result = TeamMemorySyncService::push_team_memory_with_transport_side_effects_and_clock(
            &mut self.sync_state,
            &self.context,
            transport,
            side_effects,
            clock,
        )?;
        let follow_up = self.watcher_state.on_push_finished(&result);
        apply_team_memory_watcher_side_effects(&follow_up, side_effects);
        Ok(result)
    }

    fn apply_actions_with_push(
        &mut self,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
        actions: Vec<TeamMemoryWatcherAction>,
    ) -> io::Result<Vec<TeamMemoryWatcherAction>> {
        apply_team_memory_watcher_side_effects(&actions, side_effects);
        for action in &actions {
            if matches!(action, TeamMemoryWatcherAction::ExecutePush) {
                let _ = self.execute_push(transport, side_effects, clock)?;
            }
        }
        Ok(actions)
    }
}

/// 轮询式 team memory 目录 watcher。
///
/// 这是无新增依赖的 runtime adapter：宿主按固定间隔调用 `poll()`，本结构递归读取
/// team memory 目录快照，把新增/修改映射为 `Write`，把删除映射为 `Unlink`。它不替代
/// 更高效的 OS 事件 watcher，但已经能承载 TS watcher 的业务语义并可在所有平台运行。
#[derive(Debug, Clone)]
pub struct TeamMemoryPollingWatcher {
    /// 被监控的 team memory 目录。
    root: PathBuf,
    /// 上一次观察到的文件快照。
    snapshot: HashMap<PathBuf, TeamMemoryPollingFileState>,
    /// 是否已经完成初始快照。
    initialized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TeamMemoryPollingFileState {
    len: u64,
    modified: Option<SystemTime>,
}

impl TeamMemoryPollingWatcher {
    /// 创建轮询 watcher。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            snapshot: HashMap::new(),
            initialized: false,
        }
    }

    /// 返回被监控目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 执行一次目录扫描并返回观察到的 team memory watcher 事件。
    ///
    /// 第一次调用只建立基线，不产生事件；后续调用按快照差异产生事件。
    pub fn poll(&mut self) -> io::Result<Vec<TeamMemoryWatcherEvent>> {
        let next_snapshot = snapshot_team_memory_dir(&self.root)?;
        if !self.initialized {
            self.snapshot = next_snapshot;
            self.initialized = true;
            return Ok(Vec::new());
        }

        let mut saw_write = false;
        let mut saw_unlink = false;
        for (path, state) in &next_snapshot {
            if self.snapshot.get(path) != Some(state) {
                saw_write = true;
            }
        }
        for path in self.snapshot.keys() {
            if !next_snapshot.contains_key(path) {
                saw_unlink = true;
            }
        }
        self.snapshot = next_snapshot;

        let mut events = Vec::new();
        if saw_unlink {
            events.push(TeamMemoryWatcherEvent::Unlink);
        }
        if saw_write {
            events.push(TeamMemoryWatcherEvent::Write);
        }
        Ok(events)
    }

    /// 执行一次扫描，并把事件转发给 watcher session。
    pub fn poll_session(
        &mut self,
        session: &mut TeamMemoryWatcherSession,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<Vec<TeamMemoryWatcherAction>> {
        let mut actions = Vec::new();
        for event in self.poll()? {
            actions.extend(session.on_file_event(event, side_effects));
        }
        Ok(actions)
    }
}

impl TeamMemoryRuntimeInput {
    /// 构造 runtime 输入。
    pub fn new(
        team_root: impl Into<PathBuf>,
        base_url: impl Into<String>,
        remote_url: impl Into<String>,
        is_first_party_provider: bool,
        is_first_party_anthropic_base_url: bool,
        user_agent: impl Into<String>,
    ) -> Self {
        Self {
            team_root: team_root.into(),
            base_url: base_url.into(),
            remote_url: remote_url.into(),
            is_first_party_provider,
            is_first_party_anthropic_base_url,
            user_agent: user_agent.into(),
            beta_header: None,
        }
    }

    /// 覆盖 beta header。
    pub fn with_beta_header(mut self, beta_header: impl Into<String>) -> Self {
        self.beta_header = Some(beta_header.into());
        self
    }
}

/// team memory runtime 构造失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamMemoryRuntimeError {
    /// 当前 provider/base URL 不满足 TS `isUsingOAuth()` 门槛。
    OAuthUnavailable(String),
    /// OAuth token 不可用或刷新失败。
    TokenUnavailable(String),
    /// 缺少必需 OAuth scope。
    MissingScope(String),
    /// 未找到可用的 github.com remote。
    NoGitHubRemote(String),
}

impl std::fmt::Display for TeamMemoryRuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            TeamMemoryRuntimeError::OAuthUnavailable(message)
            | TeamMemoryRuntimeError::TokenUnavailable(message)
            | TeamMemoryRuntimeError::MissingScope(message)
            | TeamMemoryRuntimeError::NoGitHubRemote(message) => {
                write!(f, "[{code}] {message}")
            }
        }
    }
}

impl TeamMemoryRuntimeError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-services team_memory_sync 子范围 0xP0014011–0xP0014014。
    pub fn error_code(&self) -> &'static str {
        match self {
            TeamMemoryRuntimeError::OAuthUnavailable(_) => "0xP0014011",
            TeamMemoryRuntimeError::TokenUnavailable(_) => "0xP0014012",
            TeamMemoryRuntimeError::MissingScope(_) => "0xP0014013",
            TeamMemoryRuntimeError::NoGitHubRemote(_) => "0xP0014014",
        }
    }
}

impl std::error::Error for TeamMemoryRuntimeError {}

impl TeamMemorySyncContext {
    /// 构造显式同步上下文。
    pub fn new(
        team_root: impl Into<PathBuf>,
        base_url: impl Into<String>,
        repo_slug: impl Into<String>,
        access_token: impl Into<String>,
        user_agent: impl Into<String>,
        beta_header: impl Into<String>,
    ) -> Self {
        Self {
            team_root: team_root.into(),
            base_url: base_url.into(),
            repo_slug: repo_slug.into(),
            access_token: access_token.into(),
            user_agent: user_agent.into(),
            beta_header: beta_header.into(),
        }
    }

    /// 从 git remote URL 构造同步上下文。
    ///
    /// 对齐 TS `getGithubRepo()`：只有 `github.com` remote 会生成 `owner/repo`；
    /// GHE、SSH alias 或无法解析的 remote 返回错误，调用方应转成 TS 的
    /// `No git remote found` 业务结果。
    pub fn from_remote_url(
        team_root: impl Into<PathBuf>,
        base_url: impl Into<String>,
        remote_url: &str,
        access_token: impl Into<String>,
        user_agent: impl Into<String>,
        beta_header: impl Into<String>,
    ) -> Result<Self, String> {
        let repo_slug = github_repo_from_remote_url(remote_url)
            .ok_or_else(|| format!("No github.com git remote found in remote URL: {remote_url}"))?;
        Ok(Self::new(
            team_root,
            base_url,
            repo_slug,
            access_token,
            user_agent,
            beta_header,
        ))
    }

    /// 判断 runtime 是否满足 TS `isUsingOAuth()` 的 provider/base URL/scope/token 门槛。
    pub fn is_available_from_runtime(input: &TeamMemoryRuntimeInput, oauth: &OAuthService) -> bool {
        input.is_first_party_provider
            && input.is_first_party_anthropic_base_url
            && oauth.access_token().is_some()
            && oauth.has_scope(POEM_AI_INFERENCE_SCOPE)
            && oauth.has_scope(POEM_AI_PROFILE_SCOPE)
    }

    /// 从显式 runtime 与 OAuth 服务构造同步上下文。
    ///
    /// 对齐 TS：先检查 first-party OAuth 可用性，再刷新 token，最后解析 github.com repo slug。
    pub fn from_oauth_runtime(
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
    ) -> Result<Self, TeamMemoryRuntimeError> {
        if !input.is_first_party_provider {
            return Err(TeamMemoryRuntimeError::OAuthUnavailable(
                "Team memory sync requires first-party OAuth provider".to_string(),
            ));
        }
        if !input.is_first_party_anthropic_base_url {
            return Err(TeamMemoryRuntimeError::OAuthUnavailable(
                "Team memory sync requires first-party Anthropic base URL".to_string(),
            ));
        }
        if oauth.access_token().is_none() {
            return Err(TeamMemoryRuntimeError::TokenUnavailable(
                "No OAuth token available for team memory sync".to_string(),
            ));
        }
        if !oauth.has_scope(POEM_AI_INFERENCE_SCOPE) {
            return Err(TeamMemoryRuntimeError::MissingScope(format!(
                "OAuth token missing required scope: {POEM_AI_INFERENCE_SCOPE}"
            )));
        }
        if !oauth.has_scope(POEM_AI_PROFILE_SCOPE) {
            return Err(TeamMemoryRuntimeError::MissingScope(format!(
                "OAuth token missing required scope: {POEM_AI_PROFILE_SCOPE}"
            )));
        }

        let access_token = oauth
            .ensure_fresh_access_token()
            .map_err(TeamMemoryRuntimeError::TokenUnavailable)?;
        let repo_slug = github_repo_from_remote_url(&input.remote_url).ok_or_else(|| {
            TeamMemoryRuntimeError::NoGitHubRemote(format!(
                "No github.com git remote found in remote URL: {}",
                input.remote_url
            ))
        })?;

        Ok(Self::new(
            input.team_root,
            input.base_url,
            repo_slug,
            access_token,
            input.user_agent,
            input
                .beta_header
                .unwrap_or_else(|| OAUTH_BETA_HEADER.to_string()),
        ))
    }
}

/// team memory 同步请求配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemorySyncRequest {
    /// repo slug。
    pub repo_slug: String,
    /// 基础 API URL。
    pub base_url: String,
    /// team memory API 的 query view。
    pub view: Option<String>,
    /// 是否携带 If-None-Match。
    pub if_none_match: Option<String>,
    /// 是否携带 If-Match。
    pub if_match: Option<String>,
    /// 是否是 PUT。
    pub method: TeamMemoryHttpMethod,
}

impl TeamMemorySyncRequest {
    /// 构造 GET 请求。
    pub fn get(base_url: impl Into<String>, repo_slug: impl Into<String>) -> Self {
        Self {
            repo_slug: repo_slug.into(),
            base_url: base_url.into(),
            view: None,
            if_none_match: None,
            if_match: None,
            method: TeamMemoryHttpMethod::Get,
        }
    }

    /// 构造 PUT 请求。
    pub fn put(base_url: impl Into<String>, repo_slug: impl Into<String>) -> Self {
        Self {
            repo_slug: repo_slug.into(),
            base_url: base_url.into(),
            view: None,
            if_none_match: None,
            if_match: None,
            method: TeamMemoryHttpMethod::Put,
        }
    }

    /// 附加 view=hashes。
    pub fn with_view(mut self, view: impl Into<String>) -> Self {
        self.view = Some(view.into());
        self
    }

    /// 附加 If-None-Match。
    pub fn with_if_none_match(mut self, checksum: impl Into<String>) -> Self {
        self.if_none_match = Some(checksum.into());
        self
    }

    /// 附加 If-Match。
    pub fn with_if_match(mut self, checksum: impl Into<String>) -> Self {
        self.if_match = Some(checksum.into());
        self
    }

    /// 构造完整请求 URL。
    pub fn url(&self) -> String {
        let mut url = format!(
            "{}/api/poem_code/team_memory?repo={}",
            self.base_url.trim_end_matches('/'),
            encode_query_component(&self.repo_slug)
        );
        if let Some(view) = &self.view {
            url.push_str("&view=");
            url.push_str(&encode_query_component(view));
        }
        url
    }

    /// 生成请求头。
    pub fn headers(
        &self,
        access_token: &str,
        user_agent: &str,
        beta_header: &str,
    ) -> HashMap<String, String> {
        let mut headers = HashMap::from([
            (
                "Authorization".to_string(),
                format!("Bearer {access_token}"),
            ),
            ("poemai-beta".to_string(), beta_header.to_string()),
            ("User-Agent".to_string(), user_agent.to_string()),
        ]);
        if let Some(if_none_match) = &self.if_none_match {
            headers.insert(
                "If-None-Match".to_string(),
                format!("\"{}\"", if_none_match.replace('\"', "")),
            );
        }
        if let Some(if_match) = &self.if_match {
            headers.insert(
                "If-Match".to_string(),
                format!("\"{}\"", if_match.replace('\"', "")),
            );
        }
        if self.method == TeamMemoryHttpMethod::Put {
            headers.insert("Content-Type".to_string(), "application/json".to_string());
        }
        headers
    }
}

/// team memory HTTP method。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamMemoryHttpMethod {
    /// GET。
    Get,
    /// PUT。
    Put,
}

/// 原始 HTTP 响应的轻量表示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryHttpResponse {
    /// HTTP 状态码。
    pub status: u16,
    /// 响应头。
    pub headers: HashMap<String, String>,
    /// 响应体。
    pub body: String,
}

impl TeamMemoryHttpResponse {
    /// 创建响应。
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: HashMap::new(),
            body: body.into(),
        }
    }

    /// 附加响应头。
    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(key.into(), value.into());
        self
    }
}

/// team memory HTTP transport。
pub trait TeamMemoryHttpTransport {
    /// 执行 HTTP 请求。
    fn send(
        &mut self,
        request: &TeamMemorySyncRequest,
        headers: &HashMap<String, String>,
        body: Option<String>,
    ) -> Result<TeamMemoryHttpResponse, String>;
}

/// 使用 HTTP transport 访问 team memory API 的远端适配器。
pub struct TeamMemoryHttpRemote<'a, T: TeamMemoryHttpTransport> {
    /// HTTP transport。
    transport: &'a mut T,
    /// 请求上下文。
    context: &'a TeamMemorySyncContext,
}

impl<'a, T: TeamMemoryHttpTransport> TeamMemoryHttpRemote<'a, T> {
    /// 创建 HTTP 远端适配器。
    pub fn new(transport: &'a mut T, context: &'a TeamMemorySyncContext) -> Self {
        Self { transport, context }
    }
}

/// reqwest blocking transport。
#[derive(Debug, Clone)]
pub struct ReqwestTeamMemoryHttpTransport {
    client: reqwest::blocking::Client,
}

impl ReqwestTeamMemoryHttpTransport {
    /// 创建默认 transport。
    pub fn new() -> Result<Self, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_millis(TEAM_MEMORY_SYNC_TIMEOUT_MS))
            .build()
            .map_err(|error| format!("Failed to create team memory HTTP client: {error}"))?;
        Ok(Self { client })
    }
}

impl TeamMemoryHttpTransport for ReqwestTeamMemoryHttpTransport {
    fn send(
        &mut self,
        request: &TeamMemorySyncRequest,
        headers: &HashMap<String, String>,
        body: Option<String>,
    ) -> Result<TeamMemoryHttpResponse, String> {
        let url = request.url();
        let mut builder = match request.method {
            TeamMemoryHttpMethod::Get => self.client.get(url),
            TeamMemoryHttpMethod::Put => self.client.put(url),
        };
        for (key, value) in headers {
            builder = builder.header(key, value);
        }
        if let Some(body) = body {
            builder = builder.body(body);
        }
        let response = builder
            .send()
            .map_err(|error| format!("Team memory HTTP request failed: {error}"))?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(key, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (key.as_str().to_string(), value.to_string()))
            })
            .collect::<HashMap<_, _>>();
        let body = response
            .text()
            .map_err(|error| format!("Failed to read team memory response body: {error}"))?;
        Ok(TeamMemoryHttpResponse {
            status,
            headers,
            body,
        })
    }
}

impl TeamMemoryHashesResult {
    /// 构造成功的 hash probe。
    pub fn success(checksum: Option<String>, entry_checksums: HashMap<String, String>) -> Self {
        Self {
            success: true,
            checksum,
            entry_checksums: Some(entry_checksums),
            error: None,
        }
    }

    /// 构造失败的 hash probe。
    pub fn failure(error: impl Into<String>) -> Self {
        Self {
            success: false,
            checksum: None,
            entry_checksums: None,
            error: Some(error.into()),
        }
    }
}

/// push 结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMemoryPushResult {
    /// 是否成功。
    pub success: bool,
    /// 已上传文件数。
    pub files_uploaded: usize,
    /// 成功响应 checksum。
    pub checksum: Option<String>,
    /// 是否遇到冲突。
    pub conflict: bool,
    /// 错误消息。
    pub error: Option<String>,
    /// 错误分类。
    pub error_type: Option<TeamMemoryUploadErrorType>,
    /// HTTP 状态码。
    pub http_status: Option<u16>,
    /// 冲突重试次数。
    pub conflict_retries: usize,
    /// PUT 批次数，仅多批时记录。
    pub put_batches: Option<usize>,
    /// 结构化 413 的错误码。
    pub server_error_code: Option<String>,
    /// 结构化 413 的服务端最大条目数。
    pub server_max_entries: Option<usize>,
    /// 结构化 413 的服务端接收条目数。
    pub server_received_entries: Option<usize>,
    /// 因 secret 跳过的文件。
    pub skipped_secrets: Vec<SkippedSecretFile>,
}

impl TeamMemoryPushResult {
    fn success(
        files_uploaded: usize,
        checksum: Option<String>,
        conflict: bool,
        conflict_retries: usize,
        put_batches: Option<usize>,
        skipped_secrets: Vec<SkippedSecretFile>,
    ) -> Self {
        Self {
            success: true,
            files_uploaded,
            checksum,
            conflict,
            error: None,
            error_type: None,
            http_status: None,
            conflict_retries,
            put_batches,
            server_error_code: None,
            server_max_entries: None,
            server_received_entries: None,
            skipped_secrets,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn failure(
        files_uploaded: usize,
        conflict: bool,
        error: impl Into<String>,
        error_type: Option<TeamMemoryUploadErrorType>,
        http_status: Option<u16>,
        conflict_retries: usize,
        put_batches: Option<usize>,
        server_error_code: Option<String>,
        server_max_entries: Option<usize>,
        server_received_entries: Option<usize>,
        skipped_secrets: Vec<SkippedSecretFile>,
    ) -> Self {
        Self {
            success: false,
            files_uploaded,
            checksum: None,
            conflict,
            error: Some(error.into()),
            error_type,
            http_status,
            conflict_retries,
            put_batches,
            server_error_code,
            server_max_entries,
            server_received_entries,
            skipped_secrets,
        }
    }
}

/// push 引擎的远端操作适配器。
///
/// `TeamMemoryHttpRemote` 使用真实 `ReqwestTeamMemoryHttpTransport` 实现该边界；测试也可
/// 注入确定性 transport，复用同一套 push 冲突、分批和状态更新语义。
pub trait TeamMemoryRemote {
    /// 上传一个 delta batch。
    fn upload_batch(
        &mut self,
        state: &SyncState,
        entries: &HashMap<String, String>,
    ) -> TeamMemoryUploadResult;

    /// 412 后拉取服务端 per-key hashes。
    fn fetch_hashes(&mut self, state: &SyncState) -> TeamMemoryHashesResult;
}

impl<T: TeamMemoryHttpTransport> TeamMemoryRemote for TeamMemoryHttpRemote<'_, T> {
    fn upload_batch(
        &mut self,
        state: &SyncState,
        entries: &HashMap<String, String>,
    ) -> TeamMemoryUploadResult {
        TeamMemorySyncService::upload_team_memory_once(
            self.transport,
            &self.context.base_url,
            &self.context.repo_slug,
            &self.context.access_token,
            &self.context.user_agent,
            &self.context.beta_header,
            entries,
            state.last_known_checksum.as_deref(),
        )
    }

    fn fetch_hashes(&mut self, _state: &SyncState) -> TeamMemoryHashesResult {
        TeamMemorySyncService::fetch_team_memory_hashes_once(
            self.transport,
            &self.context.base_url,
            &self.context.repo_slug,
            &self.context.access_token,
            &self.context.user_agent,
            &self.context.beta_header,
        )
    }
}

impl TeamMemoryUploadResult {
    /// 构造成功上传结果。
    pub fn success(checksum: Option<String>, last_modified: Option<String>) -> Self {
        Self {
            success: true,
            checksum,
            last_modified,
            conflict: false,
            error: None,
            error_type: None,
            http_status: None,
            server_error_code: None,
            server_max_entries: None,
            server_received_entries: None,
        }
    }

    /// 构造 412 冲突结果。
    pub fn conflict() -> Self {
        Self {
            success: false,
            checksum: None,
            last_modified: None,
            conflict: true,
            error: Some("ETag mismatch".to_string()),
            error_type: Some(TeamMemoryUploadErrorType::Unknown),
            http_status: Some(412),
            server_error_code: None,
            server_max_entries: None,
            server_received_entries: None,
        }
    }

    /// 构造结构化 413 条目过多结果。
    pub fn too_many_entries(error: TeamMemoryTooManyEntries) -> Self {
        Self {
            success: false,
            checksum: None,
            last_modified: None,
            conflict: false,
            error: Some("Team memory has too many entries".to_string()),
            error_type: Some(TeamMemoryUploadErrorType::Unknown),
            http_status: Some(413),
            server_error_code: Some(error.error_code),
            server_max_entries: Some(error.max_entries),
            server_received_entries: Some(error.received_entries),
        }
    }
}

/// 团队记忆同步状态。
///
/// TS `SyncState` 由 watcher 创建并贯穿真实 HTTP pull/push，同时承载 delta 计算状态。
#[derive(Debug, Clone, Default)]
pub struct SyncState {
    /// 最近一次服务端 checksum/ETag。
    pub last_known_checksum: Option<String>,
    /// 当前认为服务端持有的每条内容哈希。
    pub server_checksums: HashMap<String, String>,
    /// 从结构化 413 学到的服务端最大条目数。
    pub server_max_entries: Option<usize>,
}

impl SyncState {
    /// 创建空同步状态。
    pub fn new() -> Self {
        Self::default()
    }

    /// 处理服务端没有团队记忆数据的结果。
    ///
    /// TS 在 404/空数据时清空 `serverChecksums` 并把 `lastKnownChecksum` 置空，
    /// 避免下一次 push 误以为服务端仍持有旧内容。
    pub fn mark_remote_empty(&mut self) {
        self.last_known_checksum = None;
        self.server_checksums.clear();
    }

    /// 用服务端返回的 checksum 和 per-entry hashes 刷新状态。
    ///
    /// `entry_checksums` 对应 TS `entryChecksums` 或 `GET ?view=hashes` 结果。
    pub fn refresh_server_checksums(
        &mut self,
        checksum: Option<String>,
        entry_checksums: HashMap<String, String>,
    ) {
        if let Some(checksum) = checksum {
            self.last_known_checksum = Some(checksum);
        }
        self.server_checksums = entry_checksums;
    }

    /// 记录结构化 413 返回的服务端最大条目数。
    pub fn learn_server_max_entries(&mut self, max_entries: usize) {
        self.server_max_entries = Some(max_entries);
    }

    /// 根据上传失败结果更新状态。
    ///
    /// TS 在非冲突失败里如果解析到结构化 413，就缓存 `serverMaxEntries`，下一次 push 才截断。
    pub fn apply_upload_failure(&mut self, result: &TeamMemoryUploadResult) {
        if !result.success
            && !result.conflict
            && let Some(max_entries) = result.server_max_entries
        {
            self.learn_server_max_entries(max_entries);
        }
    }
}

/// 团队记忆同步服务。
#[derive(Debug)]
pub struct TeamMemorySyncService {
    /// 配置。
    config: TeamMemorySyncConfig,
    /// 记忆条目。
    entries: HashMap<String, TeamMemoryEntry>,
    /// 团队成员。
    members: HashMap<String, TeamMember>,
    /// 当前用户 ID。
    current_user: Option<String>,
    /// 同步历史。
    sync_history: Vec<SyncResult>,
}

impl TeamMemorySyncService {
    /// 创建团队记忆同步服务。
    pub fn new(config: TeamMemorySyncConfig) -> Self {
        Self {
            config,
            entries: HashMap::new(),
            members: HashMap::new(),
            current_user: None,
            sync_history: Vec::new(),
        }
    }

    /// 设置当前用户。
    pub fn set_current_user(&mut self, user_id: &str) {
        self.current_user = Some(user_id.to_string());
    }

    /// 添加团队成员。
    pub fn add_member(&mut self, member: TeamMember) {
        self.members.insert(member.id.clone(), member);
    }

    /// 移除团队成员。
    pub fn remove_member(&mut self, id: &str) -> Option<TeamMember> {
        self.members.remove(id)
    }

    /// 获取团队成员。
    pub fn get_member(&self, id: &str) -> Option<&TeamMember> {
        self.members.get(id)
    }

    /// 检查当前用户是否有写权限。
    pub fn can_write(&self) -> bool {
        if let Some(user_id) = &self.current_user
            && let Some(member) = self.members.get(user_id)
        {
            return matches!(
                member.permission,
                PermissionLevel::ReadWrite | PermissionLevel::Admin
            );
        }
        false
    }

    /// 检查当前用户是否有管理权限。
    pub fn is_admin(&self) -> bool {
        if let Some(user_id) = &self.current_user
            && let Some(member) = self.members.get(user_id)
        {
            return member.permission == PermissionLevel::Admin;
        }
        false
    }

    /// 扫描秘密。
    pub fn scan_secrets(&self, content: &str) -> SecretScanResult {
        let matches = CuratedSecretScanner::new().scan(content);
        let secret_types = matches
            .iter()
            .map(|secret_match| secret_match.label.clone())
            .collect::<Vec<_>>();
        let suggestions = matches
            .iter()
            .map(|secret_match| {
                format!(
                    "Remove {} from shared team memory and store it in a secret manager",
                    secret_match.label
                )
            })
            .collect::<Vec<_>>();
        let risk_level = if matches.is_empty() { 0 } else { 10 };

        SecretScanResult {
            has_secrets: !secret_types.is_empty(),
            secret_types,
            suggestions,
            risk_level,
        }
    }

    /// 计算团队记忆内容哈希。
    ///
    /// 返回格式对齐 TS `hashContent()` 和服务端 `entryChecksums`：`sha256:<hex>`。
    pub fn hash_content(content: &str) -> String {
        let digest = Sha256::digest(content.as_bytes());
        format!("sha256:{digest:x}")
    }

    /// 判断条目是否超过 TS 单条大小上限。
    pub fn is_entry_oversized(content: &str) -> bool {
        content.len() > MAX_ENTRY_SIZE_BYTES
    }

    /// 计算本地条目相对服务端 checksum 的上传 delta。
    ///
    /// 只返回内容哈希和 `state.server_checksums` 不一致的条目，对齐 TS `pushTeamMemory()` 的 delta 语义。
    pub fn compute_delta(
        entries: &HashMap<String, String>,
        state: &SyncState,
    ) -> HashMap<String, String> {
        entries
            .iter()
            .filter_map(|(key, content)| {
                let local_hash = Self::hash_content(content);
                if state.server_checksums.get(key) == Some(&local_hash) {
                    None
                } else {
                    Some((key.clone(), content.clone()))
                }
            })
            .collect()
    }

    /// 根据本地 entries 刷新服务端 checksum 状态。
    ///
    /// 成功上传某个 batch 后调用方可以只传该 batch，从而对齐 TS 每个 batch 成功后更新
    /// `state.serverChecksums` 的行为。
    pub fn mark_uploaded(state: &mut SyncState, entries: &HashMap<String, String>) {
        for (key, content) in entries {
            state
                .server_checksums
                .insert(key.clone(), Self::hash_content(content));
        }
    }

    /// 将 delta 拆成 PUT body 字节数受限的批次。
    ///
    /// 字节估算按 JSON 请求体 `{"entries":{...}}` 计算，并按 key 排序保证确定性。
    pub fn batch_delta_by_bytes(delta: &HashMap<String, String>) -> Vec<HashMap<String, String>> {
        let mut keys = delta.keys().cloned().collect::<Vec<_>>();
        keys.sort();
        if keys.is_empty() {
            return Vec::new();
        }

        let empty_body_bytes = br#"{"entries":{}}"#.len();
        let mut batches = Vec::new();
        let mut current = HashMap::new();
        let mut current_bytes = empty_body_bytes;

        for key in keys {
            let Some(value) = delta.get(&key) else {
                continue;
            };
            let added = json_string_byte_len(&key) + json_string_byte_len(value) + 2;
            if current_bytes + added > MAX_PUT_BODY_BYTES && !current.is_empty() {
                batches.push(current);
                current = HashMap::new();
                current_bytes = empty_body_bytes;
            }
            current.insert(key, value.clone());
            current_bytes += added;
        }
        batches.push(current);
        batches
    }

    /// 按服务端已知上限稳定截断本地 entries。
    ///
    /// TS 只在从结构化 413 学到 `serverMaxEntries` 后截断，并且先按 key 排序保证每次选择同一批文件。
    pub fn apply_server_entry_cap(
        entries: &HashMap<String, String>,
        state: &SyncState,
    ) -> HashMap<String, String> {
        let Some(max_entries) = state.server_max_entries else {
            return entries.clone();
        };
        let mut keys = entries.keys().cloned().collect::<Vec<_>>();
        keys.sort();
        keys.into_iter()
            .take(max_entries)
            .filter_map(|key| entries.get(&key).map(|value| (key, value.clone())))
            .collect()
    }

    /// 解析服务端结构化 413 “团队记忆条目过多”错误体。
    ///
    /// 对齐 TS `TeamMemoryTooManyEntriesSchema`：
    /// `{ error: { details: { error_code, max_entries, received_entries } } }`。
    pub fn parse_too_many_entries_error(body: &str) -> Option<TeamMemoryTooManyEntries> {
        let value = serde_json::from_str::<serde_json::Value>(body).ok()?;
        let details = value.get("error")?.get("details")?;
        let error_code = details.get("error_code")?.as_str()?;
        if error_code != "team_memory_too_many_entries" {
            return None;
        }
        let max_entries = json_positive_usize(details.get("max_entries")?)?;
        let received_entries = json_positive_usize(details.get("received_entries")?)?;
        Some(TeamMemoryTooManyEntries {
            error_code: error_code.to_string(),
            max_entries,
            received_entries,
        })
    }

    /// 将 GET `/team_memory` 的原始 HTTP 响应映射为 fetch 结果。
    pub fn parse_fetch_response(
        response: TeamMemoryHttpResponse,
        requested_etag: Option<&str>,
    ) -> TeamMemoryFetchResult {
        match response.status {
            200 => {
                let parsed = serde_json::from_str::<TeamMemoryResponseData>(&response.body);
                let Ok(mut data) = parsed.map(TeamMemoryResponseData::into_team_memory_data) else {
                    return TeamMemoryFetchResult::failure_with_status(
                        "Invalid team memory response format",
                        "parse",
                        Some(200),
                        true,
                    );
                };
                if data.checksum.is_empty()
                    && let Some(etag) = header_value(&response.headers, "etag")
                {
                    data.checksum = strip_etag_quotes(etag);
                }
                TeamMemoryFetchResult::data(data)
            }
            304 => TeamMemoryFetchResult::not_modified(requested_etag.map(strip_etag_quotes)),
            404 => TeamMemoryFetchResult::empty(),
            401 | 403 => TeamMemoryFetchResult::failure_with_status(
                "Not authorized for team memory sync",
                "auth",
                Some(response.status),
                true,
            ),
            _ => TeamMemoryFetchResult::failure_with_status(
                format!("Team memory fetch failed with HTTP {}", response.status),
                "unknown",
                Some(response.status),
                false,
            ),
        }
    }

    /// 将 GET `/team_memory?view=hashes` 的原始 HTTP 响应映射为 hash probe 结果。
    pub fn parse_hashes_response(response: TeamMemoryHttpResponse) -> TeamMemoryHashesResult {
        match response.status {
            200 => {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&response.body) else {
                    return TeamMemoryHashesResult::failure(
                        "Invalid team memory hashes response format",
                    );
                };
                let Some(entry_checksums) =
                    value.get("entryChecksums").and_then(json_string_record)
                else {
                    return TeamMemoryHashesResult::failure(
                        "Server did not return entryChecksums (?view=hashes unsupported)",
                    );
                };
                let checksum = value
                    .get("checksum")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                    .or_else(|| header_value(&response.headers, "etag").map(strip_etag_quotes));
                TeamMemoryHashesResult::success(checksum, entry_checksums)
            }
            404 => TeamMemoryHashesResult::success(None, HashMap::new()),
            401 | 403 => TeamMemoryHashesResult::failure("Not authorized"),
            _ => TeamMemoryHashesResult::failure(format!(
                "Team memory hashes fetch failed with HTTP {}",
                response.status
            )),
        }
    }

    /// 将 PUT `/team_memory` 的原始 HTTP 响应映射为 upload 结果。
    pub fn parse_upload_response(response: TeamMemoryHttpResponse) -> TeamMemoryUploadResult {
        match response.status {
            200 => {
                let value =
                    serde_json::from_str::<serde_json::Value>(&response.body).unwrap_or_default();
                TeamMemoryUploadResult::success(
                    value
                        .get("checksum")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    value
                        .get("lastModified")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                )
            }
            412 => TeamMemoryUploadResult::conflict(),
            413 => {
                if let Some(error) = Self::parse_too_many_entries_error(&response.body) {
                    TeamMemoryUploadResult::too_many_entries(error)
                } else {
                    TeamMemoryUploadResult {
                        success: false,
                        checksum: None,
                        last_modified: None,
                        conflict: false,
                        error: Some("Team memory upload failed with HTTP 413".to_string()),
                        error_type: Some(TeamMemoryUploadErrorType::Unknown),
                        http_status: Some(413),
                        server_error_code: None,
                        server_max_entries: None,
                        server_received_entries: None,
                    }
                }
            }
            401 | 403 => TeamMemoryUploadResult {
                success: false,
                checksum: None,
                last_modified: None,
                conflict: false,
                error: Some("Not authorized".to_string()),
                error_type: Some(TeamMemoryUploadErrorType::Auth),
                http_status: Some(response.status),
                server_error_code: None,
                server_max_entries: None,
                server_received_entries: None,
            },
            _ => TeamMemoryUploadResult {
                success: false,
                checksum: None,
                last_modified: None,
                conflict: false,
                error: Some(format!(
                    "Team memory upload failed with HTTP {}",
                    response.status
                )),
                error_type: Some(TeamMemoryUploadErrorType::Unknown),
                http_status: Some(response.status),
                server_error_code: None,
                server_max_entries: None,
                server_received_entries: None,
            },
        }
    }

    /// 执行一次 GET `/team_memory`。
    pub fn fetch_team_memory_once(
        transport: &mut impl TeamMemoryHttpTransport,
        base_url: &str,
        repo_slug: &str,
        access_token: &str,
        user_agent: &str,
        beta_header: &str,
        etag: Option<&str>,
    ) -> TeamMemoryFetchResult {
        let mut request = TeamMemorySyncRequest::get(base_url, repo_slug);
        if let Some(etag) = etag {
            request = request.with_if_none_match(etag);
        }
        let headers = request.headers(access_token, user_agent, beta_header);
        match transport.send(&request, &headers, None) {
            Ok(response) => Self::parse_fetch_response(response, etag),
            Err(error) => TeamMemoryFetchResult::failure(error, "network"),
        }
    }

    /// 计算 TS `getRetryDelay()` 的基础退避时间。
    ///
    /// TS 会在该基础值上增加最多 25% 随机 jitter；这里返回基础值，调用方可用
    /// `team_memory_retry_delay_bounds()` 校验兼容范围。真实同步只依赖退避增长语义，
    /// 不依赖具体随机值。
    pub fn team_memory_retry_delay_ms(attempt: usize) -> u64 {
        if attempt == 0 {
            return BASE_RETRY_DELAY_MS;
        }
        BASE_RETRY_DELAY_MS
            .saturating_mul(2_u64.saturating_pow((attempt - 1) as u32))
            .min(MAX_RETRY_DELAY_MS)
    }

    /// 返回 TS `getRetryDelay()` 在无 `retry-after` 时的 `[base, base + 25%]` 兼容范围。
    pub fn team_memory_retry_delay_bounds(attempt: usize) -> (u64, u64) {
        let base = Self::team_memory_retry_delay_ms(attempt);
        (base, base + base / 4)
    }

    /// 执行 GET `/team_memory`，对齐 TS `fetchTeamMemory()` 的最多 3 次重试语义。
    pub fn fetch_team_memory(
        transport: &mut impl TeamMemoryHttpTransport,
        base_url: &str,
        repo_slug: &str,
        access_token: &str,
        user_agent: &str,
        beta_header: &str,
        etag: Option<&str>,
    ) -> TeamMemoryFetchResult {
        Self::fetch_team_memory_with_sleeper(
            transport,
            base_url,
            repo_slug,
            access_token,
            user_agent,
            beta_header,
            etag,
            |delay_ms| std::thread::sleep(Duration::from_millis(delay_ms)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_team_memory_with_sleeper(
        transport: &mut impl TeamMemoryHttpTransport,
        base_url: &str,
        repo_slug: &str,
        access_token: &str,
        user_agent: &str,
        beta_header: &str,
        etag: Option<&str>,
        mut sleep: impl FnMut(u64),
    ) -> TeamMemoryFetchResult {
        let mut last_result = None;

        for attempt in 1..=(MAX_RETRIES + 1) {
            let result = Self::fetch_team_memory_once(
                transport,
                base_url,
                repo_slug,
                access_token,
                user_agent,
                beta_header,
                etag,
            );
            if result.success || result.skip_retry {
                return result;
            }
            if attempt > MAX_RETRIES {
                return result;
            }
            let delay_ms = Self::team_memory_retry_delay_ms(attempt);
            last_result = Some(result);
            sleep(delay_ms);
        }

        last_result.unwrap_or_else(|| {
            TeamMemoryFetchResult::failure(
                "Team memory retry loop completed without a response",
                "retry_exhausted",
            )
        })
    }

    /// 执行一次 GET `/team_memory?view=hashes`。
    pub fn fetch_team_memory_hashes_once(
        transport: &mut impl TeamMemoryHttpTransport,
        base_url: &str,
        repo_slug: &str,
        access_token: &str,
        user_agent: &str,
        beta_header: &str,
    ) -> TeamMemoryHashesResult {
        let request = TeamMemorySyncRequest::get(base_url, repo_slug).with_view("hashes");
        let headers = request.headers(access_token, user_agent, beta_header);
        match transport.send(&request, &headers, None) {
            Ok(response) => Self::parse_hashes_response(response),
            Err(error) => TeamMemoryHashesResult::failure(error),
        }
    }

    /// 执行一次 PUT `/team_memory`。
    #[allow(clippy::too_many_arguments)]
    pub fn upload_team_memory_once(
        transport: &mut impl TeamMemoryHttpTransport,
        base_url: &str,
        repo_slug: &str,
        access_token: &str,
        user_agent: &str,
        beta_header: &str,
        entries: &HashMap<String, String>,
        if_match_checksum: Option<&str>,
    ) -> TeamMemoryUploadResult {
        let mut request = TeamMemorySyncRequest::put(base_url, repo_slug);
        if let Some(if_match_checksum) = if_match_checksum {
            request = request.with_if_match(if_match_checksum);
        }
        let headers = request.headers(access_token, user_agent, beta_header);
        let body = match serde_json::to_string(&serde_json::json!({ "entries": entries })) {
            Ok(body) => body,
            Err(error) => {
                return TeamMemoryUploadResult {
                    success: false,
                    checksum: None,
                    last_modified: None,
                    conflict: false,
                    error: Some(format!(
                        "Failed to serialize team memory upload body: {error}"
                    )),
                    error_type: Some(TeamMemoryUploadErrorType::Unknown),
                    http_status: None,
                    server_error_code: None,
                    server_max_entries: None,
                    server_received_entries: None,
                };
            }
        };
        match transport.send(&request, &headers, Some(body)) {
            Ok(response) => Self::parse_upload_response(response),
            Err(error) => TeamMemoryUploadResult {
                success: false,
                checksum: None,
                last_modified: None,
                conflict: false,
                error: Some(error),
                error_type: Some(TeamMemoryUploadErrorType::Network),
                http_status: None,
                server_error_code: None,
                server_max_entries: None,
                server_received_entries: None,
            },
        }
    }

    /// 使用显式上下文执行 TS `pullTeamMemory()` 的主流程。
    ///
    /// OAuth 可用性、repo slug 发现和 token 刷新由调用方在构造 `context` 前完成；本函数负责
    /// ETag 选择、HTTP fetch 重试、响应落盘和状态刷新。
    pub fn pull_team_memory_with_transport(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
        skip_etag_cache: bool,
    ) -> io::Result<TeamMemoryPullResult> {
        let etag = if skip_etag_cache {
            None
        } else {
            state.last_known_checksum.as_deref()
        };
        let fetch = Self::fetch_team_memory(
            transport,
            &context.base_url,
            &context.repo_slug,
            &context.access_token,
            &context.user_agent,
            &context.beta_header,
            etag,
        );
        Self::pull_fetched_to_local(state, &context.team_root, fetch)
    }

    /// 使用显式上下文执行 TS `pushTeamMemory()` 的主流程。
    ///
    /// 本函数读取本地 team memory 目录一次，随后通过 HTTP remote 执行 delta push、
    /// 分批上传和 412 hash-probe 冲突收敛。
    pub fn push_team_memory_with_transport(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
    ) -> io::Result<TeamMemoryPushResult> {
        let local_read =
            Self::read_local_team_memory(&context.team_root, state.server_max_entries)?;
        let mut remote = TeamMemoryHttpRemote::new(transport, context);
        Ok(Self::push_entries_with_remote(
            state,
            local_read,
            &mut remote,
        ))
    }

    /// 使用显式上下文执行 TS `syncTeamMemory()` 的双向同步流程。
    ///
    /// 对齐 TS：先以 `skipEtagCache=true` 强制 pull，再 push 本地 delta。
    pub fn sync_team_memory_with_transport(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
    ) -> io::Result<TeamMemoryBidirectionalSyncResult> {
        let pull = Self::pull_team_memory_with_transport(state, context, transport, true)?;
        if !pull.success {
            return Ok(TeamMemoryBidirectionalSyncResult::failure(
                0,
                pull.error
                    .unwrap_or_else(|| "Team memory pull failed".to_string()),
            ));
        }

        let push = Self::push_team_memory_with_transport(state, context, transport)?;
        if !push.success {
            return Ok(TeamMemoryBidirectionalSyncResult::failure(
                pull.files_written,
                push.error
                    .unwrap_or_else(|| "Team memory push failed".to_string()),
            ));
        }

        Ok(TeamMemoryBidirectionalSyncResult::success(
            pull.files_written,
            push.files_uploaded,
        ))
    }

    /// TS `isTeamMemorySyncAvailable()` 的可注入 runtime 版本。
    pub fn is_team_memory_sync_available(
        input: &TeamMemoryRuntimeInput,
        oauth: &OAuthService,
    ) -> bool {
        TeamMemorySyncContext::is_available_from_runtime(input, oauth)
    }

    /// TS `pullTeamMemory()` 的可注入 runtime facade。
    ///
    /// 这里负责 TS 公共层的 OAuth/repo 前置失败分支；真实 HTTP 语义仍委托给
    /// `pull_team_memory_with_transport()`。
    pub fn pull_team_memory(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        skip_etag_cache: bool,
    ) -> io::Result<TeamMemoryPullResult> {
        let mut side_effects = NoopTeamMemorySideEffects;
        Self::pull_team_memory_with_side_effects(
            state,
            input,
            oauth,
            transport,
            skip_etag_cache,
            &mut side_effects,
        )
    }

    /// 带可注入副作用的 TS `pullTeamMemory()` facade。
    pub fn pull_team_memory_with_side_effects(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        skip_etag_cache: bool,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<TeamMemoryPullResult> {
        let mut clock = InstantTeamMemoryTelemetryClock::default();
        Self::pull_team_memory_with_side_effects_and_clock(
            state,
            input,
            oauth,
            transport,
            skip_etag_cache,
            side_effects,
            &mut clock,
        )
    }

    /// 带可注入副作用和计时器的 TS `pullTeamMemory()` facade。
    pub fn pull_team_memory_with_side_effects_and_clock(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        skip_etag_cache: bool,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<TeamMemoryPullResult> {
        let start_ms = clock.now_ms();
        match TeamMemorySyncContext::from_oauth_runtime(input, oauth) {
            Ok(context) => {
                let result = Self::pull_team_memory_with_transport(
                    state,
                    &context,
                    transport,
                    skip_etag_cache,
                )?;
                let duration_ms = clock.now_ms().saturating_sub(start_ms);
                if result.success {
                    if result.files_written > 0 {
                        side_effects.clear_memory_file_caches();
                    }
                    side_effects.log_pull(TeamMemoryPullTelemetry::success(
                        result.files_written,
                        result.not_modified,
                        duration_ms,
                    ));
                } else {
                    side_effects.log_pull(TeamMemoryPullTelemetry::failure(
                        "unknown",
                        None,
                        duration_ms,
                    ));
                }
                Ok(result)
            }
            Err(error) => {
                let duration_ms = clock.now_ms().saturating_sub(start_ms);
                let (result, error_type) = match error {
                    TeamMemoryRuntimeError::NoGitHubRemote(_) => (
                        TeamMemoryPullResult::failure("No git remote found"),
                        "no_repo",
                    ),
                    TeamMemoryRuntimeError::OAuthUnavailable(_)
                    | TeamMemoryRuntimeError::TokenUnavailable(_)
                    | TeamMemoryRuntimeError::MissingScope(_) => (
                        TeamMemoryPullResult::failure("OAuth not available"),
                        "no_oauth",
                    ),
                };
                side_effects.log_pull(TeamMemoryPullTelemetry::failure(
                    error_type,
                    None,
                    duration_ms,
                ));
                Ok(result)
            }
        }
    }

    /// 使用已构造 context 的 pull，并触发 TS telemetry/cache 副作用。
    pub fn pull_team_memory_with_transport_and_side_effects(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
        skip_etag_cache: bool,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<TeamMemoryPullResult> {
        let mut clock = InstantTeamMemoryTelemetryClock::default();
        Self::pull_team_memory_with_transport_side_effects_and_clock(
            state,
            context,
            transport,
            skip_etag_cache,
            side_effects,
            &mut clock,
        )
    }

    /// 使用已构造 context 的 pull，并注入计时器。
    pub fn pull_team_memory_with_transport_side_effects_and_clock(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
        skip_etag_cache: bool,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<TeamMemoryPullResult> {
        let start_ms = clock.now_ms();
        let result =
            Self::pull_team_memory_with_transport(state, context, transport, skip_etag_cache)?;
        let duration_ms = clock.now_ms().saturating_sub(start_ms);
        if result.success {
            if result.files_written > 0 {
                side_effects.clear_memory_file_caches();
            }
            side_effects.log_pull(TeamMemoryPullTelemetry::success(
                result.files_written,
                result.not_modified,
                duration_ms,
            ));
        } else {
            side_effects.log_pull(TeamMemoryPullTelemetry::failure(
                "unknown",
                None,
                duration_ms,
            ));
        }
        Ok(result)
    }

    /// 使用已构造 context 的 push，并触发 TS telemetry 副作用。
    pub fn push_team_memory_with_transport_and_side_effects(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<TeamMemoryPublicPushResult> {
        let mut clock = InstantTeamMemoryTelemetryClock::default();
        Self::push_team_memory_with_transport_side_effects_and_clock(
            state,
            context,
            transport,
            side_effects,
            &mut clock,
        )
    }

    /// 使用已构造 context 的 push，并注入计时器。
    pub fn push_team_memory_with_transport_side_effects_and_clock(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<TeamMemoryPublicPushResult> {
        let start_ms = clock.now_ms();
        let result = Self::push_team_memory_with_transport(state, context, transport)?;
        let duration_ms = clock.now_ms().saturating_sub(start_ms);
        let public = TeamMemoryPublicPushResult::from_push_result(result);
        side_effects.log_push(TeamMemoryPushTelemetry::from_public_result(
            &public,
            duration_ms,
        ));
        Ok(public)
    }

    /// 使用已构造 context 的双向 sync，并触发 pull/push telemetry/cache 副作用。
    pub fn sync_team_memory_with_transport_and_side_effects(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<TeamMemoryBidirectionalSyncResult> {
        let mut clock = InstantTeamMemoryTelemetryClock::default();
        Self::sync_team_memory_with_transport_side_effects_and_clock(
            state,
            context,
            transport,
            side_effects,
            &mut clock,
        )
    }

    /// 使用已构造 context 的双向 sync，并注入计时器。
    pub fn sync_team_memory_with_transport_side_effects_and_clock(
        state: &mut SyncState,
        context: &TeamMemorySyncContext,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<TeamMemoryBidirectionalSyncResult> {
        let pull = Self::pull_team_memory_with_transport_side_effects_and_clock(
            state,
            context,
            transport,
            true,
            side_effects,
            clock,
        )?;
        if !pull.success {
            return Ok(TeamMemoryBidirectionalSyncResult::failure(
                0,
                pull.error
                    .unwrap_or_else(|| "Team memory pull failed".to_string()),
            ));
        }

        let push = Self::push_team_memory_with_transport_side_effects_and_clock(
            state,
            context,
            transport,
            side_effects,
            clock,
        )?;
        if !push.success {
            return Ok(TeamMemoryBidirectionalSyncResult::failure(
                pull.files_written,
                push.error
                    .unwrap_or_else(|| "Team memory push failed".to_string()),
            ));
        }

        Ok(TeamMemoryBidirectionalSyncResult::success(
            pull.files_written,
            push.files_uploaded,
        ))
    }

    /// TS `pushTeamMemory()` 的可注入 runtime facade。
    pub fn push_team_memory(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
    ) -> io::Result<TeamMemoryPublicPushResult> {
        let mut side_effects = NoopTeamMemorySideEffects;
        Self::push_team_memory_with_side_effects(state, input, oauth, transport, &mut side_effects)
    }

    /// 带可注入副作用的 TS `pushTeamMemory()` facade。
    pub fn push_team_memory_with_side_effects(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<TeamMemoryPublicPushResult> {
        let mut clock = InstantTeamMemoryTelemetryClock::default();
        Self::push_team_memory_with_side_effects_and_clock(
            state,
            input,
            oauth,
            transport,
            side_effects,
            &mut clock,
        )
    }

    /// 带可注入副作用和计时器的 TS `pushTeamMemory()` facade。
    pub fn push_team_memory_with_side_effects_and_clock(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<TeamMemoryPublicPushResult> {
        let start_ms = clock.now_ms();
        match TeamMemorySyncContext::from_oauth_runtime(input, oauth) {
            Ok(context) => {
                let result = Self::push_team_memory_with_transport(state, &context, transport)?;
                let duration_ms = clock.now_ms().saturating_sub(start_ms);
                let public = TeamMemoryPublicPushResult::from_push_result(result);
                side_effects.log_push(TeamMemoryPushTelemetry::from_public_result(
                    &public,
                    duration_ms,
                ));
                Ok(public)
            }
            Err(error) => {
                let duration_ms = clock.now_ms().saturating_sub(start_ms);
                let result = match error {
                    TeamMemoryRuntimeError::NoGitHubRemote(_) => {
                        TeamMemoryPublicPushResult::failure("No git remote found", "no_repo")
                    }
                    TeamMemoryRuntimeError::OAuthUnavailable(_)
                    | TeamMemoryRuntimeError::TokenUnavailable(_)
                    | TeamMemoryRuntimeError::MissingScope(_) => {
                        TeamMemoryPublicPushResult::failure("OAuth not available", "no_oauth")
                    }
                };
                side_effects.log_push(TeamMemoryPushTelemetry::from_public_result(
                    &result,
                    duration_ms,
                ));
                Ok(result)
            }
        }
    }

    /// TS `syncTeamMemory()` 的可注入 runtime facade。
    ///
    /// 对齐 TS：先 skip ETag pull，再 push；若 pull 失败，`files_pulled` 为 0。
    pub fn sync_team_memory(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
    ) -> io::Result<TeamMemoryBidirectionalSyncResult> {
        let mut side_effects = NoopTeamMemorySideEffects;
        Self::sync_team_memory_with_side_effects(state, input, oauth, transport, &mut side_effects)
    }

    /// 带可注入副作用的 TS `syncTeamMemory()` facade。
    pub fn sync_team_memory_with_side_effects(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<TeamMemoryBidirectionalSyncResult> {
        let mut clock = InstantTeamMemoryTelemetryClock::default();
        Self::sync_team_memory_with_side_effects_and_clock(
            state,
            input,
            oauth,
            transport,
            side_effects,
            &mut clock,
        )
    }

    /// 带可注入副作用和计时器的 TS `syncTeamMemory()` facade。
    pub fn sync_team_memory_with_side_effects_and_clock(
        state: &mut SyncState,
        input: TeamMemoryRuntimeInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
        clock: &mut impl TeamMemoryTelemetryClock,
    ) -> io::Result<TeamMemoryBidirectionalSyncResult> {
        let start_ms = clock.now_ms();
        let context = match TeamMemorySyncContext::from_oauth_runtime(input, oauth) {
            Ok(context) => context,
            Err(error) => {
                let duration_ms = clock.now_ms().saturating_sub(start_ms);
                return Ok(match error {
                    TeamMemoryRuntimeError::NoGitHubRemote(_) => {
                        side_effects.log_pull(TeamMemoryPullTelemetry::failure(
                            "no_repo",
                            None,
                            duration_ms,
                        ));
                        TeamMemoryBidirectionalSyncResult::failure(0, "No git remote found")
                    }
                    TeamMemoryRuntimeError::OAuthUnavailable(_)
                    | TeamMemoryRuntimeError::TokenUnavailable(_)
                    | TeamMemoryRuntimeError::MissingScope(_) => {
                        side_effects.log_pull(TeamMemoryPullTelemetry::failure(
                            "no_oauth",
                            None,
                            duration_ms,
                        ));
                        TeamMemoryBidirectionalSyncResult::failure(0, "OAuth not available")
                    }
                });
            }
        };

        Self::sync_team_memory_with_transport_side_effects_and_clock(
            state,
            &context,
            transport,
            side_effects,
            clock,
        )
    }

    /// TS `startTeamMemoryWatcher()` 的可注入启动 facade。
    ///
    /// 本函数对齐 TS 启动门禁：TEAMMEM feature、team memory 配置、OAuth 可用性和
    /// github.com remote。门禁通过后先执行初始 pull，再确保本地 team 目录存在并返回
    /// 已启动的 watcher 状态机；真实 `fs.watch`/timer 由宿主 runtime 基于返回值接入。
    pub fn start_team_memory_watcher(
        state: &mut SyncState,
        input: TeamMemoryWatcherStartupInput,
        oauth: &mut OAuthService,
        transport: &mut impl TeamMemoryHttpTransport,
        side_effects: &mut impl TeamMemorySideEffects,
    ) -> io::Result<TeamMemoryWatcherStartupResult> {
        if !input.feature_enabled {
            return Ok(TeamMemoryWatcherStartupResult::skipped("feature_disabled"));
        }
        if !input.team_memory_enabled {
            return Ok(TeamMemoryWatcherStartupResult::skipped(
                "team_memory_disabled",
            ));
        }
        if !Self::is_team_memory_sync_available(&input.runtime, oauth) {
            return Ok(TeamMemoryWatcherStartupResult::skipped("sync_unavailable"));
        }

        let context = match TeamMemorySyncContext::from_oauth_runtime(input.runtime, oauth) {
            Ok(context) => context,
            Err(TeamMemoryRuntimeError::NoGitHubRemote(_)) => {
                return Ok(TeamMemoryWatcherStartupResult::skipped("no_github_remote"));
            }
            Err(_) => {
                return Ok(TeamMemoryWatcherStartupResult::skipped("sync_unavailable"));
            }
        };

        let initial_pull = Self::pull_team_memory_with_transport_and_side_effects(
            state,
            &context,
            transport,
            false,
            side_effects,
        )?;
        fs::create_dir_all(&context.team_root)?;
        log_team_memory_watcher_started(side_effects, &initial_pull, true);
        Ok(TeamMemoryWatcherStartupResult::started(initial_pull))
    }

    /// 校验来自服务端或本地枚举的团队记忆相对 key，并返回团队记忆目录内的绝对路径。
    ///
    /// 对齐 TS `validateTeamMemKey()` 的核心防护：拒绝 NUL、URL 编码穿越、
    /// Unicode 全角路径穿越字符、反斜杠、绝对路径、`..` 片段和符号链接逃逸。
    pub fn validate_team_memory_key(
        team_root: impl AsRef<Path>,
        relative_key: &str,
    ) -> Result<PathBuf, PathTraversalError> {
        TeamMemoryPaths::from_team_dir(team_root.as_ref())
            .validate_key(relative_key)
            .map_err(|err| PathTraversalError::new(err.to_string()))
    }

    /// 读取本地团队记忆目录，返回可上传 entries 和被跳过的 secret 文件。
    ///
    /// 对齐 TS `readLocalTeamMemory()`：递归读取普通文件，跳过不可读/超大文件，
    /// 上传前先执行 curated secret 扫描，并且只在学到服务端 cap 后稳定截断。
    pub fn read_local_team_memory(
        team_root: impl AsRef<Path>,
        max_entries: Option<usize>,
    ) -> io::Result<LocalTeamMemoryRead> {
        let team_root = team_root.as_ref();
        let mut result = LocalTeamMemoryRead::default();
        read_local_team_memory_dir(team_root, team_root, &mut result)?;
        if let Some(max_entries) = max_entries
            && result.entries.len() > max_entries
        {
            let capped = Self::apply_server_entry_cap(
                &result.entries,
                &SyncState {
                    server_max_entries: Some(max_entries),
                    ..SyncState::default()
                },
            );
            result.entries = capped;
        }
        Ok(result)
    }

    /// 将远端 entries 写入团队记忆目录，跳过非法 key、超大内容和未变化文件。
    ///
    /// 返回实际写入的文件数，对齐 TS `writeRemoteEntriesToLocal()` 的可观察行为。
    pub fn write_remote_entries_to_local(
        team_root: impl AsRef<Path>,
        entries: &HashMap<String, String>,
    ) -> io::Result<usize> {
        let team_root = team_root.as_ref();
        let mut written = 0;
        let mut keys = entries.keys().cloned().collect::<Vec<_>>();
        keys.sort();

        for key in keys {
            let Some(content) = entries.get(&key) else {
                continue;
            };
            if Self::is_entry_oversized(content) {
                continue;
            }
            let Ok(path) = Self::validate_team_memory_key(team_root, &key) else {
                continue;
            };
            if fs::read_to_string(&path).is_ok_and(|existing| existing == *content) {
                continue;
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, content)?;
            written += 1;
        }

        Ok(written)
    }

    /// 执行 TS `pushTeamMemory()` 的纯业务核心。
    ///
    /// 调用方负责 OAuth/repo/HTTP 细节；本函数负责本地 entries 已读后的 delta 计算、
    /// PUT body 分批、每批成功后的 checksum 状态更新、412 hash probe 后重试，以及
    /// 结构化 413 `serverMaxEntries` 学习。
    pub fn push_entries_with_remote(
        state: &mut SyncState,
        local_read: LocalTeamMemoryRead,
        remote: &mut impl TeamMemoryRemote,
    ) -> TeamMemoryPushResult {
        let entries = local_read.entries;
        let skipped_secrets = local_read.skipped_secrets;
        let local_hashes = entries
            .iter()
            .map(|(key, content)| (key.clone(), Self::hash_content(content)))
            .collect::<HashMap<_, _>>();
        let mut saw_conflict = false;
        let mut conflict_retries = 0;

        for conflict_attempt in 0..=MAX_CONFLICT_RETRIES {
            let delta = local_hashes
                .iter()
                .filter_map(|(key, local_hash)| {
                    if state.server_checksums.get(key) == Some(local_hash) {
                        None
                    } else {
                        entries
                            .get(key)
                            .map(|content| (key.clone(), content.clone()))
                    }
                })
                .collect::<HashMap<_, _>>();

            if delta.is_empty() {
                return TeamMemoryPushResult::success(
                    0,
                    None,
                    saw_conflict,
                    conflict_retries,
                    None,
                    skipped_secrets,
                );
            }

            let batches = Self::batch_delta_by_bytes(&delta);
            let put_batches = (batches.len() > 1).then_some(batches.len());
            let mut files_uploaded = 0;
            let mut last_success_checksum = None;
            let mut failed_result = None;

            for batch in batches {
                let result = remote.upload_batch(state, &batch);
                if !result.success {
                    failed_result = Some(result);
                    break;
                }

                if let Some(checksum) = result.checksum.clone() {
                    state.last_known_checksum = Some(checksum.clone());
                    last_success_checksum = Some(checksum);
                }
                for key in batch.keys() {
                    if let Some(hash) = local_hashes.get(key) {
                        state.server_checksums.insert(key.clone(), hash.clone());
                    }
                }
                files_uploaded += batch.len();
            }

            let Some(result) = failed_result else {
                return TeamMemoryPushResult::success(
                    files_uploaded,
                    last_success_checksum,
                    saw_conflict,
                    conflict_retries,
                    put_batches,
                    skipped_secrets,
                );
            };

            if !result.conflict {
                state.apply_upload_failure(&result);
                return TeamMemoryPushResult::failure(
                    files_uploaded,
                    false,
                    result
                        .error
                        .unwrap_or_else(|| "Team memory upload failed".to_string()),
                    result.error_type,
                    result.http_status,
                    conflict_retries,
                    put_batches,
                    result.server_error_code,
                    result.server_max_entries,
                    result.server_received_entries,
                    skipped_secrets,
                );
            }

            saw_conflict = true;
            if conflict_attempt >= MAX_CONFLICT_RETRIES {
                return TeamMemoryPushResult::failure(
                    0,
                    true,
                    "Conflict resolution failed after retries",
                    Some(TeamMemoryUploadErrorType::Unknown),
                    Some(412),
                    conflict_retries,
                    None,
                    None,
                    None,
                    None,
                    skipped_secrets,
                );
            }

            conflict_retries += 1;

            let probe = remote.fetch_hashes(state);
            if !probe.success {
                return TeamMemoryPushResult::failure(
                    0,
                    true,
                    format!(
                        "Conflict resolution hashes probe failed: {}",
                        probe.error.unwrap_or_else(|| "unknown error".to_string())
                    ),
                    Some(TeamMemoryUploadErrorType::Unknown),
                    None,
                    conflict_retries,
                    None,
                    None,
                    None,
                    None,
                    skipped_secrets,
                );
            }
            let Some(entry_checksums) = probe.entry_checksums else {
                return TeamMemoryPushResult::failure(
                    0,
                    true,
                    "Conflict resolution hashes probe failed: missing entryChecksums",
                    Some(TeamMemoryUploadErrorType::Unknown),
                    None,
                    conflict_retries,
                    None,
                    None,
                    None,
                    None,
                    skipped_secrets,
                );
            };
            state.refresh_server_checksums(probe.checksum, entry_checksums);
        }

        TeamMemoryPushResult::failure(
            0,
            saw_conflict,
            "Unexpected end of conflict resolution loop",
            Some(TeamMemoryUploadErrorType::Unknown),
            None,
            conflict_retries,
            None,
            None,
            None,
            None,
            skipped_secrets,
        )
    }

    /// 执行 TS `pullTeamMemory()` 在 fetch 成功/失败之后的纯业务核心。
    ///
    /// 调用方负责 OAuth/repo/HTTP 和缓存清理；本函数负责 304/404/data 分支、
    /// 刷新 `server_checksums`、将远端 entries 写到本地目录并返回可观察结果。
    pub fn pull_fetched_to_local(
        state: &mut SyncState,
        team_root: impl AsRef<Path>,
        fetch: TeamMemoryFetchResult,
    ) -> io::Result<TeamMemoryPullResult> {
        if !fetch.success {
            return Ok(TeamMemoryPullResult::failure(
                fetch
                    .error
                    .unwrap_or_else(|| "Team memory fetch failed".to_string()),
            ));
        }

        if fetch.not_modified {
            if let Some(checksum) = fetch.checksum {
                state.last_known_checksum = Some(checksum);
            }
            return Ok(TeamMemoryPullResult::success(0, 0, true));
        }

        if fetch.is_empty || fetch.data.is_none() {
            state.mark_remote_empty();
            return Ok(TeamMemoryPullResult::success(0, 0, false));
        }

        let Some(data) = fetch.data else {
            return Ok(TeamMemoryPullResult::failure(
                "Team memory response marked successful but contained no data",
            ));
        };
        let entries = data.entries;
        let entry_count = entries.len();
        state.last_known_checksum = Some(data.checksum);
        state.server_checksums.clear();
        if let Some(entry_checksums) = data.entry_checksums {
            state.server_checksums = entry_checksums;
        }

        let files_written = Self::write_remote_entries_to_local(team_root, &entries)?;
        Ok(TeamMemoryPullResult::success(
            files_written,
            entry_count,
            false,
        ))
    }

    /// 添加记忆条目。
    pub fn add_entry(&mut self, key: String, value: String, author: String) -> bool {
        if !self.can_write() && self.current_user.is_some() {
            return false;
        }
        if Self::is_entry_oversized(&value) {
            return false;
        }
        if self.config.secret_scan {
            let scan = self.scan_secrets(&value);
            if scan.has_secrets {
                return false;
            }
        }
        if self.entries.len() >= self.config.max_entries {
            return false;
        }

        let version = self.entries.get(&key).map(|e| e.version + 1).unwrap_or(1);
        self.entries.insert(
            key.clone(),
            TeamMemoryEntry {
                key,
                value,
                author,
                timestamp: chrono::Utc::now(),
                version,
                tags: Vec::new(),
                shared: true,
            },
        );
        true
    }

    /// 删除记忆条目。
    pub fn remove_entry(&mut self, key: &str) -> bool {
        if !self.can_write() {
            return false;
        }
        // 非管理员不能删除他人的条目
        if !self.is_admin()
            && let Some(entry) = self.entries.get(key)
            && let Some(user_id) = &self.current_user
            && &entry.author != user_id
        {
            return false;
        }
        self.entries.remove(key).is_some()
    }

    /// 获取条目。
    pub fn get_entry(&self, key: &str) -> Option<&TeamMemoryEntry> {
        self.entries.get(key)
    }

    /// 获取所有条目。
    pub fn entries(&self) -> Vec<&TeamMemoryEntry> {
        self.entries.values().collect()
    }

    /// 按作者过滤条目。
    pub fn entries_by_author(&self, author: &str) -> Vec<&TeamMemoryEntry> {
        self.entries
            .values()
            .filter(|e| e.author == author)
            .collect()
    }

    /// 按标签过滤条目。
    pub fn entries_by_tag(&self, tag: &str) -> Vec<&TeamMemoryEntry> {
        self.entries
            .values()
            .filter(|e| e.tags.iter().any(|t| t == tag))
            .collect()
    }

    /// 合并远程条目。
    pub fn merge_remote(&mut self, remote_entries: Vec<TeamMemoryEntry>) -> SyncResult {
        let mut added = 0;
        let mut updated = 0;
        let mut conflicts = 0;
        let mut skipped = 0;
        let mut skipped_secrets = 0;
        let mut skipped_oversized = 0;

        for remote in remote_entries {
            if Self::is_entry_oversized(&remote.value) {
                skipped += 1;
                skipped_oversized += 1;
                continue;
            }
            if self.config.secret_scan && self.scan_secrets(&remote.value).has_secrets {
                skipped += 1;
                skipped_secrets += 1;
                continue;
            }
            match self.entries.get(&remote.key) {
                Some(local) => {
                    match self.config.merge_strategy {
                        MergeStrategy::Latest => {
                            if remote.version > local.version {
                                self.entries.insert(remote.key.clone(), remote);
                                updated += 1;
                            }
                        }
                        MergeStrategy::Remote => {
                            self.entries.insert(remote.key.clone(), remote);
                            updated += 1;
                        }
                        MergeStrategy::Local => {
                            // 保留本地
                        }
                        MergeStrategy::Manual => {
                            conflicts += 1;
                        }
                    }
                }
                None => {
                    if self.entries.len() < self.config.max_entries {
                        self.entries.insert(remote.key.clone(), remote);
                        added += 1;
                    } else {
                        skipped += 1;
                    }
                }
            }
        }

        let result = SyncResult {
            added,
            updated,
            conflicts,
            skipped,
            skipped_secrets,
            skipped_oversized,
        };
        self.sync_history.push(result.clone());
        result
    }

    /// 获取同步历史。
    pub fn sync_history(&self) -> &[SyncResult] {
        &self.sync_history
    }

    /// 获取成员列表。
    pub fn members(&self) -> Vec<&TeamMember> {
        self.members.values().collect()
    }

    /// 获取条目数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 计算字符串作为 JSON 字符串序列化后的 UTF-8 字节数。
fn json_string_byte_len(value: &str) -> usize {
    serde_json::to_string(value)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX)
}

/// 从 JSON value 读取正整数。
fn json_positive_usize(value: &serde_json::Value) -> Option<usize> {
    let number = value.as_u64()?;
    if number == 0 {
        None
    } else {
        usize::try_from(number).ok()
    }
}

fn encode_query_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => encoded.push(char::from(*byte)),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn header_value<'a>(headers: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(header_key, _)| header_key.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

fn strip_etag_quotes(value: &str) -> String {
    value.trim_matches('"').to_string()
}

fn json_string_record(value: &serde_json::Value) -> Option<HashMap<String, String>> {
    let object = value.as_object()?;
    object
        .iter()
        .map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_string())))
        .collect()
}

fn read_local_team_memory_dir(
    team_root: &Path,
    dir: &Path,
    result: &mut LocalTeamMemoryRead,
) -> io::Result<()> {
    let dir_entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(());
        }
        Err(err) => return Err(err),
    };

    for entry in dir_entries {
        let entry = entry?;
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            read_local_team_memory_dir(team_root, &path, result)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.len() as usize > MAX_ENTRY_SIZE_BYTES {
            result.skipped_oversized += 1;
            continue;
        }
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(_) => continue,
        };
        let Some(rel_path) = relative_team_memory_key(team_root, &path) else {
            continue;
        };
        if TeamMemorySyncService::validate_team_memory_key(team_root, &rel_path).is_err() {
            continue;
        }
        let matches = CuratedSecretScanner::new().scan(&content);
        if let Some(first_match) = matches.first() {
            result.skipped_secrets.push(SkippedSecretFile {
                path: rel_path,
                rule_id: first_match.rule_id.clone(),
                label: first_match.label.clone(),
            });
            continue;
        }
        result.entries.insert(rel_path, content);
    }

    Ok(())
}

fn snapshot_team_memory_dir(
    root: &Path,
) -> io::Result<HashMap<PathBuf, TeamMemoryPollingFileState>> {
    let mut snapshot = HashMap::new();
    snapshot_team_memory_dir_inner(root, root, &mut snapshot)?;
    Ok(snapshot)
}

fn snapshot_team_memory_dir_inner(
    root: &Path,
    dir: &Path,
    snapshot: &mut HashMap<PathBuf, TeamMemoryPollingFileState>,
) -> io::Result<()> {
    let dir_entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(());
        }
        Err(err) => return Err(err),
    };

    for entry in dir_entries {
        let entry = entry?;
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            snapshot_team_memory_dir_inner(root, &path, snapshot)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let Some(rel_path) = relative_team_memory_key(root, &path) else {
            continue;
        };
        snapshot.insert(
            PathBuf::from(rel_path),
            TeamMemoryPollingFileState {
                len: metadata.len(),
                modified: metadata.modified().ok(),
            },
        );
    }
    Ok(())
}

fn relative_team_memory_key(team_root: &Path, path: &Path) -> Option<String> {
    let rel_path = path.strip_prefix(team_root).ok()?;
    Some(
        rel_path
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth::{OAuthConfig, OAuthService, OAuthToken};
    use std::collections::VecDeque;
    use tempfile::tempdir;

    #[derive(Default)]
    struct MockRemote {
        uploads: Vec<HashMap<String, String>>,
        upload_results: VecDeque<TeamMemoryUploadResult>,
        hash_results: VecDeque<TeamMemoryHashesResult>,
    }

    #[derive(Default)]
    struct MockHttpTransport {
        requests: Vec<(
            TeamMemoryHttpMethod,
            String,
            HashMap<String, String>,
            Option<String>,
        )>,
        responses: VecDeque<Result<TeamMemoryHttpResponse, String>>,
    }

    impl MockHttpTransport {
        fn with_responses(responses: Vec<Result<TeamMemoryHttpResponse, String>>) -> Self {
            Self {
                requests: Vec::new(),
                responses: responses.into(),
            }
        }
    }

    impl TeamMemoryHttpTransport for MockHttpTransport {
        fn send(
            &mut self,
            request: &TeamMemorySyncRequest,
            headers: &HashMap<String, String>,
            body: Option<String>,
        ) -> Result<TeamMemoryHttpResponse, String> {
            self.requests
                .push((request.method, request.url(), headers.clone(), body));
            self.responses
                .pop_front()
                .unwrap_or_else(|| Err("missing mock response".to_string()))
        }
    }

    #[derive(Default)]
    struct RecordingSideEffects {
        pull_events: Vec<TeamMemoryPullTelemetry>,
        push_events: Vec<TeamMemoryPushTelemetry>,
        watcher_started_events: Vec<TeamMemoryWatcherStartedTelemetry>,
        watcher_suppressed_events: Vec<TeamMemoryWatcherSuppressedTelemetry>,
        watcher_cleared_reasons: Vec<String>,
        cache_clears: usize,
    }

    impl TeamMemorySideEffects for RecordingSideEffects {
        fn log_pull(&mut self, event: TeamMemoryPullTelemetry) {
            self.pull_events.push(event);
        }

        fn log_push(&mut self, event: TeamMemoryPushTelemetry) {
            self.push_events.push(event);
        }

        fn log_watcher_started(&mut self, event: TeamMemoryWatcherStartedTelemetry) {
            self.watcher_started_events.push(event);
        }

        fn log_watcher_push_suppressed(&mut self, event: TeamMemoryWatcherSuppressedTelemetry) {
            self.watcher_suppressed_events.push(event);
        }

        fn log_watcher_suppression_cleared(&mut self, reason: String) {
            self.watcher_cleared_reasons.push(reason);
        }

        fn clear_memory_file_caches(&mut self) {
            self.cache_clears += 1;
        }
    }

    struct StepClock {
        now_ms: u64,
        step_ms: u64,
    }

    impl StepClock {
        fn new(start_ms: u64, step_ms: u64) -> Self {
            Self {
                now_ms: start_ms,
                step_ms,
            }
        }
    }

    impl TeamMemoryTelemetryClock for StepClock {
        fn now_ms(&mut self) -> u64 {
            let current = self.now_ms;
            self.now_ms += self.step_ms;
            current
        }
    }

    impl MockRemote {
        fn with_upload_results(results: Vec<TeamMemoryUploadResult>) -> Self {
            Self {
                upload_results: results.into(),
                ..Self::default()
            }
        }
    }

    impl TeamMemoryRemote for MockRemote {
        fn upload_batch(
            &mut self,
            _state: &SyncState,
            entries: &HashMap<String, String>,
        ) -> TeamMemoryUploadResult {
            self.uploads.push(entries.clone());
            self.upload_results.pop_front().unwrap_or_else(|| {
                TeamMemoryUploadResult::success(Some("sha256:auto".to_string()), None)
            })
        }

        fn fetch_hashes(&mut self, _state: &SyncState) -> TeamMemoryHashesResult {
            self.hash_results
                .pop_front()
                .unwrap_or_else(|| TeamMemoryHashesResult::success(None, HashMap::new()))
        }
    }

    fn create_service() -> TeamMemorySyncService {
        let config = TeamMemorySyncConfig {
            enabled: true,
            secret_scan: true,
            ..Default::default()
        };
        let mut service = TeamMemorySyncService::new(config);
        service.add_member(TeamMember {
            id: "user1".to_string(),
            name: "Alice".to_string(),
            permission: PermissionLevel::Admin,
            active: true,
        });
        service.set_current_user("user1");
        service
    }

    #[test]
    fn team_memory_secret_scan() {
        let config = TeamMemorySyncConfig::default();
        let service = TeamMemorySyncService::new(config);
        let token = "ghp_123456789012345678901234567890123456";
        let result = service.scan_secrets(&format!("token {token}"));
        assert!(result.has_secrets);
        assert_eq!(result.secret_types, vec!["GitHub PAT"]);
        assert_eq!(result.risk_level, 10);
        assert!(!format!("{result:?}").contains(token));
    }

    #[test]
    fn team_memory_secret_scan_ignores_generic_keywords() {
        let config = TeamMemorySyncConfig::default();
        let service = TeamMemorySyncService::new(config);
        let result =
            service.scan_secrets("Document says api_key placeholder and password rotation");
        assert!(!result.has_secrets);
        assert_eq!(result.risk_level, 0);
    }

    #[test]
    fn team_memory_secret_scan_detects_ts_curated_rules() {
        let config = TeamMemorySyncConfig::default();
        let service = TeamMemorySyncService::new(config);
        let result = service.scan_secrets(&format!("SG.{} ", "a".repeat(66)));
        assert!(result.has_secrets);
        assert_eq!(result.secret_types, vec!["SendGrid API Token"]);
        assert!(result.suggestions[0].contains("SendGrid API Token"));
    }

    #[test]
    fn team_memory_hash_content_matches_ts_format() {
        let hash = TeamMemorySyncService::hash_content("hello");
        assert_eq!(
            hash,
            "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn team_memory_compute_delta_uses_server_checksums() {
        let mut entries = HashMap::new();
        entries.insert("same.md".to_string(), "unchanged".to_string());
        entries.insert("changed.md".to_string(), "local edit".to_string());
        entries.insert("new.md".to_string(), "new content".to_string());

        let mut state = SyncState::default();
        state.server_checksums.insert(
            "same.md".to_string(),
            TeamMemorySyncService::hash_content("unchanged"),
        );
        state.server_checksums.insert(
            "changed.md".to_string(),
            TeamMemorySyncService::hash_content("server copy"),
        );

        let delta = TeamMemorySyncService::compute_delta(&entries, &state);
        assert_eq!(delta.len(), 2);
        assert!(!delta.contains_key("same.md"));
        assert_eq!(delta.get("changed.md").unwrap(), "local edit");
        assert_eq!(delta.get("new.md").unwrap(), "new content");
    }

    #[test]
    fn team_memory_mark_uploaded_updates_server_checksums() {
        let mut entries = HashMap::new();
        entries.insert("a.md".to_string(), "uploaded".to_string());
        let mut state = SyncState::default();

        TeamMemorySyncService::mark_uploaded(&mut state, &entries);

        assert_eq!(
            state.server_checksums.get("a.md").unwrap(),
            &TeamMemorySyncService::hash_content("uploaded")
        );
        assert!(TeamMemorySyncService::compute_delta(&entries, &state).is_empty());
    }

    #[test]
    fn team_memory_sync_state_mark_remote_empty_clears_stale_checksums() {
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:old".to_string());
        state
            .server_checksums
            .insert("stale.md".to_string(), "sha256:stale".to_string());

        state.mark_remote_empty();

        assert!(state.last_known_checksum.is_none());
        assert!(state.server_checksums.is_empty());
    }

    #[test]
    fn team_memory_sync_state_refreshes_hash_probe_results() {
        let mut state = SyncState::default();
        state
            .server_checksums
            .insert("old.md".to_string(), "sha256:old".to_string());
        let mut hashes = HashMap::new();
        hashes.insert("new.md".to_string(), "sha256:new".to_string());

        state.refresh_server_checksums(Some("sha256:etag".to_string()), hashes);

        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:etag"));
        assert!(!state.server_checksums.contains_key("old.md"));
        assert_eq!(
            state.server_checksums.get("new.md").map(String::as_str),
            Some("sha256:new")
        );
    }

    #[test]
    fn team_memory_apply_server_entry_cap_is_stable_and_only_after_learned_cap() {
        let mut entries = HashMap::new();
        entries.insert("z.md".to_string(), "z".to_string());
        entries.insert("a.md".to_string(), "a".to_string());
        entries.insert("m.md".to_string(), "m".to_string());

        let mut state = SyncState::default();
        let uncapped = TeamMemorySyncService::apply_server_entry_cap(&entries, &state);
        assert_eq!(uncapped.len(), 3);

        state.learn_server_max_entries(2);
        let capped = TeamMemorySyncService::apply_server_entry_cap(&entries, &state);

        assert_eq!(capped.len(), 2);
        assert!(capped.contains_key("a.md"));
        assert!(capped.contains_key("m.md"));
        assert!(!capped.contains_key("z.md"));
    }

    #[test]
    fn team_memory_parse_structured_413_too_many_entries() {
        let body = r#"{
            "error": {
                "details": {
                    "error_code": "team_memory_too_many_entries",
                    "max_entries": 50,
                    "received_entries": 57
                }
            }
        }"#;

        let parsed = TeamMemorySyncService::parse_too_many_entries_error(body).unwrap();

        assert_eq!(parsed.error_code, "team_memory_too_many_entries");
        assert_eq!(parsed.max_entries, 50);
        assert_eq!(parsed.received_entries, 57);
    }

    #[test]
    fn team_memory_parse_structured_413_rejects_wrong_or_non_positive_shapes() {
        assert!(TeamMemorySyncService::parse_too_many_entries_error(
            r#"{"error":{"details":{"error_code":"other","max_entries":50,"received_entries":57}}}"#
        )
        .is_none());
        assert!(TeamMemorySyncService::parse_too_many_entries_error(
            r#"{"error":{"details":{"error_code":"team_memory_too_many_entries","max_entries":0,"received_entries":57}}}"#
        )
        .is_none());
        assert!(TeamMemorySyncService::parse_too_many_entries_error(
            r#"{"error":{"details":{"error_code":"team_memory_too_many_entries","max_entries":50}}}"#
        )
        .is_none());
    }

    #[test]
    fn team_memory_upload_result_learns_server_cap_only_for_non_conflict_failure() {
        let parsed = TeamMemorySyncService::parse_too_many_entries_error(
            r#"{"error":{"details":{"error_code":"team_memory_too_many_entries","max_entries":25,"received_entries":30}}}"#,
        )
        .unwrap();
        let result = TeamMemoryUploadResult::too_many_entries(parsed);
        let mut state = SyncState::default();

        state.apply_upload_failure(&result);
        assert_eq!(state.server_max_entries, Some(25));

        let mut conflict_state = SyncState::default();
        conflict_state.apply_upload_failure(&TeamMemoryUploadResult::conflict());
        assert_eq!(conflict_state.server_max_entries, None);
    }

    #[test]
    fn team_memory_response_data_parses_ts_camel_case_shape() {
        let response: TeamMemoryResponseData = serde_json::from_str(
            r#"{
                "organizationId": "org",
                "repo": "owner/repo",
                "version": 3,
                "lastModified": "2026-01-01T00:00:00Z",
                "checksum": "sha256:abc",
                "content": {
                    "entries": {
                        "MEMORY.md": "hello"
                    },
                    "entryChecksums": {
                        "MEMORY.md": "sha256:entry"
                    }
                }
            }"#,
        )
        .unwrap();

        let data = response.into_team_memory_data();

        assert_eq!(data.organization_id, "org");
        assert_eq!(data.repo, "owner/repo");
        assert_eq!(data.version, 3);
        assert_eq!(data.last_modified, "2026-01-01T00:00:00Z");
        assert_eq!(data.checksum, "sha256:abc");
        assert_eq!(
            data.entries.get("MEMORY.md").map(String::as_str),
            Some("hello")
        );
        assert_eq!(
            data.entry_checksums
                .as_ref()
                .and_then(|hashes| hashes.get("MEMORY.md"))
                .map(String::as_str),
            Some("sha256:entry")
        );
    }

    #[test]
    fn team_memory_response_data_treats_missing_entry_checksums_as_legacy() {
        let response: TeamMemoryResponseData = serde_json::from_str(
            r#"{
                "organizationId": "org",
                "repo": "owner/repo",
                "version": 3,
                "lastModified": "2026-01-01T00:00:00Z",
                "checksum": "sha256:abc",
                "content": {
                    "entries": {
                        "MEMORY.md": "hello"
                    }
                }
            }"#,
        )
        .unwrap();

        let data = response.into_team_memory_data();

        assert_eq!(data.entries.len(), 1);
        assert!(data.entry_checksums.is_none());
    }

    #[test]
    fn team_memory_request_builds_endpoint_and_auth_headers_like_ts() {
        let request = TeamMemorySyncRequest::get("https://api.example.test/", "owner/repo name")
            .with_view("hashes")
            .with_if_none_match("\"sha256:old\"")
            .with_if_match("sha256:match");

        assert_eq!(
            request.url(),
            "https://api.example.test/api/poem_code/team_memory?repo=owner%2Frepo%20name&view=hashes"
        );

        let headers = request.headers("token", "poem-code-test", "beta-value");

        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("Bearer token")
        );
        assert_eq!(
            headers.get("poemai-beta").map(String::as_str),
            Some("beta-value")
        );
        assert_eq!(
            headers.get("User-Agent").map(String::as_str),
            Some("poem-code-test")
        );
        assert_eq!(
            headers.get("If-None-Match").map(String::as_str),
            Some("\"sha256:old\"")
        );
        assert_eq!(
            headers.get("If-Match").map(String::as_str),
            Some("\"sha256:match\"")
        );
    }

    #[test]
    fn team_memory_context_from_remote_url_uses_github_repo_slug() {
        let root = tempdir().unwrap();
        let context = TeamMemorySyncContext::from_remote_url(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            "token",
            "ua",
            "beta",
        )
        .unwrap();

        assert_eq!(context.repo_slug, "owner/repo");
        let request = TeamMemorySyncRequest::get(&context.base_url, &context.repo_slug);
        assert_eq!(
            request.url(),
            "https://api.example.test/api/poem_code/team_memory?repo=owner%2Frepo"
        );
    }

    #[test]
    fn team_memory_context_from_remote_url_rejects_non_github_remotes() {
        let root = tempdir().unwrap();

        for remote in [
            "git@ghe.example.com:owner/repo.git",
            "git@github.com-work:owner/repo.git",
            "https://github.com/owner/repo/extra.git",
        ] {
            let error = TeamMemorySyncContext::from_remote_url(
                root.path(),
                "https://api.example.test",
                remote,
                "token",
                "ua",
                "beta",
            )
            .unwrap_err();
            assert!(error.contains("No github.com git remote found"), "{remote}");
        }
    }

    fn team_memory_oauth_service(scope: &str, expires_in: u64) -> OAuthService {
        let mut oauth = OAuthService::new_mock(OAuthConfig {
            client_id: "test".to_string(),
            redirect_uri: "http://localhost:3000".to_string(),
            auth_endpoint: "https://auth.example.test".to_string(),
            token_endpoint: "https://token.example.test".to_string(),
            scopes: vec![
                POEM_AI_PROFILE_SCOPE.to_string(),
                POEM_AI_INFERENCE_SCOPE.to_string(),
            ],
            base_api_url: "https://api.example.test".to_string(),
        });
        oauth.set_token(OAuthToken {
            access_token: "token".to_string(),
            refresh_token: Some("mock_refresh".to_string()),
            expires_in,
            token_type: "Bearer".to_string(),
            scope: Some(scope.to_string()),
            created_at: chrono::Utc::now(),
        });
        oauth
    }

    #[test]
    fn team_memory_runtime_context_matches_ts_oauth_gate_and_defaults_beta() {
        let root = tempdir().unwrap();
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test/",
            "git@github.com:owner/repo.git",
            true,
            true,
            "poem-code-test",
        );
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );

        assert!(TeamMemorySyncContext::is_available_from_runtime(
            &input, &oauth
        ));

        let context = TeamMemorySyncContext::from_oauth_runtime(input, &mut oauth).unwrap();

        assert_eq!(context.team_root, root.path());
        assert_eq!(context.base_url, "https://api.example.test/");
        assert_eq!(context.repo_slug, "owner/repo");
        assert_eq!(context.access_token, "token");
        assert_eq!(context.user_agent, "poem-code-test");
        assert_eq!(context.beta_header, OAUTH_BETA_HEADER);
    }

    #[test]
    fn team_memory_runtime_context_refreshes_token_before_use() {
        let root = tempdir().unwrap();
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "https://github.com/owner/repo.git",
            true,
            true,
            "ua",
        )
        .with_beta_header("custom-beta");
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            60,
        );

        let context = TeamMemorySyncContext::from_oauth_runtime(input, &mut oauth).unwrap();

        assert_eq!(context.access_token, "refreshed_mock_refresh");
        assert_eq!(context.beta_header, "custom-beta");
    }

    #[test]
    fn team_memory_runtime_context_rejects_missing_oauth_preconditions() {
        let root = tempdir().unwrap();
        let base_input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );

        let mut third_party = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let mut input = base_input.clone();
        input.is_first_party_provider = false;
        assert!(matches!(
            TeamMemorySyncContext::from_oauth_runtime(input, &mut third_party),
            Err(TeamMemoryRuntimeError::OAuthUnavailable(_))
        ));

        let mut non_first_party_base = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let mut input = base_input.clone();
        input.is_first_party_anthropic_base_url = false;
        assert!(matches!(
            TeamMemorySyncContext::from_oauth_runtime(input, &mut non_first_party_base),
            Err(TeamMemoryRuntimeError::OAuthUnavailable(_))
        ));

        let mut missing_scope = team_memory_oauth_service(POEM_AI_INFERENCE_SCOPE, 3600);
        assert!(matches!(
            TeamMemorySyncContext::from_oauth_runtime(base_input.clone(), &mut missing_scope),
            Err(TeamMemoryRuntimeError::MissingScope(scope)) if scope.contains(POEM_AI_PROFILE_SCOPE)
        ));

        let mut no_github_remote = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@ghe.example.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        assert!(matches!(
            TeamMemorySyncContext::from_oauth_runtime(input, &mut no_github_remote),
            Err(TeamMemoryRuntimeError::NoGitHubRemote(_))
        ));
    }

    #[test]
    fn team_memory_public_pull_rejects_oauth_and_repo_before_http() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        let mut transport = MockHttpTransport::default();
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            false,
            true,
            "ua",
        );

        let result = TeamMemorySyncService::pull_team_memory(
            &mut state,
            input,
            &mut oauth,
            &mut transport,
            false,
        )
        .unwrap();

        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("OAuth not available"));
        assert!(transport.requests.is_empty());

        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@ghe.example.com:owner/repo.git",
            true,
            true,
            "ua",
        );

        let result = TeamMemorySyncService::pull_team_memory(
            &mut state,
            input,
            &mut oauth,
            &mut transport,
            false,
        )
        .unwrap();

        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("No git remote found"));
        assert!(transport.requests.is_empty());
    }

    #[test]
    fn team_memory_public_push_rejects_oauth_and_repo_with_ts_error_types() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        let mut transport = MockHttpTransport::default();

        let mut oauth = team_memory_oauth_service(POEM_AI_PROFILE_SCOPE, 3600);
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let result =
            TeamMemorySyncService::push_team_memory(&mut state, input, &mut oauth, &mut transport)
                .unwrap();

        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("OAuth not available"));
        assert_eq!(result.error_type.as_deref(), Some("no_oauth"));
        assert!(transport.requests.is_empty());

        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@ghe.example.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let result =
            TeamMemorySyncService::push_team_memory(&mut state, input, &mut oauth, &mut transport)
                .unwrap();

        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("No git remote found"));
        assert_eq!(result.error_type.as_deref(), Some("no_repo"));
        assert!(transport.requests.is_empty());
    }

    #[test]
    fn team_memory_public_pull_uses_runtime_context_for_http_request() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:old".to_string());
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "poem-code-test",
        )
        .with_beta_header("custom-beta");
        let mut transport =
            MockHttpTransport::with_responses(vec![Ok(TeamMemoryHttpResponse::new(304, ""))]);

        let result = TeamMemorySyncService::pull_team_memory(
            &mut state,
            input,
            &mut oauth,
            &mut transport,
            false,
        )
        .unwrap();

        assert!(result.success);
        assert!(result.not_modified);
        assert_eq!(transport.requests.len(), 1);
        let (_, url, headers, _) = &transport.requests[0];
        assert_eq!(
            url,
            "https://api.example.test/api/poem_code/team_memory?repo=owner%2Frepo"
        );
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("Bearer token")
        );
        assert_eq!(
            headers.get("poemai-beta").map(String::as_str),
            Some("custom-beta")
        );
        assert_eq!(
            headers.get("User-Agent").map(String::as_str),
            Some("poem-code-test")
        );
        assert_eq!(
            headers.get("If-None-Match").map(String::as_str),
            Some("\"sha256:old\"")
        );
    }

    #[test]
    fn team_memory_public_pull_logs_telemetry_and_clears_cache_after_writes() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:remote",
                    "content":{"entries":{"remote.md":"remote"},"entryChecksums":{"remote.md":"sha256:remote"}}
                }"#,
            ),
        )]);
        let mut side_effects = RecordingSideEffects::default();
        let mut clock = StepClock::new(100, 37);

        let result = TeamMemorySyncService::pull_team_memory_with_side_effects_and_clock(
            &mut state,
            input,
            &mut oauth,
            &mut transport,
            false,
            &mut side_effects,
            &mut clock,
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_written, 1);
        assert_eq!(side_effects.cache_clears, 1);
        assert_eq!(
            side_effects.pull_events,
            vec![TeamMemoryPullTelemetry {
                success: true,
                files_written: 1,
                not_modified: false,
                error_type: None,
                status: None,
                duration_ms: 37,
            }]
        );
    }

    #[test]
    fn team_memory_public_pull_logs_no_oauth_without_cache_clear() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            false,
            true,
            "ua",
        );
        let mut transport = MockHttpTransport::default();
        let mut side_effects = RecordingSideEffects::default();
        let mut clock = StepClock::new(200, 11);

        let result = TeamMemorySyncService::pull_team_memory_with_side_effects_and_clock(
            &mut state,
            input,
            &mut oauth,
            &mut transport,
            false,
            &mut side_effects,
            &mut clock,
        )
        .unwrap();

        assert!(!result.success);
        assert_eq!(side_effects.cache_clears, 0);
        assert_eq!(
            side_effects.pull_events,
            vec![TeamMemoryPullTelemetry {
                success: false,
                files_written: 0,
                not_modified: false,
                error_type: Some("no_oauth".to_string()),
                status: None,
                duration_ms: 11,
            }]
        );
        assert!(transport.requests.is_empty());
    }

    #[test]
    fn team_memory_public_push_logs_telemetry() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("local.md"), "local").unwrap();
        let mut state = SyncState::default();
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(200, r#"{"checksum":"sha256:pushed"}"#),
        )]);
        let mut side_effects = RecordingSideEffects::default();
        let mut clock = StepClock::new(300, 19);

        let result = TeamMemorySyncService::push_team_memory_with_side_effects_and_clock(
            &mut state,
            input,
            &mut oauth,
            &mut transport,
            &mut side_effects,
            &mut clock,
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(
            side_effects.push_events,
            vec![TeamMemoryPushTelemetry {
                success: true,
                files_uploaded: 1,
                conflict: false,
                conflict_retries: 0,
                error_type: None,
                status: None,
                put_batches: None,
                error_code: None,
                server_max_entries: None,
                server_received_entries: None,
                duration_ms: 19,
            }]
        );
    }

    #[test]
    fn team_memory_public_push_logs_structured_413_telemetry() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("a.md"), "a".repeat(80_000)).unwrap();
        fs::write(root.path().join("m.md"), "m".repeat(80_000)).unwrap();
        fs::write(root.path().join("z.md"), "z".repeat(80_000)).unwrap();
        let mut state = SyncState::default();
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let mut transport = MockHttpTransport::with_responses(vec![
            Ok(TeamMemoryHttpResponse::new(
                200,
                r#"{"checksum":"sha256:first"}"#,
            )),
            Ok(TeamMemoryHttpResponse::new(
                413,
                r#"{"error":{"details":{"error_code":"team_memory_too_many_entries","max_entries":2,"received_entries":3}}}"#,
            )),
        ]);
        let mut side_effects = RecordingSideEffects::default();
        let mut clock = StepClock::new(500, 23);

        let result = TeamMemorySyncService::push_team_memory_with_side_effects_and_clock(
            &mut state,
            input,
            &mut oauth,
            &mut transport,
            &mut side_effects,
            &mut clock,
        )
        .unwrap();

        assert!(!result.success);
        assert_eq!(result.files_uploaded, 2);
        assert_eq!(result.put_batches, Some(2));
        assert_eq!(
            side_effects.push_events,
            vec![TeamMemoryPushTelemetry {
                success: false,
                files_uploaded: 2,
                conflict: false,
                conflict_retries: 0,
                error_type: Some("unknown".to_string()),
                status: Some(413),
                put_batches: Some(2),
                error_code: Some("team_memory_too_many_entries".to_string()),
                server_max_entries: Some(2),
                server_received_entries: Some(3),
                duration_ms: 23,
            }]
        );
    }

    #[test]
    fn team_memory_watcher_debounces_and_executes_push() {
        let mut watcher = TeamMemoryWatcherState::started();

        assert_eq!(
            watcher.on_file_event(TeamMemoryWatcherEvent::Write),
            vec![TeamMemoryWatcherAction::ArmDebounce {
                delay_ms: TEAM_MEMORY_WATCHER_DEBOUNCE_MS
            }]
        );
        assert!(watcher.has_pending_changes);
        assert!(watcher.debounce_armed);

        assert_eq!(
            watcher.on_file_event(TeamMemoryWatcherEvent::Unknown),
            vec![TeamMemoryWatcherAction::ArmDebounce {
                delay_ms: TEAM_MEMORY_WATCHER_DEBOUNCE_MS
            }]
        );
        assert_eq!(
            watcher.on_debounce_elapsed(),
            vec![TeamMemoryWatcherAction::ExecutePush]
        );
        assert!(!watcher.debounce_armed);
    }

    #[test]
    fn team_memory_watcher_rearms_if_debounce_fires_during_push() {
        let mut watcher = TeamMemoryWatcherState::started();
        watcher.on_file_event(TeamMemoryWatcherEvent::Write);
        watcher.on_push_started();

        assert_eq!(
            watcher.on_debounce_elapsed(),
            vec![TeamMemoryWatcherAction::ArmDebounce {
                delay_ms: TEAM_MEMORY_WATCHER_DEBOUNCE_MS
            }]
        );
        assert!(watcher.debounce_armed);
        assert!(watcher.has_pending_changes);
    }

    #[test]
    fn team_memory_watcher_suppresses_permanent_failures_until_unlink() {
        let mut watcher = TeamMemoryWatcherState::started();
        watcher.on_file_event(TeamMemoryWatcherEvent::Write);
        watcher.on_push_started();
        let failure = TeamMemoryPublicPushResult::failure("OAuth not available", "no_oauth");

        assert_eq!(
            watcher.on_push_finished(&failure),
            vec![TeamMemoryWatcherAction::LogPushSuppressed {
                reason: "no_oauth".to_string(),
                status: None,
            }]
        );
        assert_eq!(watcher.push_suppressed_reason.as_deref(), Some("no_oauth"));
        assert!(
            watcher
                .on_file_event(TeamMemoryWatcherEvent::Write)
                .is_empty()
        );

        assert_eq!(
            watcher.on_file_event(TeamMemoryWatcherEvent::Unlink),
            vec![
                TeamMemoryWatcherAction::LogSuppressionCleared {
                    reason: "no_oauth".to_string(),
                },
                TeamMemoryWatcherAction::ArmDebounce {
                    delay_ms: TEAM_MEMORY_WATCHER_DEBOUNCE_MS
                },
            ]
        );
        assert!(watcher.push_suppressed_reason.is_none());
    }

    #[test]
    fn team_memory_watcher_side_effects_log_ts_events() {
        let mut side_effects = RecordingSideEffects::default();
        let actions = vec![
            TeamMemoryWatcherAction::LogPushSuppressed {
                reason: "http_413".to_string(),
                status: Some(413),
            },
            TeamMemoryWatcherAction::LogSuppressionCleared {
                reason: "http_413".to_string(),
            },
            TeamMemoryWatcherAction::ExecutePush,
        ];

        apply_team_memory_watcher_side_effects(&actions, &mut side_effects);

        assert_eq!(
            side_effects.watcher_suppressed_events,
            vec![TeamMemoryWatcherSuppressedTelemetry {
                reason: "http_413".to_string(),
                status: Some(413),
            }]
        );
        assert_eq!(side_effects.watcher_cleared_reasons, vec!["http_413"]);
    }

    #[test]
    fn team_memory_watcher_started_event_matches_ts_payload() {
        let mut side_effects = RecordingSideEffects::default();
        let pull = TeamMemoryPullResult::success(3, 8, false);

        log_team_memory_watcher_started(&mut side_effects, &pull, true);

        assert_eq!(
            side_effects.watcher_started_events,
            vec![TeamMemoryWatcherStartedTelemetry {
                initial_pull_success: true,
                initial_files_pulled: 3,
                watcher_started: true,
                server_has_content: true,
            }]
        );

        let failed_pull = TeamMemoryPullResult::failure("No git remote found");
        log_team_memory_watcher_started(&mut side_effects, &failed_pull, true);
        assert_eq!(
            side_effects.watcher_started_events[1],
            TeamMemoryWatcherStartedTelemetry {
                initial_pull_success: false,
                initial_files_pulled: 0,
                watcher_started: true,
                server_has_content: false,
            }
        );
    }

    #[test]
    fn team_memory_watcher_startup_gates_before_http() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let runtime = TeamMemoryRuntimeInput::new(
            root.path().join("team"),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let mut transport = MockHttpTransport::default();
        let mut side_effects = RecordingSideEffects::default();

        let result = TeamMemorySyncService::start_team_memory_watcher(
            &mut state,
            TeamMemoryWatcherStartupInput::new(runtime, false, true),
            &mut oauth,
            &mut transport,
            &mut side_effects,
        )
        .unwrap();

        assert_eq!(
            result,
            TeamMemoryWatcherStartupResult::skipped("feature_disabled")
        );
        assert!(transport.requests.is_empty());
        assert!(side_effects.watcher_started_events.is_empty());
    }

    #[test]
    fn team_memory_watcher_startup_pulls_creates_dir_and_logs_started() {
        let root = tempdir().unwrap();
        let team_root = root.path().join("team");
        let mut state = SyncState::default();
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let runtime = TeamMemoryRuntimeInput::new(
            &team_root,
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:pulled",
                    "content":{"entries":{"remote.md":"remote"},"entryChecksums":{"remote.md":"sha256:remote"}}
                }"#,
            ),
        )]);
        let mut side_effects = RecordingSideEffects::default();

        let result = TeamMemorySyncService::start_team_memory_watcher(
            &mut state,
            TeamMemoryWatcherStartupInput::new(runtime, true, true),
            &mut oauth,
            &mut transport,
            &mut side_effects,
        )
        .unwrap();

        assert!(result.started);
        assert!(result.skipped_reason.is_none());
        assert_eq!(
            result.watcher_state,
            Some(TeamMemoryWatcherState::started())
        );
        assert_eq!(
            result.initial_pull,
            Some(TeamMemoryPullResult::success(1, 1, false))
        );
        assert!(team_root.exists());
        assert_eq!(
            side_effects.watcher_started_events,
            vec![TeamMemoryWatcherStartedTelemetry {
                initial_pull_success: true,
                initial_files_pulled: 1,
                watcher_started: true,
                server_has_content: true,
            }]
        );
        assert_eq!(side_effects.cache_clears, 1);
    }

    #[test]
    fn team_memory_watcher_session_notify_then_debounce_executes_push() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("local.md"), "local").unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            OAUTH_BETA_HEADER,
        );
        let mut session = TeamMemoryWatcherSession::started(context, SyncState::default());
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(200, r#"{"checksum":"sha256:pushed"}"#),
        )]);
        let mut side_effects = RecordingSideEffects::default();
        let mut clock = StepClock::new(1_000, 17);

        assert_eq!(
            session.notify_write(&mut side_effects),
            vec![TeamMemoryWatcherAction::ArmDebounce {
                delay_ms: TEAM_MEMORY_WATCHER_DEBOUNCE_MS
            }]
        );
        let actions = session
            .on_debounce_elapsed(&mut transport, &mut side_effects, &mut clock)
            .unwrap();

        assert_eq!(actions, vec![TeamMemoryWatcherAction::ExecutePush]);
        assert!(!session.watcher_state.has_pending_changes);
        assert_eq!(transport.requests.len(), 1);
        assert_eq!(side_effects.push_events.len(), 1);
        assert!(side_effects.push_events[0].success);
        assert_eq!(side_effects.push_events[0].files_uploaded, 1);
        assert_eq!(
            session.sync_state.server_checksums.get("local.md"),
            Some(&TeamMemorySyncService::hash_content("local"))
        );
    }

    #[test]
    fn team_memory_watcher_session_suppresses_permanent_push_failure() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("local.md"), "local").unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            OAUTH_BETA_HEADER,
        );
        let mut session = TeamMemoryWatcherSession::started(context, SyncState::default());
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(403, r#"{"error":"forbidden"}"#),
        )]);
        let mut side_effects = RecordingSideEffects::default();
        let mut clock = StepClock::new(2_000, 11);

        session.notify_write(&mut side_effects);
        session
            .on_debounce_elapsed(&mut transport, &mut side_effects, &mut clock)
            .unwrap();

        assert_eq!(
            session.watcher_state.push_suppressed_reason.as_deref(),
            Some("http_403")
        );
        assert_eq!(
            side_effects.watcher_suppressed_events,
            vec![TeamMemoryWatcherSuppressedTelemetry {
                reason: "http_403".to_string(),
                status: Some(403),
            }]
        );
        assert!(session.notify_write(&mut side_effects).is_empty());
    }

    #[test]
    fn team_memory_watcher_session_stop_flushes_pending_changes() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("local.md"), "local").unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            OAUTH_BETA_HEADER,
        );
        let mut session = TeamMemoryWatcherSession::started(context, SyncState::default());
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(200, r#"{"checksum":"sha256:pushed"}"#),
        )]);
        let mut side_effects = RecordingSideEffects::default();
        let mut clock = StepClock::new(3_000, 13);

        session.on_file_event(TeamMemoryWatcherEvent::Write, &mut side_effects);
        let actions = session
            .stop(&mut transport, &mut side_effects, &mut clock)
            .unwrap();

        assert_eq!(
            actions,
            vec![
                TeamMemoryWatcherAction::ClearDebounce,
                TeamMemoryWatcherAction::CloseWatcher,
                TeamMemoryWatcherAction::ExecutePush,
            ]
        );
        assert_eq!(transport.requests.len(), 1);
        assert!(!session.watcher_state.watcher_started);
        assert!(!session.watcher_state.has_pending_changes);
    }

    #[test]
    fn team_memory_polling_watcher_detects_write_and_unlink() {
        let root = tempdir().unwrap();
        let mut watcher = TeamMemoryPollingWatcher::new(root.path());

        fs::write(root.path().join("a.md"), "a").unwrap();
        assert!(watcher.poll().unwrap().is_empty());

        fs::write(root.path().join("a.md"), "changed").unwrap();
        fs::create_dir(root.path().join("nested")).unwrap();
        fs::write(root.path().join("nested").join("b.md"), "b").unwrap();
        assert_eq!(watcher.poll().unwrap(), vec![TeamMemoryWatcherEvent::Write]);

        fs::remove_file(root.path().join("a.md")).unwrap();
        assert_eq!(
            watcher.poll().unwrap(),
            vec![TeamMemoryWatcherEvent::Unlink]
        );
    }

    #[test]
    fn team_memory_polling_watcher_feeds_session_actions() {
        let root = tempdir().unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            OAUTH_BETA_HEADER,
        );
        let mut session = TeamMemoryWatcherSession::started(context, SyncState::default());
        let mut watcher = TeamMemoryPollingWatcher::new(root.path());
        let mut side_effects = RecordingSideEffects::default();

        fs::write(root.path().join("a.md"), "a").unwrap();
        assert!(
            watcher
                .poll_session(&mut session, &mut side_effects)
                .unwrap()
                .is_empty()
        );

        fs::write(root.path().join("a.md"), "changed").unwrap();
        assert_eq!(
            watcher
                .poll_session(&mut session, &mut side_effects)
                .unwrap(),
            vec![TeamMemoryWatcherAction::ArmDebounce {
                delay_ms: TEAM_MEMORY_WATCHER_DEBOUNCE_MS
            }]
        );
        assert!(session.watcher_state.has_pending_changes);
    }

    #[test]
    fn team_memory_watcher_permanent_failure_classification_matches_ts() {
        let no_repo = TeamMemoryPublicPushResult::failure("No git remote found", "no_repo");
        assert!(TeamMemoryWatcherState::is_permanent_failure(&no_repo));

        let mut forbidden = TeamMemoryPublicPushResult::failure("forbidden", "auth");
        forbidden.http_status = Some(403);
        assert!(TeamMemoryWatcherState::is_permanent_failure(&forbidden));

        let mut conflict = TeamMemoryPublicPushResult::failure("conflict", "conflict");
        conflict.http_status = Some(409);
        assert!(!TeamMemoryWatcherState::is_permanent_failure(&conflict));

        let mut rate_limited = TeamMemoryPublicPushResult::failure("rate limited", "network");
        rate_limited.http_status = Some(429);
        assert!(!TeamMemoryWatcherState::is_permanent_failure(&rate_limited));
    }

    #[test]
    fn team_memory_watcher_stop_flushes_pending_unsuppressed_changes() {
        let mut watcher = TeamMemoryWatcherState::started();
        watcher.on_file_event(TeamMemoryWatcherEvent::Write);

        assert_eq!(
            watcher.stop(),
            vec![
                TeamMemoryWatcherAction::ClearDebounce,
                TeamMemoryWatcherAction::CloseWatcher,
                TeamMemoryWatcherAction::ExecutePush,
            ]
        );

        let mut suppressed = TeamMemoryWatcherState::started();
        suppressed.on_file_event(TeamMemoryWatcherEvent::Write);
        suppressed.push_suppressed_reason = Some("http_413".to_string());

        assert_eq!(
            suppressed.stop(),
            vec![
                TeamMemoryWatcherAction::ClearDebounce,
                TeamMemoryWatcherAction::CloseWatcher,
            ]
        );
    }

    #[test]
    fn team_memory_public_sync_pulls_with_skip_cache_then_pushes() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("local.md"), "local").unwrap();
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:cached".to_string());
        let mut oauth = team_memory_oauth_service(
            &format!("{POEM_AI_PROFILE_SCOPE} {POEM_AI_INFERENCE_SCOPE}"),
            3600,
        );
        let input = TeamMemoryRuntimeInput::new(
            root.path(),
            "https://api.example.test",
            "git@github.com:owner/repo.git",
            true,
            true,
            "ua",
        );
        let mut transport = MockHttpTransport::with_responses(vec![
            Ok(TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:pulled",
                    "content":{"entries":{"remote.md":"remote"},"entryChecksums":{"remote.md":"sha256:remote"}}
                }"#,
            )),
            Ok(TeamMemoryHttpResponse::new(
                200,
                r#"{"checksum":"sha256:pushed"}"#,
            )),
        ]);

        let result =
            TeamMemorySyncService::sync_team_memory(&mut state, input, &mut oauth, &mut transport)
                .unwrap();

        assert!(result.success);
        assert_eq!(result.files_pulled, 1);
        assert_eq!(result.files_pushed, 2);
        assert_eq!(transport.requests.len(), 2);
        assert_eq!(transport.requests[0].0, TeamMemoryHttpMethod::Get);
        assert_eq!(transport.requests[1].0, TeamMemoryHttpMethod::Put);
        assert!(!transport.requests[0].2.contains_key("If-None-Match"));
    }

    #[test]
    fn team_memory_parse_fetch_response_maps_200_304_404_and_parse_failure() {
        let body = r#"{
            "organizationId": "org",
            "repo": "owner/repo",
            "version": 1,
            "lastModified": "2026-01-01T00:00:00Z",
            "checksum": "sha256:body",
            "content": {
                "entries": {"MEMORY.md": "hello"},
                "entryChecksums": {"MEMORY.md": "sha256:entry"}
            }
        }"#;

        let ok = TeamMemorySyncService::parse_fetch_response(
            TeamMemoryHttpResponse::new(200, body),
            None,
        );
        assert!(ok.success);
        assert_eq!(ok.http_status, Some(200));
        assert_eq!(ok.checksum.as_deref(), Some("sha256:body"));
        assert_eq!(
            ok.data
                .as_ref()
                .and_then(|data| data.entries.get("MEMORY.md"))
                .map(String::as_str),
            Some("hello")
        );

        let not_modified = TeamMemorySyncService::parse_fetch_response(
            TeamMemoryHttpResponse::new(304, ""),
            Some("\"sha256:old\""),
        );
        assert!(not_modified.success);
        assert!(not_modified.not_modified);
        assert_eq!(not_modified.checksum.as_deref(), Some("sha256:old"));

        let empty =
            TeamMemorySyncService::parse_fetch_response(TeamMemoryHttpResponse::new(404, ""), None);
        assert!(empty.success);
        assert!(empty.is_empty);

        let invalid = TeamMemorySyncService::parse_fetch_response(
            TeamMemoryHttpResponse::new(200, r#"{"bad":true}"#),
            None,
        );
        assert!(!invalid.success);
        assert_eq!(invalid.error_type.as_deref(), Some("parse"));
        assert!(invalid.skip_retry);
    }

    #[test]
    fn team_memory_parse_hashes_response_requires_entry_checksums() {
        let ok = TeamMemorySyncService::parse_hashes_response(
            TeamMemoryHttpResponse::new(
                200,
                r#"{"checksum":"sha256:hashes","entryChecksums":{"a.md":"sha256:a"}}"#,
            )
            .with_header("etag", "\"sha256:etag\""),
        );
        assert!(ok.success);
        assert_eq!(ok.checksum.as_deref(), Some("sha256:hashes"));
        assert_eq!(
            ok.entry_checksums
                .as_ref()
                .and_then(|hashes| hashes.get("a.md"))
                .map(String::as_str),
            Some("sha256:a")
        );

        let empty =
            TeamMemorySyncService::parse_hashes_response(TeamMemoryHttpResponse::new(404, ""));
        assert!(empty.success);
        assert!(empty.entry_checksums.unwrap().is_empty());

        let missing = TeamMemorySyncService::parse_hashes_response(TeamMemoryHttpResponse::new(
            200,
            r#"{"checksum":"sha256:missing"}"#,
        ));
        assert!(!missing.success);
        assert!(missing.error.unwrap().contains("entryChecksums"));
    }

    #[test]
    fn team_memory_parse_upload_response_maps_success_conflict_and_413() {
        let ok = TeamMemorySyncService::parse_upload_response(TeamMemoryHttpResponse::new(
            200,
            r#"{"checksum":"sha256:uploaded","lastModified":"2026-01-01T00:00:00Z"}"#,
        ));
        assert!(ok.success);
        assert_eq!(ok.checksum.as_deref(), Some("sha256:uploaded"));
        assert_eq!(ok.last_modified.as_deref(), Some("2026-01-01T00:00:00Z"));

        let conflict =
            TeamMemorySyncService::parse_upload_response(TeamMemoryHttpResponse::new(412, ""));
        assert!(!conflict.success);
        assert!(conflict.conflict);
        assert_eq!(conflict.http_status, Some(412));

        let too_many = TeamMemorySyncService::parse_upload_response(TeamMemoryHttpResponse::new(
            413,
            r#"{"error":{"details":{"error_code":"team_memory_too_many_entries","max_entries":25,"received_entries":30}}}"#,
        ));
        assert!(!too_many.success);
        assert_eq!(
            too_many.server_error_code.as_deref(),
            Some("team_memory_too_many_entries")
        );
        assert_eq!(too_many.server_max_entries, Some(25));
        assert_eq!(too_many.server_received_entries, Some(30));

        let auth =
            TeamMemorySyncService::parse_upload_response(TeamMemoryHttpResponse::new(401, ""));
        assert!(!auth.success);
        assert_eq!(auth.error_type, Some(TeamMemoryUploadErrorType::Auth));
    }

    #[test]
    fn team_memory_fetch_once_sends_get_with_auth_and_if_none_match() {
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:remote",
                    "content":{"entries":{"MEMORY.md":"hello"},"entryChecksums":{"MEMORY.md":"sha256:entry"}}
                }"#,
            ),
        )]);

        let result = TeamMemorySyncService::fetch_team_memory_once(
            &mut transport,
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
            Some("\"sha256:old\""),
        );

        assert!(result.success);
        assert_eq!(transport.requests.len(), 1);
        let (_, url, headers, body) = &transport.requests[0];
        assert_eq!(
            url,
            "https://api.example.test/api/poem_code/team_memory?repo=owner%2Frepo"
        );
        assert!(body.is_none());
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some("Bearer token")
        );
        assert_eq!(
            headers.get("If-None-Match").map(String::as_str),
            Some("\"sha256:old\"")
        );
    }

    #[test]
    fn team_memory_fetch_hashes_once_sends_view_hashes() {
        let mut transport =
            MockHttpTransport::with_responses(vec![Ok(TeamMemoryHttpResponse::new(
                200,
                r#"{"checksum":"sha256:hashes","entryChecksums":{"a.md":"sha256:a"}}"#,
            ))]);

        let result = TeamMemorySyncService::fetch_team_memory_hashes_once(
            &mut transport,
            "https://api.example.test/",
            "owner/repo",
            "token",
            "ua",
            "beta",
        );

        assert!(result.success);
        let (_, url, headers, body) = &transport.requests[0];
        assert_eq!(
            url,
            "https://api.example.test/api/poem_code/team_memory?repo=owner%2Frepo&view=hashes"
        );
        assert!(body.is_none());
        assert_eq!(headers.get("poemai-beta").map(String::as_str), Some("beta"));
    }

    #[test]
    fn team_memory_upload_once_sends_put_body_and_if_match() {
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(200, r#"{"checksum":"sha256:uploaded"}"#),
        )]);
        let mut entries = HashMap::new();
        entries.insert("MEMORY.md".to_string(), "hello".to_string());

        let result = TeamMemorySyncService::upload_team_memory_once(
            &mut transport,
            "https://api.example.test/",
            "owner/repo",
            "token",
            "ua",
            "beta",
            &entries,
            Some("\"sha256:match\""),
        );

        assert!(result.success);
        assert_eq!(result.checksum.as_deref(), Some("sha256:uploaded"));
        let (method, url, headers, body) = &transport.requests[0];
        assert_eq!(*method, TeamMemoryHttpMethod::Put);
        assert_eq!(
            url,
            "https://api.example.test/api/poem_code/team_memory?repo=owner%2Frepo"
        );
        assert_eq!(
            headers.get("If-Match").map(String::as_str),
            Some("\"sha256:match\"")
        );
        assert_eq!(
            headers.get("Content-Type").map(String::as_str),
            Some("application/json")
        );
        let body: serde_json::Value = serde_json::from_str(body.as_ref().unwrap()).unwrap();
        assert_eq!(body["entries"]["MEMORY.md"], "hello");
    }

    #[test]
    fn team_memory_http_transport_error_maps_to_network_results() {
        let mut fetch_transport =
            MockHttpTransport::with_responses(vec![Err("network down".to_string())]);
        let fetch = TeamMemorySyncService::fetch_team_memory_once(
            &mut fetch_transport,
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
            None,
        );
        assert!(!fetch.success);
        assert_eq!(fetch.error_type.as_deref(), Some("network"));

        let mut upload_transport =
            MockHttpTransport::with_responses(vec![Err("network down".to_string())]);
        let upload = TeamMemorySyncService::upload_team_memory_once(
            &mut upload_transport,
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
            &HashMap::new(),
            None,
        );
        assert!(!upload.success);
        assert_eq!(upload.error_type, Some(TeamMemoryUploadErrorType::Network));
    }

    #[test]
    fn team_memory_fetch_retry_succeeds_without_extra_attempts() {
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:first",
                    "content":{"entries":{"MEMORY.md":"hello"},"entryChecksums":{"MEMORY.md":"sha256:entry"}}
                }"#,
            ),
        )]);
        let mut delays = Vec::new();

        let result = TeamMemorySyncService::fetch_team_memory_with_sleeper(
            &mut transport,
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
            None,
            |delay_ms| delays.push(delay_ms),
        );

        assert!(result.success);
        assert_eq!(transport.requests.len(), 1);
        assert!(delays.is_empty());
    }

    #[test]
    fn team_memory_fetch_retry_respects_skip_retry_parse_failure() {
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(200, r#"{"bad":true}"#),
        )]);
        let mut delays = Vec::new();

        let result = TeamMemorySyncService::fetch_team_memory_with_sleeper(
            &mut transport,
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
            None,
            |delay_ms| delays.push(delay_ms),
        );

        assert!(!result.success);
        assert!(result.skip_retry);
        assert_eq!(result.error_type.as_deref(), Some("parse"));
        assert_eq!(transport.requests.len(), 1);
        assert!(delays.is_empty());
    }

    #[test]
    fn team_memory_fetch_retry_retries_network_failure_then_succeeds() {
        let mut transport = MockHttpTransport::with_responses(vec![
            Err("network down".to_string()),
            Ok(TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:second",
                    "content":{"entries":{"MEMORY.md":"hello"},"entryChecksums":{"MEMORY.md":"sha256:entry"}}
                }"#,
            )),
        ]);
        let mut delays = Vec::new();

        let result = TeamMemorySyncService::fetch_team_memory_with_sleeper(
            &mut transport,
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
            Some("sha256:old"),
            |delay_ms| delays.push(delay_ms),
        );

        assert!(result.success);
        assert_eq!(result.checksum.as_deref(), Some("sha256:second"));
        assert_eq!(transport.requests.len(), 2);
        assert_eq!(delays, vec![500]);
        assert!(transport.requests.iter().all(|(_, _, headers, _)| {
            headers.get("If-None-Match").map(String::as_str) == Some("\"sha256:old\"")
        }));
    }

    #[test]
    fn team_memory_fetch_retry_stops_after_max_retries() {
        let mut transport = MockHttpTransport::with_responses(vec![
            Err("network 1".to_string()),
            Err("network 2".to_string()),
            Err("network 3".to_string()),
            Err("network 4".to_string()),
        ]);
        let mut delays = Vec::new();

        let result = TeamMemorySyncService::fetch_team_memory_with_sleeper(
            &mut transport,
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
            None,
            |delay_ms| delays.push(delay_ms),
        );

        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("network 4"));
        assert_eq!(result.error_type.as_deref(), Some("network"));
        assert_eq!(transport.requests.len(), MAX_RETRIES + 1);
        assert_eq!(delays, vec![500, 1_000, 2_000]);
    }

    #[test]
    fn team_memory_retry_delay_bounds_match_ts_exponential_base_and_jitter_range() {
        assert_eq!(TeamMemorySyncService::team_memory_retry_delay_ms(1), 500);
        assert_eq!(TeamMemorySyncService::team_memory_retry_delay_ms(2), 1_000);
        assert_eq!(TeamMemorySyncService::team_memory_retry_delay_ms(3), 2_000);
        assert_eq!(
            TeamMemorySyncService::team_memory_retry_delay_bounds(3),
            (2_000, 2_500)
        );
    }

    #[test]
    fn team_memory_pull_with_transport_fetches_and_writes_to_context_root() {
        let root = tempdir().unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
        );
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:remote",
                    "content":{"entries":{"MEMORY.md":"hello"},"entryChecksums":{"MEMORY.md":"sha256:entry"}}
                }"#,
            ),
        )]);
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:old".to_string());

        let result = TeamMemorySyncService::pull_team_memory_with_transport(
            &mut state,
            &context,
            &mut transport,
            false,
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_written, 1);
        assert_eq!(result.entry_count, 1);
        assert_eq!(
            fs::read_to_string(root.path().join("MEMORY.md")).unwrap(),
            "hello"
        );
        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:remote"));
        assert_eq!(
            state.server_checksums.get("MEMORY.md").map(String::as_str),
            Some("sha256:entry")
        );
        let (_, _, headers, _) = &transport.requests[0];
        assert_eq!(
            headers.get("If-None-Match").map(String::as_str),
            Some("\"sha256:old\"")
        );
    }

    #[test]
    fn team_memory_pull_with_transport_skip_etag_cache_omits_if_none_match() {
        let root = tempdir().unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
        );
        let mut transport =
            MockHttpTransport::with_responses(vec![Ok(TeamMemoryHttpResponse::new(304, ""))]);
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:old".to_string());

        let result = TeamMemorySyncService::pull_team_memory_with_transport(
            &mut state,
            &context,
            &mut transport,
            true,
        )
        .unwrap();

        assert!(result.success);
        assert!(result.not_modified);
        let (_, _, headers, _) = &transport.requests[0];
        assert!(!headers.contains_key("If-None-Match"));
    }

    #[test]
    fn team_memory_push_with_transport_reads_local_and_uploads_delta() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("MEMORY.md"), "local edit").unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
        );
        let mut transport = MockHttpTransport::with_responses(vec![Ok(
            TeamMemoryHttpResponse::new(200, r#"{"checksum":"sha256:uploaded"}"#),
        )]);
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:old".to_string());

        let result = TeamMemorySyncService::push_team_memory_with_transport(
            &mut state,
            &context,
            &mut transport,
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_uploaded, 1);
        assert_eq!(result.checksum.as_deref(), Some("sha256:uploaded"));
        assert_eq!(
            state.server_checksums.get("MEMORY.md").map(String::as_str),
            Some(TeamMemorySyncService::hash_content("local edit").as_str())
        );
        let (method, _, headers, body) = &transport.requests[0];
        assert_eq!(*method, TeamMemoryHttpMethod::Put);
        assert_eq!(
            headers.get("If-Match").map(String::as_str),
            Some("\"sha256:old\"")
        );
        let body: serde_json::Value = serde_json::from_str(body.as_ref().unwrap()).unwrap();
        assert_eq!(body["entries"]["MEMORY.md"], "local edit");
    }

    #[test]
    fn team_memory_sync_with_transport_pulls_then_pushes_delta() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("local.md"), "local").unwrap();
        let context = TeamMemorySyncContext::new(
            root.path(),
            "https://api.example.test",
            "owner/repo",
            "token",
            "ua",
            "beta",
        );
        let mut transport = MockHttpTransport::with_responses(vec![
            Ok(TeamMemoryHttpResponse::new(
                200,
                r#"{
                    "organizationId":"org",
                    "repo":"owner/repo",
                    "version":1,
                    "lastModified":"2026-01-01T00:00:00Z",
                    "checksum":"sha256:pulled",
                    "content":{"entries":{"remote.md":"remote"},"entryChecksums":{"remote.md":"sha256:remote"}}
                }"#,
            )),
            Ok(TeamMemoryHttpResponse::new(
                200,
                r#"{"checksum":"sha256:pushed"}"#,
            )),
        ]);
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:old".to_string());

        let result = TeamMemorySyncService::sync_team_memory_with_transport(
            &mut state,
            &context,
            &mut transport,
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_pulled, 1);
        assert_eq!(result.files_pushed, 2);
        assert_eq!(
            fs::read_to_string(root.path().join("remote.md")).unwrap(),
            "remote"
        );
        assert_eq!(transport.requests.len(), 2);
        assert_eq!(transport.requests[0].0, TeamMemoryHttpMethod::Get);
        assert_eq!(transport.requests[1].0, TeamMemoryHttpMethod::Put);
        assert!(!transport.requests[0].2.contains_key("If-None-Match"));
        assert_eq!(
            transport.requests[1].2.get("If-Match").map(String::as_str),
            Some("\"sha256:pulled\"")
        );
        let body: serde_json::Value =
            serde_json::from_str(transport.requests[1].3.as_ref().unwrap()).unwrap();
        assert_eq!(body["entries"]["local.md"], "local");
        assert_eq!(body["entries"]["remote.md"], "remote");
    }

    #[test]
    fn team_memory_validate_key_rejects_traversal_vectors() {
        let root = tempdir().unwrap();

        for key in [
            "../outside.md",
            "/absolute.md",
            "nested\\windows.md",
            "%2e%2e%2fsecret.md",
            "safe\0name.md",
            "\u{ff0e}\u{ff0e}\u{ff0f}secret.md",
        ] {
            assert!(
                TeamMemorySyncService::validate_team_memory_key(root.path(), key).is_err(),
                "{key} should be rejected"
            );
        }

        let valid =
            TeamMemorySyncService::validate_team_memory_key(root.path(), "nested/MEMORY.md")
                .unwrap();
        assert!(valid.ends_with(Path::new("nested").join("MEMORY.md")));
    }

    #[test]
    fn team_memory_read_local_skips_secret_oversized_and_caps_stably() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("nested")).unwrap();
        fs::write(root.path().join("z.md"), "z").unwrap();
        fs::write(root.path().join("a.md"), "a").unwrap();
        fs::write(root.path().join("nested").join("m.md"), "m").unwrap();
        fs::write(
            root.path().join("secret.md"),
            "token ghp_123456789012345678901234567890123456",
        )
        .unwrap();
        fs::write(
            root.path().join("large.md"),
            "x".repeat(MAX_ENTRY_SIZE_BYTES + 1),
        )
        .unwrap();

        let result = TeamMemorySyncService::read_local_team_memory(root.path(), Some(2)).unwrap();

        assert_eq!(result.entries.len(), 2);
        assert!(result.entries.contains_key("a.md"));
        assert!(result.entries.contains_key("nested/m.md"));
        assert!(!result.entries.contains_key("z.md"));
        assert_eq!(result.skipped_oversized, 1);
        assert_eq!(result.skipped_secrets.len(), 1);
        assert_eq!(result.skipped_secrets[0].path, "secret.md");
        assert_eq!(result.skipped_secrets[0].rule_id, "github-pat");
    }

    #[test]
    fn team_memory_write_remote_entries_validates_and_skips_unchanged() {
        let root = tempdir().unwrap();
        let mut entries = HashMap::new();
        entries.insert("nested/a.md".to_string(), "first".to_string());
        entries.insert("../escape.md".to_string(), "nope".to_string());
        entries.insert("large.md".to_string(), "x".repeat(MAX_ENTRY_SIZE_BYTES + 1));

        let written =
            TeamMemorySyncService::write_remote_entries_to_local(root.path(), &entries).unwrap();

        assert_eq!(written, 1);
        assert_eq!(
            fs::read_to_string(root.path().join("nested").join("a.md")).unwrap(),
            "first"
        );
        assert!(!root.path().join("large.md").exists());
        assert!(!root.path().join("..").join("escape.md").exists());

        let written_again =
            TeamMemorySyncService::write_remote_entries_to_local(root.path(), &entries).unwrap();
        assert_eq!(written_again, 0);
    }

    #[test]
    fn team_memory_push_entries_uploads_delta_and_updates_state_per_batch() {
        let mut state = SyncState::default();
        let mut entries = HashMap::new();
        entries.insert("same.md".to_string(), "same".to_string());
        entries.insert("changed.md".to_string(), "changed".to_string());
        state.server_checksums.insert(
            "same.md".to_string(),
            TeamMemorySyncService::hash_content("same"),
        );
        let mut remote = MockRemote::with_upload_results(vec![TeamMemoryUploadResult::success(
            Some("sha256:etag1".to_string()),
            None,
        )]);

        let result = TeamMemorySyncService::push_entries_with_remote(
            &mut state,
            LocalTeamMemoryRead {
                entries,
                skipped_secrets: vec![SkippedSecretFile {
                    path: "secret.md".to_string(),
                    rule_id: "github-pat".to_string(),
                    label: "GitHub PAT".to_string(),
                }],
                skipped_oversized: 0,
            },
            &mut remote,
        );

        assert!(result.success);
        assert_eq!(result.files_uploaded, 1);
        assert_eq!(result.checksum.as_deref(), Some("sha256:etag1"));
        assert_eq!(result.skipped_secrets.len(), 1);
        assert_eq!(remote.uploads.len(), 1);
        assert!(remote.uploads[0].contains_key("changed.md"));
        assert!(!remote.uploads[0].contains_key("same.md"));
        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:etag1"));
        assert_eq!(
            state.server_checksums.get("changed.md").map(String::as_str),
            Some(TeamMemorySyncService::hash_content("changed").as_str())
        );
    }

    #[test]
    fn team_memory_push_entries_conflict_probe_tightens_delta_and_converges() {
        let mut entries = HashMap::new();
        entries.insert("a.md".to_string(), "ours".to_string());
        entries.insert("b.md".to_string(), "also ours".to_string());
        let mut state = SyncState::default();
        let mut remote = MockRemote::with_upload_results(vec![
            TeamMemoryUploadResult::conflict(),
            TeamMemoryUploadResult::success(Some("sha256:final".to_string()), None),
        ]);
        let mut hashes = HashMap::new();
        hashes.insert(
            "a.md".to_string(),
            TeamMemorySyncService::hash_content("ours"),
        );
        remote
            .hash_results
            .push_back(TeamMemoryHashesResult::success(
                Some("sha256:probe".to_string()),
                hashes,
            ));

        let result = TeamMemorySyncService::push_entries_with_remote(
            &mut state,
            LocalTeamMemoryRead {
                entries,
                skipped_secrets: Vec::new(),
                skipped_oversized: 0,
            },
            &mut remote,
        );

        assert!(result.success);
        assert!(result.conflict);
        assert_eq!(result.conflict_retries, 1);
        assert!(result.put_batches.is_none());
        assert_eq!(result.files_uploaded, 1);
        assert_eq!(remote.uploads.len(), 2);
        assert_eq!(remote.uploads[0].len(), 2);
        assert!(!remote.uploads[1].contains_key("a.md"));
        assert!(remote.uploads[1].contains_key("b.md"));
        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:final"));
    }

    #[test]
    fn team_memory_push_entries_partial_batch_failure_keeps_committed_checksums() {
        let mut entries = HashMap::new();
        entries.insert("a.md".to_string(), "a".repeat(80_000));
        entries.insert("m.md".to_string(), "m".repeat(80_000));
        entries.insert("z.md".to_string(), "z".repeat(80_000));
        let too_many = TeamMemoryTooManyEntries {
            error_code: "team_memory_too_many_entries".to_string(),
            max_entries: 2,
            received_entries: 3,
        };
        let mut remote = MockRemote::with_upload_results(vec![
            TeamMemoryUploadResult::success(Some("sha256:first".to_string()), None),
            TeamMemoryUploadResult::too_many_entries(too_many),
        ]);
        let mut state = SyncState::default();

        let result = TeamMemorySyncService::push_entries_with_remote(
            &mut state,
            LocalTeamMemoryRead {
                entries,
                skipped_secrets: Vec::new(),
                skipped_oversized: 0,
            },
            &mut remote,
        );

        assert!(!result.success);
        assert_eq!(result.files_uploaded, 2);
        assert_eq!(result.http_status, Some(413));
        assert_eq!(result.put_batches, Some(2));
        assert_eq!(
            result.server_error_code.as_deref(),
            Some("team_memory_too_many_entries")
        );
        assert_eq!(result.server_max_entries, Some(2));
        assert_eq!(result.server_received_entries, Some(3));
        assert_eq!(state.server_max_entries, Some(2));
        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:first"));
        assert_eq!(state.server_checksums.len(), 2);
        assert!(state.server_checksums.contains_key("a.md"));
        assert!(state.server_checksums.contains_key("m.md"));
        assert!(!state.server_checksums.contains_key("z.md"));
    }

    fn team_memory_data(
        entries: HashMap<String, String>,
        entry_checksums: Option<HashMap<String, String>>,
    ) -> TeamMemoryData {
        TeamMemoryData {
            organization_id: "org".to_string(),
            repo: "owner/repo".to_string(),
            version: 1,
            last_modified: "2026-01-01T00:00:00Z".to_string(),
            checksum: "sha256:remote".to_string(),
            entries,
            entry_checksums,
        }
    }

    #[test]
    fn team_memory_pull_not_modified_updates_etag_without_writing() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        state
            .server_checksums
            .insert("old.md".to_string(), "sha256:old".to_string());

        let result = TeamMemorySyncService::pull_fetched_to_local(
            &mut state,
            root.path(),
            TeamMemoryFetchResult::not_modified(Some("sha256:fresh".to_string())),
        )
        .unwrap();

        assert!(result.success);
        assert!(result.not_modified);
        assert_eq!(result.files_written, 0);
        assert_eq!(result.entry_count, 0);
        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:fresh"));
        assert!(state.server_checksums.contains_key("old.md"));
    }

    #[test]
    fn team_memory_pull_empty_clears_stale_remote_state() {
        let root = tempdir().unwrap();
        let mut state = SyncState::default();
        state.last_known_checksum = Some("sha256:old".to_string());
        state
            .server_checksums
            .insert("old.md".to_string(), "sha256:old".to_string());

        let result = TeamMemorySyncService::pull_fetched_to_local(
            &mut state,
            root.path(),
            TeamMemoryFetchResult::empty(),
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_written, 0);
        assert_eq!(result.entry_count, 0);
        assert!(state.last_known_checksum.is_none());
        assert!(state.server_checksums.is_empty());
    }

    #[test]
    fn team_memory_pull_data_refreshes_hashes_and_writes_valid_changed_files() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("nested")).unwrap();
        fs::write(root.path().join("same.md"), "same").unwrap();
        let mut entries = HashMap::new();
        entries.insert("same.md".to_string(), "same".to_string());
        entries.insert("nested/new.md".to_string(), "new".to_string());
        entries.insert("../escape.md".to_string(), "escape".to_string());
        entries.insert("large.md".to_string(), "x".repeat(MAX_ENTRY_SIZE_BYTES + 1));
        let mut hashes = HashMap::new();
        hashes.insert(
            "same.md".to_string(),
            TeamMemorySyncService::hash_content("same"),
        );
        hashes.insert(
            "nested/new.md".to_string(),
            TeamMemorySyncService::hash_content("new"),
        );
        let mut state = SyncState::default();
        state
            .server_checksums
            .insert("stale.md".to_string(), "sha256:stale".to_string());

        let result = TeamMemorySyncService::pull_fetched_to_local(
            &mut state,
            root.path(),
            TeamMemoryFetchResult::data(team_memory_data(entries, Some(hashes))),
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_written, 1);
        assert_eq!(result.entry_count, 4);
        assert_eq!(
            fs::read_to_string(root.path().join("nested").join("new.md")).unwrap(),
            "new"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("same.md")).unwrap(),
            "same"
        );
        assert!(!root.path().join("large.md").exists());
        assert!(!root.path().join("..").join("escape.md").exists());
        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:remote"));
        assert!(!state.server_checksums.contains_key("stale.md"));
        assert!(state.server_checksums.contains_key("nested/new.md"));
    }

    #[cfg(unix)]
    #[test]
    fn team_memory_pull_data_rejects_symlink_escape_on_unix() {
        use std::os::unix::fs::symlink;

        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        symlink(outside.path(), root.path().join("link")).unwrap();
        let mut entries = HashMap::new();
        entries.insert("link/escape.md".to_string(), "escape".to_string());
        let mut state = SyncState::default();

        let result = TeamMemorySyncService::pull_fetched_to_local(
            &mut state,
            root.path(),
            TeamMemoryFetchResult::data(team_memory_data(entries, Some(HashMap::new()))),
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_written, 0);
        assert!(!outside.path().join("escape.md").exists());
    }

    #[cfg(windows)]
    #[test]
    fn team_memory_pull_data_rejects_symlink_escape_on_windows() {
        use std::os::windows::fs::symlink_dir;

        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        if symlink_dir(outside.path(), root.path().join("link")).is_err() {
            return;
        }
        let mut entries = HashMap::new();
        entries.insert("link/escape.md".to_string(), "escape".to_string());
        let mut state = SyncState::default();

        let result = TeamMemorySyncService::pull_fetched_to_local(
            &mut state,
            root.path(),
            TeamMemoryFetchResult::data(team_memory_data(entries, Some(HashMap::new()))),
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_written, 0);
        assert!(!outside.path().join("escape.md").exists());
    }

    #[test]
    fn team_memory_pull_data_without_entry_checksums_clears_hashes_for_full_next_push() {
        let root = tempdir().unwrap();
        let mut entries = HashMap::new();
        entries.insert("a.md".to_string(), "a".to_string());
        let mut state = SyncState::default();
        state
            .server_checksums
            .insert("stale.md".to_string(), "sha256:stale".to_string());

        let result = TeamMemorySyncService::pull_fetched_to_local(
            &mut state,
            root.path(),
            TeamMemoryFetchResult::data(team_memory_data(entries, None)),
        )
        .unwrap();

        assert!(result.success);
        assert_eq!(result.files_written, 1);
        assert_eq!(result.entry_count, 1);
        assert!(state.server_checksums.is_empty());
        assert_eq!(state.last_known_checksum.as_deref(), Some("sha256:remote"));
    }

    #[test]
    fn team_memory_batch_delta_by_bytes_is_sorted_and_splits() {
        let mut delta = HashMap::new();
        delta.insert("z.md".to_string(), "z".repeat(80_000));
        delta.insert("a.md".to_string(), "a".repeat(80_000));
        delta.insert("m.md".to_string(), "m".repeat(80_000));

        let batches = TeamMemorySyncService::batch_delta_by_bytes(&delta);

        assert_eq!(batches.len(), 2);
        assert!(batches[0].contains_key("a.md"));
        assert!(batches[0].contains_key("m.md"));
        assert!(!batches[0].contains_key("z.md"));
        assert!(batches[1].contains_key("z.md"));
    }

    #[test]
    fn team_memory_batch_delta_keeps_single_large_entry_as_solo_batch() {
        let mut delta = HashMap::new();
        delta.insert("large.md".to_string(), "x".repeat(MAX_PUT_BODY_BYTES + 1));
        delta.insert("small.md".to_string(), "small".to_string());

        let batches = TeamMemorySyncService::batch_delta_by_bytes(&delta);

        assert_eq!(batches.len(), 2);
        assert!(batches[0].contains_key("large.md"));
        assert_eq!(batches[0].len(), 1);
        assert!(batches[1].contains_key("small.md"));
    }

    #[test]
    fn team_memory_add_entry() {
        let mut service = create_service();
        assert!(service.add_entry(
            "key1".to_string(),
            "safe value".to_string(),
            "user1".to_string()
        ));
        assert!(!service.add_entry(
            "key2".to_string(),
            "ghp_123456789012345678901234567890123456".to_string(),
            "user1".to_string()
        ));
    }

    #[test]
    fn team_memory_add_entry_rejects_oversized_content() {
        let mut service = create_service();
        assert!(!service.add_entry(
            "large".to_string(),
            "a".repeat(MAX_ENTRY_SIZE_BYTES + 1),
            "user1".to_string()
        ));
        assert!(service.is_empty());
    }

    #[test]
    fn team_memory_add_entry_allows_generic_secret_words_without_curated_match() {
        let mut service = create_service();
        assert!(service.add_entry(
            "key2".to_string(),
            "Rotate the password placeholder in docs".to_string(),
            "user1".to_string()
        ));
    }

    #[test]
    fn team_memory_permission_check() {
        let config = TeamMemorySyncConfig::default();
        let mut service = TeamMemorySyncService::new(config);
        service.add_member(TeamMember {
            id: "reader".to_string(),
            name: "Reader".to_string(),
            permission: PermissionLevel::Read,
            active: true,
        });
        service.set_current_user("reader");
        assert!(!service.can_write());
        assert!(!service.add_entry("k".to_string(), "v".to_string(), "reader".to_string()));
    }

    #[test]
    fn team_memory_merge_remote() {
        let mut service = create_service();
        service.add_entry("key1".to_string(), "local".to_string(), "user1".to_string());

        let remote = vec![TeamMemoryEntry {
            key: "key1".to_string(),
            value: "remote".to_string(),
            author: "user2".to_string(),
            timestamp: chrono::Utc::now(),
            version: 2,
            tags: Vec::new(),
            shared: true,
        }];
        let result = service.merge_remote(remote);
        assert_eq!(result.updated, 1);
    }

    #[test]
    fn team_memory_merge_remote_skips_secret_and_oversized_entries() {
        let mut service = create_service();
        let remote = vec![
            TeamMemoryEntry {
                key: "secret".to_string(),
                value: "ghp_123456789012345678901234567890123456".to_string(),
                author: "user2".to_string(),
                timestamp: chrono::Utc::now(),
                version: 1,
                tags: Vec::new(),
                shared: true,
            },
            TeamMemoryEntry {
                key: "large".to_string(),
                value: "a".repeat(MAX_ENTRY_SIZE_BYTES + 1),
                author: "user2".to_string(),
                timestamp: chrono::Utc::now(),
                version: 1,
                tags: Vec::new(),
                shared: true,
            },
            TeamMemoryEntry {
                key: "safe".to_string(),
                value: "safe remote memory".to_string(),
                author: "user2".to_string(),
                timestamp: chrono::Utc::now(),
                version: 1,
                tags: Vec::new(),
                shared: true,
            },
        ];

        let result = service.merge_remote(remote);
        assert_eq!(result.added, 1);
        assert_eq!(result.skipped, 2);
        assert_eq!(result.skipped_secrets, 1);
        assert_eq!(result.skipped_oversized, 1);
        assert!(service.get_entry("safe").is_some());
        assert!(service.get_entry("secret").is_none());
        assert!(service.get_entry("large").is_none());
    }

    #[test]
    fn team_memory_filter_by_author() {
        let mut service = create_service();
        service.add_entry("k1".to_string(), "v1".to_string(), "user1".to_string());
        service.add_entry("k2".to_string(), "v2".to_string(), "user2".to_string());
        assert_eq!(service.entries_by_author("user1").len(), 1);
    }
}
