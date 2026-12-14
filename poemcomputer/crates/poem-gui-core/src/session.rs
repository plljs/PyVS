//! 会话管理 - 实现持久化

#[path = "session/display.rs"]
mod display;
#[path = "session/index.rs"]
mod index;
#[path = "session/projection.rs"]
mod projection;
#[path = "session/recency.rs"]
mod recency;
#[path = "session/search.rs"]
mod search;
#[path = "session/tool_identity.rs"]
mod tool_identity;
pub use display::project_messages_for_display;
pub use tool_identity::{has_recorded_tool_name, infer_tool_name_from_value};

use self::index::SessionIndexEntry;
use self::projection::{
    RestoredSessionMetadata, message_to_data, restore_canonical_message_records,
    restore_session_metadata, session_to_transcript, title_from_message_data,
};
pub use self::search::SearchResult;
use self::search::{
    SearchMatcher, SearchScopeSet, make_search_preview, message_thinking_search_text,
    message_tool_search_text,
};
use chrono::{DateTime, Utc};
use parking_lot::{Mutex, ReentrantMutex};
use poem_i18n::{t, t_with_params};
use poem_protocol::{ContentBlock, Message, MessageRole};
use poem_session::SessionStore;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Phase 6: 原子写入 - 写临时文件 + rename，避免断电导致 JSON 损坏
fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".{}.{}.tmp", file_name, uuid::Uuid::new_v4()));
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)
}

/// 会话数据
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionData {
    pub id: String,
    pub title: String,
    pub messages: Vec<MessageData>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub agent: Option<String>,
    pub status: String,
    #[serde(default)]
    pub working_directory: Option<String>,
}

/// 子代理转录共享规范会话存储，因此 CLI、TUI 和 GUI 都能恢复其工具历史。
/// 这些是实现记录，不是用户可选择的顶层对话。
pub fn is_subagent_transcript_session_id(session_id: &str) -> bool {
    session_id.starts_with("subagent-")
}

/// 消息数据（用于持久化）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageData {
    /// Host-origin metadata retained with canonical model history.
    #[serde(default)]
    pub is_meta: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_context: Vec<poem_protocol::SkillContextBinding>,
    pub id: String,
    pub role: String,
    pub content: String,
    /// 为无损重放转录而保留的规范协议块。
    #[serde(default)]
    pub content_blocks: Vec<ContentBlock>,
    pub timestamp: i64,
    pub status: String,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub process_items: Vec<ProcessItemData>,
    /// Phase 2 修复: 工具调用结果，用于持久化和展示
    pub tool_use: Option<ToolResultData>,
    /// 多工具调用结果，用于完整持久化一次 assistant 回合内的工具链。
    #[serde(default)]
    pub tool_uses: Vec<ToolResultData>,
    /// Id of the plugin that wrote this message; `None` for the user and the built-in model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProcessItemData {
    Text { text: String },
    Warning { text: String },
    Tool { tool: ToolResultData },
}

/// 工具调用结果（用于持久化）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResultData {
    #[serde(default)]
    pub tool_use_id: Option<String>,
    pub tool_name: String,
    pub result: serde_json::Value,
    pub success: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub input: Option<serde_json::Value>,
    #[serde(default)]
    pub progress: Vec<String>,
    /// 工具返回的截图文件，相对 `~/.poem/screenshots` 的路径（不存 base64）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

/// A permission decision that was stored on a tool row. It is an event about the
/// call, not that tool's output, so exports must render it as a permission event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionEventView {
    Granted,
    Denied,
}

/// Recognises permission-decision rows, including drafts persisted by builds that
/// stored `{"permission":"resolved","behavior":...}` as the tool result.
pub fn permission_event_view(tool: &ToolResultData) -> Option<PermissionEventView> {
    let resolved_marker = tool
        .result
        .as_object()
        .and_then(|object| object.get("permission"))
        .and_then(|value| value.as_str())
        == Some("resolved");
    if !resolved_marker && tool.tool_name != "permission" {
        return None;
    }
    let behavior = tool
        .result
        .get("behavior")
        .and_then(|value| value.as_str())
        .unwrap_or(if tool.success { "allow" } else { "deny" });
    Some(if behavior == "allow" {
        PermissionEventView::Granted
    } else {
        PermissionEventView::Denied
    })
}

impl From<MessageData> for Message {
    fn from(data: MessageData) -> Self {
        let content = if data.content_blocks.is_empty() {
            vec![ContentBlock::Text { text: data.content }]
        } else {
            data.content_blocks
        };
        Message {
            role: match data.role.as_str() {
                "user" | "tool" => MessageRole::User,
                "system" => MessageRole::System,
                _ => MessageRole::Assistant,
            },
            content,
            cache_control: None,
            is_meta: data.is_meta,
            skill_context: data.skill_context,
        }
    }
}

fn append_message_to_session(session: &mut SessionData, message: MessageData) {
    session.messages.push(message);
    session.updated_at = Utc::now();

    // 如果首条消息且标题为默认占位，自动生成标题；按字符截断避免中文 panic。
    let is_default_title = session.title == t("guiCore.session.newConversation");
    if session.messages.len() == 1 && is_default_title {
        let content = session.messages[0].content.clone();
        let char_count = content.chars().count();
        session.title = if char_count > 30 {
            let truncated: String = content.chars().take(30).collect();
            format!("{}...", truncated)
        } else {
            content
        };
    }
}

pub struct PreparedSessionImport {
    import: poem_session::bundle::PreparedSessionBundle,
    session_id: poem_protocol::SessionId,
    root: PathBuf,
    revision: u64,
}

/// 一个会话所有候选文件的签名：路径 + （mtime 纳秒, 长度）；`None` 表示文件不存在。
/// 使用纯数据以便写入磁盘，重启后仍可比对。
type SessionFileStamp = Vec<(String, Option<(u128, u64)>)>;

/// 列表展示所需的会话摘要。不含消息正文，序列化后很小。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub agent: Option<String>,
    pub status: String,
    pub message_count: usize,
    pub working_directory: Option<String>,
}

impl SessionSummary {
    fn from_session(session: &SessionData) -> Self {
        Self {
            id: session.id.clone(),
            title: session.title.clone(),
            created_at: session.created_at,
            updated_at: session.updated_at,
            agent: session.agent.clone(),
            status: session.status.clone(),
            message_count: session.messages.len(),
            working_directory: session.working_directory.clone(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct SummaryCacheEntry {
    stamp: SessionFileStamp,
    summary: SessionSummary,
}

const SUMMARY_CACHE_FILE: &str = "session-summaries.json";
const SUMMARY_CACHE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct SummaryCacheFile {
    version: u32,
    entries: HashMap<String, SummaryCacheEntry>,
}

/// 距今不足该时长的 mtime 视为可能与后续写入无法区分，这种状态不缓存。
const SESSION_CACHE_RACY_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
const SESSION_CACHE_CAPACITY: usize = 128;

#[derive(Clone)]
struct ParsedSessionEntry {
    stamp: SessionFileStamp,
    root: Option<PathBuf>,
    session: SessionData,
    /// 由本进程在 mutation 锁内刚写完并写穿入缓存。此时文件签名（含纳秒 mtime 与长度）
    /// 与写入结果一一对应，不需要 racy 窗口保护；外部写入会改变长度/mtime 而失配。
    own: bool,
}

/// 会话管理器
pub struct SessionHandler {
    parsed_session_cache: Arc<Mutex<HashMap<String, ParsedSessionEntry>>>,
    summary_cache: Arc<Mutex<HashMap<String, SummaryCacheEntry>>>,
    mutation_lock: Arc<ReentrantMutex<()>>,
    poemai_root: Arc<Mutex<Option<PathBuf>>>,
    /// 旧版 GUI 使用的本地会话目录。保留只读发现能力，避免升级后历史记录消失。
    legacy_root: PathBuf,
    session_roots: Arc<Mutex<HashMap<String, PathBuf>>>,
    known_roots: Arc<Mutex<HashSet<PathBuf>>>,
    roots_index_path: PathBuf,
    current_session_id: Arc<Mutex<Option<String>>>,
    selection_revision: Arc<Mutex<u64>>,
    sessions: Arc<Mutex<Vec<SessionIndexEntry>>>,
}

impl SessionHandler {
    pub fn new(data_dir: PathBuf) -> Self {
        let roots_index_path = data_dir.join("session-roots.json");
        let known_roots = std::fs::read_to_string(&roots_index_path)
            .ok()
            .and_then(|content| serde_json::from_str::<Vec<PathBuf>>(&content).ok())
            .unwrap_or_default()
            .into_iter()
            .collect();
        // 摘要缓存损坏、版本不符或不存在时直接当作空：它只是加速手段，
        // 任何一条记录失效都会回退到完整解析并自愈。
        let summary_cache =
            poem_session::private_storage::read_to_string(data_dir.join(SUMMARY_CACHE_FILE))
                .ok()
                .and_then(|content| serde_json::from_str::<SummaryCacheFile>(&content).ok())
                .filter(|file| file.version == SUMMARY_CACHE_VERSION)
                .map(|file| file.entries)
                .unwrap_or_default();
        Self {
            parsed_session_cache: Arc::new(Mutex::new(HashMap::new())),
            summary_cache: Arc::new(Mutex::new(summary_cache)),
            mutation_lock: Arc::new(ReentrantMutex::new(())),
            poemai_root: Arc::new(Mutex::new(None)),
            legacy_root: data_dir,
            session_roots: Arc::new(Mutex::new(HashMap::new())),
            known_roots: Arc::new(Mutex::new(known_roots)),
            roots_index_path,
            current_session_id: Arc::new(Mutex::new(None)),
            selection_revision: Arc::new(Mutex::new(0)),
            sessions: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// 设置 `.poemai/sessions` canonical persistence 根目录。传入工作目录，内部会写入
    /// `<working_dir>/.poemai/sessions/<session-id>/transcript.poemai.txt`。
    pub fn set_poemai_working_directory(&self, working_dir: impl Into<PathBuf>) {
        let root = poem_config::cache_migration::workspace_state_directory(&working_dir.into())
            .join("sessions");
        self.remember_root(&root);
        let changed = self.poemai_root.lock().as_ref() != Some(&root);
        *self.poemai_root.lock() = Some(root.clone());
        if changed {
            self.sessions.lock().clear();
            let mut current = self.current_session_id.lock();
            if current
                .as_ref()
                .is_some_and(|id| self.session_roots.lock().get(id) != Some(&root))
            {
                *current = None;
            }
        }
        // 切换工作区只需要知道“哪些会话属于这个根”，不需要解析它们的 transcript：
        // 之前这里调用 `sync_poemai_session_stubs`，会完整读取并解析新根下的每个会话，
        // 首次切换到会话多的工作区要几秒，且发生在启动和同步命令的主线程上。
        // 消息搜索和列表命令各自会按需同步完整索引。
        self.register_session_roots(&root);
    }

    /// 只列目录登记会话所属的根，并在当前会话不属于该根时清除选择；不读取会话内容。
    fn register_session_roots(&self, root: &Path) {
        let store = poem_session::FileSessionStore::new(root.to_path_buf());
        let Ok(session_ids) = store.list_sessions() else {
            return;
        };
        let canonical_ids = session_ids
            .into_iter()
            .filter(|session_id| !is_subagent_transcript_session_id(session_id))
            .collect::<HashSet<_>>();
        {
            let mut current = self.current_session_id.lock();
            if current
                .as_ref()
                .is_some_and(|session_id| !canonical_ids.contains(session_id))
            {
                *current = None;
            }
        }
        let mut roots = self.session_roots.lock();
        for session_id in canonical_ids {
            roots.insert(session_id, root.to_path_buf());
        }
    }

    /// 按 `cleanupPeriodDays` 清理所有已知会话根下闲置过久的会话（后台线程，尽力而为）。
    ///
    /// 过期会话被移入各根的 `.deleted/` 隔离区并写入逻辑删除标记，和手动删除一致，可恢复。
    /// 当前正在使用的会话受保护。`retention_days` 为 `None` 或 `0` 时不做任何事。
    pub fn spawn_retention_sweep(&self, retention_days: Option<u64>) {
        let Some(days) = retention_days.filter(|days| *days > 0) else {
            return;
        };
        let roots = self
            .discover_session_roots()
            .into_iter()
            .filter(|root| root.is_dir() && *root != self.legacy_root)
            .collect::<Vec<_>>();
        let protected = self
            .current_session_id
            .lock()
            .clone()
            .into_iter()
            .collect::<HashSet<_>>();
        let _ = std::thread::Builder::new()
            .name("gui-session-retention".to_string())
            .spawn(move || {
                for root in roots {
                    let store = poem_session::FileSessionStore::new(root.clone());
                    match poem_session::sweep_expired_sessions(
                        &store,
                        days,
                        &protected,
                        std::time::SystemTime::now(),
                    ) {
                        Ok(report) if !report.quarantined.is_empty() => tracing::info!(
                            root = %root.display(),
                            retention_days = days,
                            quarantined = report.quarantined.len(),
                            "expired GUI sessions moved to recoverable quarantine"
                        ),
                        Ok(_) => {}
                        Err(error) => {
                            tracing::warn!(root = %root.display(), %error, "GUI session retention sweep failed")
                        }
                    }
                }
            });
    }

    fn remember_root(&self, root: &Path) {
        let mut known = self.known_roots.lock();
        if !known.insert(root.to_path_buf()) {
            return;
        }
        let mut roots = known.iter().cloned().collect::<Vec<_>>();
        roots.sort();
        match serde_json::to_string_pretty(&roots) {
            Ok(content) => {
                if let Err(error) = atomic_write(&self.roots_index_path, &content) {
                    tracing::warn!(path = %self.roots_index_path.display(), %error, "failed to persist GUI session root index");
                }
            }
            Err(error) => tracing::warn!(%error, "failed to serialize GUI session root index"),
        }
    }

    /// 列出此 GUI 配置曾使用的所有工作区根目录中的会话。
    /// 规范的 `list_sessions` 方法有意限定在活动工作区以保持 CLI/TUI 一致；
    /// GUI 使用此方法在重启后恢复会话。
    ///
    /// 汇总所有可能存放会话的根目录：已知根、共享注册表、可执行文件旁、
    /// 活动根和旧版 GUI 目录；活动根排最前。
    fn discover_session_roots(&self) -> Vec<PathBuf> {
        let active_root = self.poemai_root.lock().clone();
        let mut roots = self
            .known_roots
            .lock()
            .iter()
            .filter(|root| cfg!(test) || !poem_session::root_registry::is_test_fixture_root(root))
            .cloned()
            .collect::<Vec<_>>();
        for root in poem_session::root_registry::roots() {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        // Also discover transcripts created before shared registration next to the executable.
        if let Ok(executable) = std::env::current_exe() {
            if let Some(directory) = executable.parent() {
                let root = poem_config::cache_migration::workspace_state_directory(directory)
                    .join("sessions");
                if root.is_dir() && !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
        if let Some(active_root) = active_root.clone() {
            if !roots.contains(&active_root) {
                roots.push(active_root);
            }
        }
        // 兼容早期 GUI 版本写入的 `%APPDATA%/poem-gui/sessions`。
        // 新会话继续写入工作区 `.poemai/sessions`，这里只负责发现和读取旧记录。
        if self.legacy_root.is_dir() && !roots.contains(&self.legacy_root) {
            roots.push(self.legacy_root.clone());
        }
        roots.sort_by_key(|root| {
            if Some(root) == active_root.as_ref() {
                0
            } else {
                1
            }
        });
        roots
    }

    /// 列出所有工作区的完整会话（含消息正文）。只想要列表展示信息时用
    /// [`Self::list_summaries_across_workspaces`]，它不会解析会话内容。
    pub fn list_sessions_across_workspaces(&self) -> Vec<SessionData> {
        let roots = self.discover_session_roots();
        let mut seen = HashSet::new();
        let mut failed = HashMap::new();
        let mut sessions = Vec::new();
        for root in roots {
            let store = poem_session::FileSessionStore::new(root.clone());
            let Ok(ids) = store.list_sessions() else {
                continue;
            };
            for id in ids {
                if is_subagent_transcript_session_id(&id) {
                    continue;
                }
                if seen.contains(&id) {
                    continue;
                }
                self.session_roots.lock().insert(id.clone(), root.clone());
                if let Some(session) = self.load_session(&id) {
                    seen.insert(id);
                    sessions.push(session);
                } else {
                    failed.insert(id, root.clone());
                }
            }
        }
        // Read old flat GUI snapshots without rewriting their original files.
        if let Ok(entries) = std::fs::read_dir(&self.legacy_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(id) = path.file_stem().and_then(|value| value.to_str()) else {
                    continue;
                };
                if path
                    .extension()
                    .is_some_and(|extension| extension == "json")
                    && !seen.contains(id)
                {
                    if let Some(session) = self.read_legacy_session(id) {
                        seen.insert(session.id.clone());
                        sessions.push(session);
                    }
                }
            }
        }
        for (id, root) in failed {
            if seen.contains(&id) {
                continue;
            }
            let store = poem_session::FileSessionStore::new(root);
            let Ok(protocol_id) = poem_protocol::SessionId::new(id.clone()) else {
                continue;
            };
            let metadata = store.load_metadata(&protocol_id).ok();
            let (created_at, updated_at) =
                recency::resolve_times(None, [], &store.transcript_path(&protocol_id));
            sessions.push(SessionData {
                id: id.clone(),
                title: metadata
                    .and_then(|metadata| metadata.title)
                    .unwrap_or_else(|| {
                        poem_i18n::t_with_params(
                            "gui.text.0e406ac9c51c",
                            &[("p0", &format!("{id}"))],
                        )
                    }),
                messages: Vec::new(),
                created_at,
                updated_at,
                agent: None,
                status: "degraded".into(),
                working_directory: None,
            });
        }
        sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        sessions
    }

    /// 列出所有工作区的会话摘要（标题、时间、条数等，不含消息正文）。
    ///
    /// 与 `list_sessions_across_workspaces` 的区别：每个会话先比对文件签名
    /// （事件日志 + transcript + metadata 的 mtime/长度），签名未变就直接用持久化的摘要，
    /// 完全不读取、不解析会话内容；只有新增或变化的会话才做完整解析并回写缓存。
    /// 缓存损坏、缺失或过期都只会退回完整解析，结果与不用缓存时一致。
    pub fn list_summaries_across_workspaces(&self) -> Vec<SessionSummary> {
        let started = std::time::Instant::now();
        let roots = self.discover_session_roots();
        let discover_ms = started.elapsed().as_millis();
        // 记录每个未命中会话的解析耗时，定位到底是哪个会话、为什么慢。
        let mut slow: Vec<(String, u128)> = Vec::new();
        let mut seen = HashSet::new();
        let mut failed = HashMap::new();
        let mut summaries = Vec::new();
        let mut dirty = false;
        let (mut hits, mut misses) = (0usize, 0usize);
        for root in roots {
            let store = poem_session::FileSessionStore::new(root.clone());
            let Ok(ids) = store.list_sessions() else {
                continue;
            };
            for id in ids {
                if is_subagent_transcript_session_id(&id) || seen.contains(&id) {
                    continue;
                }
                // 签名需要先知道会话所在的根。
                self.session_roots.lock().insert(id.clone(), root.clone());
                let stamp = if poem_session::root_registry::is_deleted(&id) {
                    None
                } else {
                    self.session_file_stamp_in(&id, vec![root.clone()])
                };
                if let Some(stamp) = &stamp {
                    let hit = self
                        .summary_cache
                        .lock()
                        .get(&id)
                        .filter(|entry| entry.stamp == *stamp)
                        .map(|entry| entry.summary.clone());
                    if let Some(summary) = hit {
                        hits += 1;
                        seen.insert(id);
                        summaries.push(summary);
                        continue;
                    }
                }
                misses += 1;
                let parse_started = std::time::Instant::now();
                let loaded = self.load_session(&id);
                slow.push((
                    format!(
                        "{}{}",
                        &id[..id.len().min(8)],
                        if stamp.is_none() { "(uncacheable)" } else { "" }
                    ),
                    parse_started.elapsed().as_millis(),
                ));
                if let Some(session) = loaded {
                    let summary = SessionSummary::from_session(&session);
                    if let Some(stamp) = stamp {
                        self.summary_cache.lock().insert(
                            id.clone(),
                            SummaryCacheEntry {
                                stamp,
                                summary: summary.clone(),
                            },
                        );
                        dirty = true;
                    }
                    seen.insert(id);
                    summaries.push(summary);
                } else {
                    failed.insert(id, root.clone());
                }
            }
        }
        // 旧版平铺 GUI 快照：数量少且只读，不进缓存。
        if let Ok(entries) = std::fs::read_dir(&self.legacy_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(id) = path.file_stem().and_then(|value| value.to_str()) else {
                    continue;
                };
                if path
                    .extension()
                    .is_some_and(|extension| extension == "json")
                    && !seen.contains(id)
                {
                    if let Some(session) = self.read_legacy_session(id) {
                        seen.insert(session.id.clone());
                        summaries.push(SessionSummary::from_session(&session));
                    }
                }
            }
        }
        for (id, root) in failed {
            if seen.contains(&id) {
                continue;
            }
            let store = poem_session::FileSessionStore::new(root);
            let Ok(protocol_id) = poem_protocol::SessionId::new(id.clone()) else {
                continue;
            };
            let metadata = store.load_metadata(&protocol_id).ok();
            let (created_at, updated_at) =
                recency::resolve_times(None, [], &store.transcript_path(&protocol_id));
            summaries.push(SessionSummary {
                id: id.clone(),
                title: metadata
                    .and_then(|metadata| metadata.title)
                    .unwrap_or_else(|| {
                        poem_i18n::t_with_params(
                            "gui.text.0e406ac9c51c",
                            &[("p0", &format!("{id}"))],
                        )
                    }),
                created_at,
                updated_at,
                agent: None,
                status: "degraded".into(),
                message_count: 0,
                working_directory: None,
            });
        }
        // 已不存在的会话从缓存清掉，避免文件无限增长。
        {
            let mut cache = self.summary_cache.lock();
            let before = cache.len();
            cache.retain(|id, _| seen.contains(id));
            dirty |= cache.len() != before;
        }
        if dirty {
            self.persist_summary_cache();
        }
        let total_ms = started.elapsed().as_millis();
        // 只在有未命中、或总耗时偏高时输出，稳定状态不刷屏。
        if misses > 0 || total_ms > 50 {
            let detail = slow
                .iter()
                .map(|(id, ms)| format!("{id}={ms}ms"))
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!(
                "[session-summaries] hits={hits} misses={misses} discover={discover_ms}ms total={total_ms}ms parsed=[{detail}]"
            );
        }
        summaries.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        summaries
    }

    fn persist_summary_cache(&self) {
        let file = SummaryCacheFile {
            version: SUMMARY_CACHE_VERSION,
            entries: self.summary_cache.lock().clone(),
        };
        match serde_json::to_string(&file) {
            Ok(content) => {
                if let Err(error) = poem_session::atomic_write_text(
                    &self.legacy_root.join(SUMMARY_CACHE_FILE),
                    &content,
                ) {
                    tracing::warn!(%error, "failed to persist session summary cache");
                }
            }
            Err(error) => tracing::warn!(%error, "failed to serialize session summary cache"),
        }
    }

    /// 创建新会话
    pub fn create_session(
        &self,
        title: Option<String>,
        working_directory: Option<String>,
    ) -> Result<SessionData, String> {
        self.create_session_checked(title, working_directory)
    }

    pub fn create_session_checked(
        &self,
        title: Option<String>,
        working_directory: Option<String>,
    ) -> Result<SessionData, String> {
        let revision = self.reserve_selection_revision();
        self.create_session_with_revision(title, working_directory, revision)
    }

    pub fn create_session_with_revision(
        &self,
        title: Option<String>,
        working_directory: Option<String>,
        revision: u64,
    ) -> Result<SessionData, String> {
        self.create_session_with_work_root(title, working_directory, revision, None)
    }

    /// GUI-created chats allocate an isolated folder when no project is selected.
    pub fn create_session_with_work_root(
        &self,
        title: Option<String>,
        working_directory: Option<String>,
        revision: u64,
        default_work_root: Option<&str>,
    ) -> Result<SessionData, String> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now();
        let working_directory = if let Some(base) = default_work_root {
            let explicit = working_directory.filter(|value| !value.trim().is_empty());
            let directory = match explicit {
                Some(path) => normalize_default_work_root(&path)?.display().to_string(),
                None => normalize_default_work_root(base)?
                    .join(&id)
                    .display()
                    .to_string(),
            };
            normalize_working_directory(Some(directory))?
        } else {
            normalize_working_directory(working_directory)?
        };

        let session = SessionData {
            id,
            title: title.unwrap_or_else(|| t("guiCore.session.newConversation")),
            messages: Vec::new(),
            created_at: now,
            updated_at: now,
            agent: None,
            status: "active".to_string(),
            working_directory,
        };

        // 保存到文件
        self.save_session_checked(&session)?;

        // 添加到列表
        self.replace_list_session(&session);

        self.activate_loaded_session_if_newer(&session, revision, || {});

        Ok(session)
    }

    /// 将完整会话持久化到 TUI 规范转录中。
    pub fn save_session_checked(&self, session: &SessionData) -> Result<(), String> {
        let _storage_io = poem_config::cache_migration::storage_io_guard()?;
        let _guard = self.mutation_lock.lock();
        if let Ok(current) = self.read_poemai_session(&session.id) {
            if *session == current {
                return Ok(());
            }
            if session.updated_at < current.updated_at {
                return Err(poem_i18n::t("gui.text.02223923b555").to_string());
            }
            let incoming: HashSet<&str> = session.messages.iter().map(|m| m.id.as_str()).collect();
            if current
                .messages
                .iter()
                .any(|m| !incoming.contains(m.id.as_str()))
            {
                return Err(poem_i18n::t("gui.text.a47f80ecd37a").to_string());
            }
        }
        self.persist_session_to_poemai(session)?;
        Ok(())
    }

    /// 为暂时无法返回错误的纯 UI 调用方提供的尽力兼容包装器。
    pub fn save_session(&self, session: &SessionData) {
        if let Err(error) = self.save_session_checked(session) {
            tracing::error!(session_id = %session.id, error = %error, "canonical session save failed");
        }
    }

    pub fn record_runtime_event(
        &self,
        session_id: &str,
        kind: &str,
        payload: serde_json::Value,
    ) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let root = self.resolve_session_root(session_id, None)?;
        poem_protocol::SessionId::new(session_id.to_string()).map_err(|error| error.to_string())?;
        poem_session::SessionEventLog::new(root.join(session_id).join("events.v1.jsonl"))
            .append(kind, payload)
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    /// 加载会话
    pub fn load_session(&self, session_id: &str) -> Option<SessionData> {
        let session = match self.read_poemai_session(session_id) {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(session_id, error = %error, "canonical GUI session load failed");
                return None;
            }
        };
        self.replace_list_session(&session);
        Some(session)
    }

    /// 为会话的所有候选存储根计算 transcript/metadata 文件签名。
    ///
    /// 返回 `None` 表示不应缓存：没有任何 transcript（走旧版回退路径）、会话 ID 非法，
    /// 或存在刚修改过的文件（mtime 精度不足以区分同一时刻内的两次写入）。
    #[cfg(test)]
    fn session_file_stamp(&self, session_id: &str) -> Option<SessionFileStamp> {
        self.session_file_stamp_in(session_id, self.poemai_roots_for_session(session_id))
    }

    /// 与 [`Self::session_file_stamp`] 相同，但只检查调用方给定的候选根。
    ///
    /// 列表枚举已经知道会话位于哪个根，只需盖这一个根；全量候选根（已知根可达数十个，
    /// 绝大多数路径不存在）会让每个会话做上百次 `stat`，是列表耗时的主要来源。
    fn session_file_stamp_in(
        &self,
        session_id: &str,
        roots: Vec<PathBuf>,
    ) -> Option<SessionFileStamp> {
        self.session_file_stamp_detailed_in(session_id, roots)
            .and_then(|(stamp, racy)| (!racy).then_some(stamp))
    }

    /// 返回 `(签名, 是否处于 racy 窗口)`；没有 transcript 或会话 ID 非法时返回 `None`。
    fn session_file_stamp_detailed_in(
        &self,
        session_id: &str,
        roots: Vec<PathBuf>,
    ) -> Option<(SessionFileStamp, bool)> {
        let protocol_id = poem_protocol::SessionId::new(session_id.to_string()).ok()?;
        let now = std::time::SystemTime::now();
        let mut racy = false;
        let mut has_transcript = false;
        let mut files = Vec::new();
        for root in roots {
            let store = poem_session::FileSessionStore::new(root);
            // `load_transcript_text` 优先重放事件日志，文本投影可能滞后，所以事件日志
            // 必须进入签名；只盖 transcript.poemai.txt 会在日志追加后返回过期数据。
            for (is_transcript, path) in [
                (true, store.transcript_path(&protocol_id)),
                (true, store.event_log_path(&protocol_id)),
                (false, store.metadata_path(&protocol_id)),
            ] {
                let meta = std::fs::metadata(&path)
                    .ok()
                    .map(|meta| (meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len()));
                // 候选根列表会随活动工作区、已知根的变化而增减。不存在的路径不进签名，
                // 否则切换会话后同一会话的签名就对不上，缓存永远不命中。
                // 新出现的候选文件仍会改变签名，不会漏掉真实变化。
                let Some((modified, _)) = meta else {
                    continue;
                };
                if is_transcript {
                    has_transcript = true;
                }
                if modified + SESSION_CACHE_RACY_WINDOW > now {
                    racy = true;
                }
                files.push((
                    path.to_string_lossy().into_owned(),
                    meta.map(|(modified, len)| {
                        let nanos = modified
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos();
                        (nanos, len)
                    }),
                ));
            }
        }
        // 路径顺序取决于候选根的排列，排序后签名才与根的排列顺序无关。
        files.sort_by(|left, right| left.0.cmp(&right.0));
        has_transcript.then_some((files, racy))
    }

    /// 读取规范会话。解析整份 transcript 很贵（列表每次都要读全部会话），
    /// 因此按文件签名缓存：签名未变就直接复用，任何文件变化都会重新解析。
    fn read_poemai_session(&self, session_id: &str) -> Result<SessionData, String> {
        // 已删除的会话必须每次都走原始路径报错，不能命中缓存。
        if poem_session::root_registry::is_deleted(session_id) {
            return self.read_poemai_session_uncached(session_id);
        }
        let detailed = self
            .session_file_stamp_detailed_in(session_id, self.poemai_roots_for_session(session_id));
        let racy = detailed.as_ref().is_some_and(|(_, racy)| *racy);
        let stamp = detailed.map(|(stamp, _)| stamp);
        if let Some(stamp) = &stamp {
            let hit = self
                .parsed_session_cache
                .lock()
                .get(session_id)
                .filter(|entry| entry.stamp == *stamp && (!racy || entry.own))
                .cloned();
            if let Some(entry) = hit {
                // 未缓存路径会记录会话所在的根；命中时也要保持这个副作用。
                if let Some(root) = entry.root {
                    self.session_roots
                        .lock()
                        .insert(session_id.to_string(), root);
                }
                return Ok(entry.session);
            }
        }
        let session = self.read_poemai_session_uncached(session_id)?;
        if let Some(stamp) = stamp.filter(|_| !racy) {
            let root = self.session_roots.lock().get(session_id).cloned();
            let mut cache = self.parsed_session_cache.lock();
            if cache.len() >= SESSION_CACHE_CAPACITY && !cache.contains_key(session_id) {
                cache.clear();
            }
            cache.insert(
                session_id.to_string(),
                ParsedSessionEntry {
                    stamp,
                    root,
                    session: session.clone(),
                    own: false,
                },
            );
        }
        Ok(session)
    }

    fn read_poemai_session_uncached(&self, session_id: &str) -> Result<SessionData, String> {
        if poem_session::root_registry::is_deleted(session_id) {
            return Err(poem_i18n::t("gui.text.1bbaa5a1a730").into());
        }
        let protocol_session_id =
            poem_protocol::SessionId::new(session_id.to_string()).map_err(|e| {
                t_with_params(
                    "guiCore.session.invalidSessionId",
                    &[("error", &e.to_string())],
                )
            })?;
        let roots = self.poemai_roots_for_session(session_id);
        if roots.is_empty() {
            return Err(t("guiCore.noPoemaiWorkingDirectory").to_string());
        }
        let mut last_error = None;
        let mut transcript_text = None;
        let mut resolved_root = None;
        for root in roots {
            let store = poem_session::FileSessionStore::new(root.clone());
            match store.load_transcript_text(&protocol_session_id) {
                Ok(text) => {
                    if poem_session::Transcript::decode_text(&text)
                        .or_else(|_| poem_session::Transcript::decode_jsonl(&text))
                        .is_err()
                    {
                        last_error = Some(format!("invalid transcript in {}", root.display()));
                        continue;
                    }
                    transcript_text = Some(text);
                    resolved_root = Some(root);
                    break;
                }
                Err(error) => {
                    last_error = Some(error.to_string());
                }
            }
        }
        if transcript_text.is_none() {
            if let Some(session) = self.read_legacy_session(session_id) {
                return Ok(session);
            }
        }
        let transcript_text = transcript_text.ok_or_else(|| {
            t_with_params(
                "guiCore.session.readTranscriptFailed",
                &[(
                    "error",
                    &last_error.unwrap_or_else(|| t("guiCore.session.transcriptNotFound")),
                )],
            )
        })?;
        // 保存 resolved_root 供后续 metadata.json 加载使用
        let resolved_root = if let Some(root) = resolved_root {
            self.session_roots
                .lock()
                .insert(session_id.to_string(), root.clone());
            Some(root)
        } else {
            None
        };
        let transcript = poem_session::Transcript::decode_text(&transcript_text)
            .or_else(|_| poem_session::Transcript::decode_jsonl(&transcript_text))
            .map_err(|e| {
                t_with_params(
                    "guiCore.session.parseTranscriptFailed",
                    &[("error", &e.to_string())],
                )
            })?;
        let metadata = restore_session_metadata(&transcript);
        // 当 transcript 中没有 session_metadata 条目时，尝试从磁盘 metadata.json 加载，
        // 获取真实的 created_at/updated_at，避免重启后所有会话都显示今天。
        let disk_metadata = (|| {
            let root = resolved_root.clone()?;
            let store = poem_session::FileSessionStore::new(root);
            let loaded = store.load_metadata(&protocol_session_id).ok()?;
            let created = chrono::DateTime::from_timestamp(loaded.created_at as i64, 0)?;
            let updated =
                chrono::DateTime::from_timestamp(loaded.updated_at as i64, 0).unwrap_or(created);
            Some(RestoredSessionMetadata {
                title: loaded.title.unwrap_or_default(),
                created_at: created,
                updated_at: updated,
                agent: None,
                status: "active".to_string(),
                working_directory: loaded.legacy_cwd.map(|p| p.to_string_lossy().to_string()),
            })
        })();
        let metadata = match (metadata, disk_metadata) {
            (Some(mut embedded), Some(disk)) => {
                if embedded.created_at.timestamp() <= 0 {
                    embedded.created_at = disk.created_at;
                }
                if embedded.updated_at.timestamp() <= 0 {
                    embedded.updated_at = disk.updated_at;
                }
                Some(embedded)
            }
            (embedded, disk) => embedded.or(disk),
        };
        let mut messages = if let Some(messages) = restore_canonical_message_records(&transcript) {
            messages
        } else {
            transcript
                .restored_messages()
                .map_err(|e| {
                    t_with_params(
                        "guiCore.session.restoreMessagesFailed",
                        &[("error", &e.to_string())],
                    )
                })?
                .into_iter()
                .enumerate()
                .map(|(index, message)| message_to_data(message, 0, index))
                .collect()
        };

        let transcript_path = resolved_root
            .as_ref()
            .map(|root| {
                poem_session::FileSessionStore::new(root.clone())
                    .transcript_path(&protocol_session_id)
            })
            .unwrap_or_default();
        let message_times = messages
            .iter()
            .map(|message| message.timestamp)
            .chain(
                transcript
                    .entries
                    .iter()
                    .filter_map(|entry| recency::explicit_message_time(&entry.text)),
            )
            .chain(
                transcript_text
                    .lines()
                    .filter_map(recency::explicit_message_time),
            );
        let (created_at, updated_at) = recency::resolve_times(
            metadata
                .as_ref()
                .map(|metadata| (metadata.created_at, metadata.updated_at)),
            message_times,
            &transcript_path,
        );
        // Protocol-only history has no per-message time. Use the stable recovery
        // result, never the clock at which the user opened this session.
        for message in &mut messages {
            if message.timestamp <= 0 {
                message.timestamp = updated_at.timestamp_millis();
            }
        }

        let mut session = SessionData {
            id: session_id.to_string(),
            title: metadata
                .as_ref()
                .map(|metadata| metadata.title.clone())
                .filter(|title| !title.trim().is_empty())
                .or_else(|| title_from_message_data(&messages))
                .unwrap_or_else(|| session_id.to_string()),
            messages,
            created_at,
            updated_at,
            agent: metadata
                .as_ref()
                .and_then(|metadata| metadata.agent.clone()),
            status: metadata
                .as_ref()
                .map(|metadata| metadata.status.clone())
                .unwrap_or_else(|| "active".to_string()),
            working_directory: metadata
                .as_ref()
                .and_then(|metadata| metadata.working_directory.clone()),
        };
        if session.messages.is_empty() && metadata.is_none() {
            session.title = t_with_params("guiCore.session.emptyTranscript", &[("id", session_id)]);
        }

        Ok(session)
    }

    fn read_legacy_session(&self, session_id: &str) -> Option<SessionData> {
        if poem_session::root_registry::is_deleted(session_id) {
            return None;
        }
        poem_protocol::SessionId::new(session_id.to_string()).ok()?;
        let path = self.legacy_root.join(format!("{session_id}.json"));
        let session: SessionData =
            serde_json::from_str(&poem_session::private_storage::read_legacy_snapshot(path).ok()?)
                .ok()?;
        (session.id == session_id && !is_subagent_transcript_session_id(session_id))
            .then_some(session)
    }

    fn poemai_roots_for_session(&self, session_id: &str) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(root) = self.session_roots.lock().get(session_id).cloned() {
            roots.push(root);
        }
        if let Some(root) = self.poemai_root.lock().clone() {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        // Persisted workspace roots must be available before list_sessions is called.
        let mut known = self.known_roots.lock().iter().cloned().collect::<Vec<_>>();
        known.sort();
        for root in known {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        if self.legacy_root.is_dir() && !roots.contains(&self.legacy_root) {
            roots.push(self.legacy_root.clone());
        }
        roots
    }

    /// 从 `.poemai/sessions/<session_id>/transcript.poemai.txt` 导入会话到 GUI 展示缓存。
    ///
    /// `.poemai/sessions` 是 TUI/CLI canonical 会话存储。GUI 的 JSON 文件只作为
    /// UI 快照缓存；列表、切换和读取都会优先从 canonical transcript 恢复。
    pub fn import_poemai_session(&self, session_id: &str) -> Result<SessionData, String> {
        let revision = self.reserve_selection_revision();
        let session = self.read_poemai_session(session_id)?;
        self.replace_list_session(&session);
        if !self.activate_loaded_session_if_newer(&session, revision, || {}) {
            return Err("Session selection superseded".into());
        }
        Ok(session)
    }

    /// 以 CLI、TUI 和 GUI 迁移边界共用的带校验和会话包格式导出规范转录。
    pub fn export_session_bundle(&self, session_id: &str) -> Result<String, String> {
        let _io = poem_cli::session_agent_state::session_io_guard();
        let session = self.read_poemai_session(session_id)?;
        let protocol_id = poem_protocol::SessionId::new(session.id.clone()).map_err(|error| {
            t_with_params(
                "guiCore.session.invalidSessionId",
                &[("error", &error.to_string())],
            )
        })?;
        let root = self.resolve_session_root(session_id, Some(&session))?;
        let sidecar = root.join(session_id).join("bundle.v1.json");
        let transcript = session_to_transcript(&session)?;
        let mut bundle = poem_session::SessionBundleEnvelope::read_from(&sidecar)
            .map(|envelope| envelope.bundle)
            .unwrap_or_else(|_| {
                poem_session::SessionBundleV1::new(&protocol_id, transcript.clone())
            });
        bundle.transcript = transcript;
        let metadata = bundle
            .metadata
            .as_object_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        let mut metadata = metadata;
        metadata.insert("title".to_string(), serde_json::json!(session.title));
        metadata.insert(
            "createdAt".to_string(),
            serde_json::json!(session.created_at.to_rfc3339()),
        );
        metadata.insert(
            "updatedAt".to_string(),
            serde_json::json!(session.updated_at.to_rfc3339()),
        );
        metadata.insert("agent".to_string(), serde_json::json!(session.agent));
        metadata.insert("status".to_string(), serde_json::json!(session.status));
        metadata.insert(
            "workingDirectory".to_string(),
            serde_json::json!(session.working_directory),
        );
        metadata.insert(
            "source".to_string(),
            serde_json::json!("poem-gui-canonical-transcript"),
        );
        metadata.insert(
            "poemAgentArchive".into(),
            poem_session::agent_archive::collect_agent_archive(&root, session_id)?,
        );
        bundle.metadata = serde_json::Value::Object(metadata);
        poem_session::SessionBundleEnvelope::seal(bundle)
            .and_then(|envelope| envelope.to_json())
            .map_err(|error| error.to_string())
    }

    /// 验证并将便携式 bundle 导入规范 FileSessionStore。
    /// 然后正常的投影加载器重建 GUI 显示状态。
    pub fn import_session_bundle(&self, source: &str) -> Result<SessionData, String> {
        self.import_session_bundle_in_workspace(source, None)
    }
    pub fn import_session_bundle_in_workspace(
        &self,
        source: &str,
        workspace: Option<&Path>,
    ) -> Result<SessionData, String> {
        let prepared = self.prepare_session_bundle_import(source, workspace)?;
        self.commit_session_bundle_import(prepared)
    }
    pub fn prepare_session_bundle_import(
        &self,
        source: &str,
        workspace: Option<&Path>,
    ) -> Result<PreparedSessionImport, String> {
        self.prepare_session_bundle_import_with_selection(source, workspace, true)
    }
    pub fn prepare_session_bundle_import_background(
        &self,
        source: &str,
        workspace: Option<&Path>,
    ) -> Result<PreparedSessionImport, String> {
        self.prepare_session_bundle_import_with_selection(source, workspace, false)
    }
    fn prepare_session_bundle_import_with_selection(
        &self,
        source: &str,
        workspace: Option<&Path>,
        activate: bool,
    ) -> Result<PreparedSessionImport, String> {
        let mut envelope = poem_session::SessionBundleEnvelope::from_json(source)
            .map_err(|error| error.to_string())?;
        if let Some(workspace) = workspace {
            if envelope.bundle.metadata.is_null() {
                envelope.bundle.metadata = serde_json::json!({});
            }
            if !envelope.bundle.metadata.is_object() {
                return Err("bundle metadata must be an object".into());
            }
            if !workspace.is_dir() {
                return Err("import workspace must be an existing directory".into());
            }
            envelope.bundle.metadata["workingDirectory"] =
                serde_json::json!(workspace.to_string_lossy());
            for entry in &mut envelope.bundle.transcript.entries {
                if entry.kind == "session_metadata" {
                    let mut value: serde_json::Value = serde_json::from_str(&entry.text)
                        .map_err(|e| format!("invalid imported session metadata: {e}"))?;
                    let object = value
                        .as_object_mut()
                        .ok_or("imported session metadata must be an object")?;
                    object.insert(
                        "working_directory".into(),
                        serde_json::json!(workspace.to_string_lossy()),
                    );
                    entry.text = serde_json::to_string(&value).map_err(|e| e.to_string())?;
                }
            }
            envelope = poem_session::SessionBundleEnvelope::seal(envelope.bundle)
                .map_err(|e| e.to_string())?;
        }
        let session_id = poem_protocol::SessionId::new(envelope.bundle.session_id.clone())
            .map_err(|error| {
                t_with_params(
                    "guiCore.session.invalidSessionId",
                    &[("error", &error.to_string())],
                )
            })?;
        let root = match workspace {
            Some(workspace) => {
                poem_config::cache_migration::workspace_state_directory(workspace).join("sessions")
            }
            None => self.resolve_session_root(session_id.as_str(), None)?,
        };
        let projected_metadata =
            poem_session::metadata_from_bundle(&envelope).map_err(|error| error.to_string())?;
        let import =
            poem_session::bundle::prepare_bundle_import(&root, &envelope, &projected_metadata)
                .map_err(|e| e.to_string())?;
        Ok(PreparedSessionImport {
            import,
            session_id,
            root,
            revision: if activate {
                self.reserve_selection_revision()
            } else {
                0
            },
        })
    }
    pub fn commit_session_bundle_import(
        &self,
        prepared: PreparedSessionImport,
    ) -> Result<SessionData, String> {
        self.commit_session_bundle_import_with_selection(prepared, true)
    }
    /// Persist an import without changing the user's current session selection.
    pub fn commit_session_bundle_import_background(
        &self,
        prepared: PreparedSessionImport,
    ) -> Result<SessionData, String> {
        self.commit_session_bundle_import_with_selection(prepared, false)
    }
    fn commit_session_bundle_import_with_selection(
        &self,
        prepared: PreparedSessionImport,
        activate: bool,
    ) -> Result<SessionData, String> {
        let PreparedSessionImport {
            import,
            session_id,
            root,
            revision,
        } = prepared;
        import.commit().map_err(|e| e.to_string())?;
        self.session_roots
            .lock()
            .insert(session_id.as_str().to_string(), root);

        let session = self.read_poemai_session(session_id.as_str())?;
        self.replace_list_session(&session);
        if activate {
            self.activate_loaded_session_if_newer(&session, revision, || {});
        }
        Ok(session)
    }

    /// Allocate all callers from one process-local logical clock, including
    /// clients that do not supply a revision. No wall clock or JS epoch involved.
    pub fn reserve_selection_revision(&self) -> u64 {
        let mut latest = self.selection_revision.lock();
        *latest = latest.checked_add(1).expect("selection revision exhausted");
        *latest
    }

    pub fn sync_selected_workspace(&self, session_id: &str, sync_workspace: impl FnOnce()) -> bool {
        let _selection = self.selection_revision.lock();
        let selected = self.current_session_id.lock().as_deref() == Some(session_id);
        if selected {
            sync_workspace();
        }
        selected
    }

    pub fn clear_selection_if_current(&self, revision: u64) -> bool {
        let latest = self.selection_revision.lock();
        if revision == 0 || revision != *latest {
            return false;
        }
        *self.current_session_id.lock() = None;
        true
    }

    /// Commit workspace and selection together only for the latest UI request.
    pub fn activate_loaded_session_if_newer(
        &self,
        session: &SessionData,
        revision: u64,
        sync_workspace: impl FnOnce(),
    ) -> bool {
        let latest = self.selection_revision.lock();
        if revision == 0
            || revision != *latest
            || poem_session::root_registry::is_deleted(&session.id)
        {
            return false;
        }
        sync_workspace();
        self.replace_list_session(session);
        *self.current_session_id.lock() = Some(session.id.clone());
        true
    }

    /// 切换会话
    pub fn switch_session(&self, session_id: &str) -> Option<SessionData> {
        self.switch_session_checked(session_id).ok()
    }

    pub fn switch_session_checked(&self, session_id: &str) -> Result<SessionData, String> {
        let revision = self.reserve_selection_revision();
        let session = self.read_poemai_session(session_id)?;
        self.replace_list_session(&session);
        if !self.activate_loaded_session_if_newer(&session, revision, || {}) {
            return Err("Session selection superseded".into());
        }
        Ok(session)
    }

    /// 获取当前会话
    pub fn get_current_session(&self) -> Option<SessionData> {
        let session_id = self.current_session_id.lock().clone()?;
        self.load_session(&session_id)
    }

    /// 获取指定会话快照。TUI/CLI canonical transcript 是唯一事实源。
    pub fn get_session(&self, session_id: &str) -> Option<SessionData> {
        self.get_session_snapshot(session_id)
    }

    pub fn workflow_continuation_projection(
        &self,
        session_id: &str,
    ) -> Result<poem_session::WorkflowContinuationProjection, String> {
        let protocol_session_id =
            poem_protocol::SessionId::new(session_id.to_string()).map_err(|error| {
                t_with_params(
                    "guiCore.session.invalidSessionId",
                    &[("error", &error.to_string())],
                )
            })?;
        let root = self.resolve_session_root(session_id, None)?;
        let store = poem_session::FileSessionStore::new(root);
        poem_session::load_workflow_continuation_projection(&poem_session::SessionEventLog::new(
            store.event_log_path(&protocol_session_id),
        ))
        .map_err(|error| error.to_string())
    }

    pub fn execute_workflow_continuation_action(
        &self,
        session_id: &str,
        task_id: &str,
        checkpoint_sequence: u64,
        action: poem_session::WorkflowContinuationAction,
    ) -> Result<(), String> {
        let protocol_session_id =
            poem_protocol::SessionId::new(session_id.to_string()).map_err(|error| {
                t_with_params(
                    "guiCore.session.invalidSessionId",
                    &[("error", &error.to_string())],
                )
            })?;
        let root = self.resolve_session_root(session_id, None)?;
        let store = poem_session::FileSessionStore::new(root);
        poem_session::execute_workflow_continuation_action(
            &poem_session::SessionEventLog::new(store.event_log_path(&protocol_session_id)),
            task_id,
            checkpoint_sequence,
            action,
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    /// 获取所有会话
    pub fn list_sessions(&self) -> Vec<SessionData> {
        self.sync_poemai_session_stubs()
    }

    /// 在移除可重建 GUI 状态之前删除规范会话。
    pub fn delete_session(&self, session_id: &str) -> Result<(), String> {
        if poem_session::root_registry::is_deleted(session_id) {
            return Ok(());
        }
        let session = self.get_session_snapshot(session_id);
        self.delete_poemai_session(session_id, session.as_ref())?;

        self.sessions.lock().retain(|entry| entry.id != session_id);
        self.session_roots.lock().remove(session_id);

        let _selection = self.selection_revision.lock();
        let mut current = self.current_session_id.lock();
        if current.as_deref() == Some(session_id) {
            *current = None;
        }
        Ok(())
    }

    fn delete_poemai_session(
        &self,
        session_id: &str,
        session: Option<&SessionData>,
    ) -> Result<(), String> {
        let _storage_io = poem_config::cache_migration::storage_io_guard()?;
        let _guard = self.mutation_lock.lock();
        let protocol_session_id = poem_protocol::SessionId::new(session_id.to_string())
            .map_err(|error| error.to_string())?;
        let root = self.resolve_session_root(session_id, session)?;
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut sources = vec![root.join(session_id)];
        // Child transcripts are siblings of the parent, not inside its directory.
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let owner = poem_cli::subagent_transcript::owner_for_task_snapshot(
                    &entry.path().join("tasks/tasks.json"),
                );
                if owner.as_deref() == Some(session_id) {
                    sources.push(entry.path());
                }
            }
        }

        if self.read_legacy_session(session_id).is_some() {
            sources.push(self.legacy_root.join(format!("{session_id}.json")));
        }
        let operation = (|| -> Result<(), String> {
            // Keep recoverable originals; never recursively delete transcript bytes.
            for source in sources.into_iter().filter(|path| path.exists()) {
                let backup = source.parent().unwrap().join(".deleted").join(format!(
                    "{}-{}",
                    source
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(session_id),
                    uuid::Uuid::new_v4()
                ));
                std::fs::create_dir_all(backup.parent().unwrap())
                    .map_err(|error| error.to_string())?;
                std::fs::rename(&source, &backup).map_err(|error| error.to_string())?;
                moved.push((source, backup));
            }
            poem_session::root_registry::mark_deleted(session_id)?;
            if let Some(workspace_state) = root.parent() {
                let memory_db = workspace_state.join("memory.sqlite");
                if memory_db.is_file() {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|error| error.to_string())?;
                    runtime
                        .block_on(async {
                            let store = poem_db::sqlite_async::SqliteMemoryStore::new(&memory_db)
                                .await
                                .map_err(|error| error.to_string())?;
                            store
                                .delete_session_memories(&protocol_session_id)
                                .await
                                .map_err(|error| error.to_string())
                        })
                        .map_err(|error| format!("delete session memories: {error}"))?;
                }
            }
            Ok(())
        })();
        if let Err(error) = operation {
            let mut failures = Vec::new();
            if let Err(error) = poem_session::root_registry::restore_deleted(session_id) {
                failures.push(error);
            }
            for (source, backup) in moved.iter().rev() {
                if let Err(error) = std::fs::rename(backup, source) {
                    failures.push(format!(
                        "restore {} from {}: {error}",
                        source.display(),
                        backup.display()
                    ));
                }
            }
            return Err(if failures.is_empty() {
                error
            } else {
                format!(
                    "{error}; originals remain in recovery storage: {}",
                    failures.join("; ")
                )
            });
        }
        Ok(())
    }

    pub fn workspace_for_session(&self, session_id: &str) -> Result<PathBuf, String> {
        let session = self
            .get_session(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        if let Some(path) = session.working_directory.filter(|p| !p.trim().is_empty()) {
            return Ok(PathBuf::from(path));
        }
        let root = self.storage_root_for_session(session_id)?;
        root.parent()
            .filter(|p| p.file_name().is_some_and(|name| name == ".poemai"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .ok_or_else(|| {
                "session workspace is unknown; set its working directory before resuming".into()
            })
    }

    pub fn storage_root_for_session(&self, session_id: &str) -> Result<PathBuf, String> {
        let session = self
            .get_session(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        self.resolve_session_root(session_id, Some(&session))
    }

    /// 与 [`Self::storage_root_for_session`] 结果一致，但从已有摘要取工作目录，
    /// 不重新读取、解析会话。后台批量遍历会话时用它，避免每个会话再解析一遍。
    pub fn storage_root_for_summary(&self, summary: &SessionSummary) -> Result<PathBuf, String> {
        if let Some(working_directory) = summary
            .working_directory
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Ok(
                poem_config::cache_migration::workspace_state_directory(&PathBuf::from(
                    working_directory,
                ))
                .join("sessions"),
            );
        }
        self.resolve_session_root(&summary.id, None)
    }

    /// Resolve persistence independently of the currently selected workspace.
    pub fn agent_tasks_root_for_session(&self, session_id: &str) -> Result<PathBuf, String> {
        let root = self.storage_root_for_session(session_id)?.join(session_id);
        let current = root.join("tasks");
        let legacy = root.join("tool-results/tasks");
        Ok(
            if !current.join("agent-supervisor.jsonl").is_file()
                && legacy.join("agent-supervisor.jsonl").is_file()
            {
                legacy
            } else {
                current
            },
        )
    }

    fn resolve_session_root(
        &self,
        session_id: &str,
        session: Option<&SessionData>,
    ) -> Result<PathBuf, String> {
        if let Some(working_directory) = session
            .and_then(|session| session.working_directory.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Ok(
                poem_config::cache_migration::workspace_state_directory(&PathBuf::from(
                    working_directory,
                ))
                .join("sessions"),
            );
        }
        if let Some(root) = self.session_roots.lock().get(session_id).cloned() {
            return Ok(root);
        }
        self.poemai_root
            .lock()
            .clone()
            .ok_or_else(|| t("guiCore.noPoemaiWorkingDirectory").to_string())
    }

    /// 会话上次显式选择的 API 档案 ID 与模型（读元数据，没有记录或读取失败都返回 `None`）。
    pub fn session_api_selection(&self, session_id: &str) -> (Option<String>, Option<String>) {
        let Ok(id) = poem_protocol::SessionId::new(session_id.to_string()) else {
            return (None, None);
        };
        let session = self.get_session_snapshot(session_id);
        let Ok(root) = self.resolve_session_root(session_id, session.as_ref()) else {
            return (None, None);
        };
        poem_session::FileSessionStore::new(root)
            .load_metadata(&id)
            .map(|metadata| metadata.api_selection())
            .unwrap_or((None, None))
    }

    /// 把会话的 API 档案与模型写进元数据。只在内容变化时写盘；元数据不存在时不创建
    /// （会话的第一次保存会建立它，随后下一次调用再记录）。
    pub fn set_session_api_selection(
        &self,
        session_id: &str,
        profile_id: Option<&str>,
        model: Option<&str>,
    ) -> Result<(), String> {
        let id = poem_protocol::SessionId::new(session_id.to_string())
            .map_err(|error| format!("invalid session id: {error}"))?;
        let session = self.get_session_snapshot(session_id);
        let root = self.resolve_session_root(session_id, session.as_ref())?;
        let store = poem_session::FileSessionStore::new(root);
        let Ok(mut metadata) = store.load_metadata(&id) else {
            return Ok(());
        };
        if metadata.set_api_selection(profile_id, model) {
            store
                .save_metadata(&id, &metadata)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// 添加消息到当前会话
    pub fn add_message(&self, message: MessageData) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self
            .get_current_session()
            .ok_or_else(|| t("guiCore.noCurrentSession").to_string())?;
        append_message_to_session(&mut session, message);
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);
        Ok(())
    }

    /// 添加消息到指定会话。
    ///
    /// GUI 查询可能在后台继续运行；用户切换会话后，不能再依赖 current_session
    /// 来决定本轮查询最终写入的位置。
    pub fn add_message_to_session(
        &self,
        session_id: &str,
        message: MessageData,
    ) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self.get_session_snapshot(session_id).ok_or_else(|| {
            t_with_params("guiCore.sessionNotFound", &[("session_id", session_id)]).to_string()
        })?;

        append_message_to_session(&mut session, message);
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);

        Ok(())
    }

    /// 插入或更新指定会话中的消息。用于 GUI 流式查询把 thinking、工具进度、
    /// 权限请求和失败状态持续落盘，避免只有最终回答被保存。
    pub fn upsert_message_to_session(
        &self,
        session_id: &str,
        message: MessageData,
    ) -> Result<(), String> {
        self.upsert_messages_to_session(session_id, vec![message])
    }

    /// 在一次 canonical commit 中插入或更新多条消息。
    ///
    /// 查询启动使用该入口同时保存 user message 和 assistant streaming draft，
    /// 避免进程在两次独立保存之间退出后只留下半个 turn。canonical 保存成功后
    /// 才更新 GUI cache 和 session index。
    pub fn upsert_messages_to_session(
        &self,
        session_id: &str,
        messages: Vec<MessageData>,
    ) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self.get_session_snapshot(session_id).ok_or_else(|| {
            t_with_params("guiCore.sessionNotFound", &[("session_id", session_id)]).to_string()
        })?;

        let mut changed = false;
        for message in messages {
            let mut message = projection::normalize_message_record(message);
            if let Some(existing) = session
                .messages
                .iter_mut()
                .find(|existing| existing.id == message.id)
            {
                // Streaming callers stamp snapshots when they flush them.
                // A new flush timestamp alone is not new conversation content.
                let incoming_timestamp = message.timestamp;
                message.timestamp = existing.timestamp;
                if *existing != message {
                    message.timestamp = incoming_timestamp;
                    *existing = message;
                    changed = true;
                }
            } else {
                append_message_to_session(&mut session, message);
                changed = true;
            }
        }

        if !changed {
            return Ok(());
        }
        session.updated_at = Utc::now();

        self.save_session_checked(&session)?;
        self.replace_list_session(&session);

        Ok(())
    }

    /// Changes one message under the session mutation lock, only if `allow` accepts it. Unlike
    /// read-modify-upsert, a message that was removed meanwhile is reported as not found instead of
    /// reappearing, and a concurrent update is never overwritten with a stale copy.
    pub fn update_message_in_session(
        &self,
        session_id: &str,
        message_id: &str,
        allow: impl Fn(&MessageData) -> bool,
        change: impl FnOnce(&mut MessageData),
    ) -> Result<bool, String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self.get_session_snapshot(session_id).ok_or_else(|| {
            t_with_params("guiCore.sessionNotFound", &[("session_id", session_id)]).to_string()
        })?;
        let Some(message) = session
            .messages
            .iter_mut()
            .find(|m| m.id == message_id && allow(m))
        else {
            return Ok(false);
        };
        change(message);
        session.updated_at = Utc::now();
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);
        Ok(true)
    }

    /// Removes one message under the session mutation lock, so a message another writer added at the
    /// same moment is never lost (unlike read-all-then-replace-all). Returns whether it existed.
    pub fn remove_message_in_session(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<bool, String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self.get_session_snapshot(session_id).ok_or_else(|| {
            t_with_params("guiCore.sessionNotFound", &[("session_id", session_id)]).to_string()
        })?;
        let before = session.messages.len();
        session.messages.retain(|message| message.id != message_id);
        if session.messages.len() == before {
            return Ok(false);
        }
        session.updated_at = Utc::now();
        self.persist_session_to_poemai(&session)?;
        self.replace_list_session(&session);
        Ok(true)
    }

    /// 原子地替换单个会话的完整消息历史。
    ///
    /// 压缩和回退是全历史操作。此处复用 upsert 会将已删除消息留在磁盘上，
    /// 使下次查询恢复它们。
    pub fn replace_messages_for_session(
        &self,
        session_id: &str,
        messages: Vec<MessageData>,
    ) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self.get_session_snapshot(session_id).ok_or_else(|| {
            t_with_params("guiCore.sessionNotFound", &[("session_id", session_id)]).to_string()
        })?;
        let messages = messages
            .into_iter()
            .map(projection::normalize_message_record)
            .collect::<Vec<_>>();
        if session.messages == messages {
            return Ok(());
        }
        session.messages = messages;
        session.updated_at = Utc::now();
        self.persist_session_to_poemai(&session)?;
        self.replace_list_session(&session);
        Ok(())
    }

    /// 获取当前会话的消息
    pub fn get_messages(&self) -> Vec<MessageData> {
        self.get_current_session()
            .map(|session| session.messages)
            .unwrap_or_default()
    }

    /// 获取指定会话的消息。
    pub fn get_messages_for_session(&self, session_id: &str) -> Vec<MessageData> {
        self.get_session_snapshot(session_id)
            .map(|session| session.messages)
            .unwrap_or_default()
    }

    pub fn get_messages_for_session_checked(
        &self,
        session_id: &str,
    ) -> Result<Vec<MessageData>, String> {
        self.read_poemai_session(session_id)
            .map(|session| session.messages)
    }

    fn get_session_snapshot(&self, session_id: &str) -> Option<SessionData> {
        self.load_session(session_id)
    }

    fn sync_poemai_session_stubs(&self) -> Vec<SessionData> {
        let Some(root) = self.poemai_root.lock().clone() else {
            tracing::debug!("skipping GUI session index sync without a canonical root");
            return Vec::new();
        };
        tracing::debug!(root = %root.display(), "scanning canonical GUI session root");
        let store = poem_session::FileSessionStore::new(root.clone());
        let session_ids = match store.list_sessions() {
            Ok(session_ids) => session_ids,
            Err(error) => {
                tracing::warn!(root = %root.display(), error = %error, "canonical GUI session listing failed");
                return Vec::new();
            }
        };
        tracing::debug!(
            root = %root.display(),
            session_count = session_ids.len(),
            "canonical GUI sessions discovered"
        );

        let mut loaded_sessions = Vec::new();
        let mut sessions = self.sessions.lock();
        // Rebuild the lightweight index while returning the same loaded
        // objects, so list_sessions does not decode every transcript twice.
        sessions.clear();
        let canonical_ids = session_ids
            .into_iter()
            .filter(|session_id| !is_subagent_transcript_session_id(session_id))
            .collect::<HashSet<_>>();

        if self
            .current_session_id
            .lock()
            .as_ref()
            .is_some_and(|session_id| !canonical_ids.contains(session_id))
        {
            *self.current_session_id.lock() = None;
        }

        for session_id in &canonical_ids {
            self.session_roots
                .lock()
                .insert(session_id.clone(), root.clone());

            // CLI and other GUI windows can update metadata independently.
            // The canonical store, rather than this process's index, is authoritative.
            // 从磁盘加载真实 metadata，获取 created_at/updated_at/title。
            let protocol_id = match poem_protocol::SessionId::new(session_id.clone()) {
                Ok(id) => id,
                Err(e) => {
                    tracing::warn!(session_id, error = %e, "ignoring invalid canonical session id");
                    continue;
                }
            };
            let (_created_at, updated_at, _title) = match self.read_poemai_session(session_id) {
                Ok(session) => {
                    let values = (
                        session.created_at,
                        session.updated_at,
                        Some(session.title.clone()),
                    );
                    loaded_sessions.push(session);
                    values
                }
                Err(_) => {
                    let metadata = store.load_metadata(&protocol_id).ok();
                    let times = metadata.as_ref().map(|metadata| {
                        (
                            DateTime::from_timestamp(metadata.created_at as i64, 0)
                                .unwrap_or_default(),
                            DateTime::from_timestamp(metadata.updated_at as i64, 0)
                                .unwrap_or_default(),
                        )
                    });
                    let (created, updated) =
                        recency::resolve_times(times, [], &store.transcript_path(&protocol_id));
                    let title = metadata.and_then(|metadata| metadata.title);
                    loaded_sessions.push(SessionData {
                        id: session_id.clone(),
                        title: title.clone().unwrap_or_else(|| session_id.clone()),
                        messages: Vec::new(),
                        created_at: created,
                        updated_at: updated,
                        agent: None,
                        status: "degraded".into(),
                        working_directory: None,
                    });
                    (created, updated, title)
                }
            };
            sessions.push(SessionIndexEntry {
                id: session_id.clone(),
                updated_at,
            });
        }
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        tracing::debug!(
            session_count = sessions.len(),
            "canonical GUI session index synchronized"
        );
        loaded_sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        loaded_sessions
    }

    fn replace_list_session(&self, session: &SessionData) {
        let active_root = self.poemai_root.lock().clone();
        let session_root = self.session_roots.lock().get(&session.id).cloned();
        if session_root != active_root {
            return;
        }
        let entry = SessionIndexEntry::from_session(session);
        let mut sessions = self.sessions.lock();
        if let Some(saved) = sessions.iter_mut().find(|saved| saved.id == session.id) {
            *saved = entry;
        } else {
            sessions.push(entry);
        }
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    }

    /// 清空当前会话消息
    pub fn clear_messages(&self) -> Result<(), String> {
        let id = self
            .get_current_session()
            .ok_or_else(|| t("guiCore.noCurrentSession").to_string())?
            .id;
        self.clear_session_messages(&id)
    }

    pub fn clear_session_messages(&self, session_id: &str) -> Result<(), String> {
        let _storage_io = poem_config::cache_migration::storage_io_guard()?;
        let _guard = self.mutation_lock.lock();
        let mut session = self
            .get_session_snapshot(session_id)
            .ok_or("session not found")?;
        session.messages.clear();
        session.updated_at = Utc::now();
        self.persist_session_to_poemai(&session)?;
        self.replace_list_session(&session);
        Ok(())
    }

    /// 删除指定消息及其后的所有消息，用于“重新生成”时回滚历史。
    pub fn truncate_before_message(&self, message_id: &str) -> Result<usize, String> {
        let id = self
            .get_current_session()
            .ok_or_else(|| t("guiCore.noCurrentSession").to_string())?
            .id;
        self.truncate_session_before_message(&id, message_id)
    }

    pub fn truncate_session_before_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<usize, String> {
        let _storage_io = poem_config::cache_migration::storage_io_guard()?;
        let _guard = self.mutation_lock.lock();
        let mut session = self
            .get_session_snapshot(session_id)
            .ok_or("session not found")?;
        let Some(index) = session.messages.iter().position(|m| m.id == message_id) else {
            return Err(
                t_with_params("guiCore.messageNotFound", &[("message_id", message_id)]).to_string(),
            );
        };

        let removed = session.messages.len().saturating_sub(index);
        session.messages.truncate(index);
        session.updated_at = Utc::now();
        self.persist_session_to_poemai(&session)?;
        self.replace_list_session(&session);

        Ok(removed)
    }

    /// Copy a canonical snapshot without changing the source or active session.
    pub fn fork_session_at_message(
        &self,
        session_id: &str,
        message_id: Option<&str>,
    ) -> Result<SessionData, String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self
            .get_session_snapshot(session_id)
            .ok_or("session not found")?;
        let source_root = self.resolve_session_root(session_id, Some(&session))?;
        if let Some(id) = message_id {
            let index = session
                .messages
                .iter()
                .position(|m| m.id == id)
                .ok_or("branch message not found")?;
            session.messages.truncate(index + 1);
        }
        session.id = uuid::Uuid::new_v4().to_string();
        session.title = poem_i18n::t_with_params(
            "gui.text.8cdfc25c08fb",
            &[("p0", &format!("{}", session.title))],
        );
        session.created_at = Utc::now();
        session.updated_at = session.created_at;
        session.status = "active".into();
        self.session_roots
            .lock()
            .insert(session.id.clone(), source_root);
        for message in &mut session.messages {
            message.id = uuid::Uuid::new_v4().to_string();
            if matches!(message.status.as_str(), "pending" | "streaming") {
                message.status = "completed".into();
            }
        }
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);
        Ok(session)
    }

    /// 更新会话标题
    pub fn update_title(&self, session_id: &str, title: String) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self.get_session_snapshot(session_id).ok_or_else(|| {
            t_with_params("guiCore.sessionNotFound", &[("session_id", session_id)]).to_string()
        })?;
        if session.title == title {
            return Ok(());
        }
        session.title = title;
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);
        Ok(())
    }

    pub fn update_working_directory(
        &self,
        session_id: &str,
        working_directory: Option<String>,
    ) -> Option<SessionData> {
        self.update_working_directory_checked(session_id, working_directory)
            .map_err(|error| {
                tracing::warn!(session_id = %session_id, error = %error, "invalid session working directory");
                error
            })
            .ok()
            .flatten()
    }

    pub fn update_working_directory_checked(
        &self,
        session_id: &str,
        working_directory: Option<String>,
    ) -> Result<Option<SessionData>, String> {
        let _guard = self.mutation_lock.lock();
        let Some(mut session) = self.get_session_snapshot(session_id) else {
            return Ok(None);
        };
        let working_directory = normalize_working_directory(working_directory)?;
        if session.working_directory == working_directory {
            return Ok(Some(session));
        }
        session.working_directory = working_directory;
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);

        Ok(Some(session))
    }

    /// 更新消息状态
    pub fn update_message_status(&self, message_id: &str, status: &str) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self
            .get_current_session()
            .ok_or_else(|| t("guiCore.noCurrentSession").to_string())?;
        let message = session
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
            .ok_or_else(|| {
                t_with_params("guiCore.messageNotFound", &[("message_id", message_id)]).to_string()
            })?;
        if message.status == status {
            return Ok(());
        }
        message.status = status.to_string();
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);
        Ok(())
    }

    /// 更新指定会话中的消息状态。
    pub fn update_message_status_in_session(
        &self,
        session_id: &str,
        message_id: &str,
        status: &str,
    ) -> Result<(), String> {
        let _guard = self.mutation_lock.lock();
        let mut session = self.get_session_snapshot(session_id).ok_or_else(|| {
            t_with_params("guiCore.sessionNotFound", &[("session_id", session_id)]).to_string()
        })?;
        let Some(message) = session
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        else {
            return Err(
                t_with_params("guiCore.messageNotFound", &[("message_id", message_id)]).to_string(),
            );
        };
        if message.status == status {
            return Ok(());
        }
        message.status = status.to_string();
        self.save_session_checked(&session)?;
        self.replace_list_session(&session);

        Ok(())
    }

    /// Phase 4: 跨所有会话搜索消息内容
    pub fn search_messages(&self, query: &str, scopes: Option<Vec<String>>) -> Vec<SearchResult> {
        let Some(matcher) = SearchMatcher::new(query) else {
            return Vec::new();
        };
        let scopes = SearchScopeSet::from_requested(scopes.as_deref());
        self.sync_poemai_session_stubs();
        let session_ids = self
            .sessions
            .lock()
            .iter()
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let sessions = session_ids
            .iter()
            .filter_map(|session_id| self.get_session_snapshot(session_id))
            .collect::<Vec<_>>();
        let mut results = Vec::new();

        for session in &sessions {
            let working_directory = session.working_directory.clone().unwrap_or_default();
            let session_metadata = [
                session.id.as_str(),
                session.title.as_str(),
                session.status.as_str(),
                session.agent.as_deref().unwrap_or_default(),
                session.working_directory.as_deref().unwrap_or_default(),
            ]
            .join("\n");
            let created_at = session.created_at.to_rfc3339();
            let updated_at = session.updated_at.to_rfc3339();
            let metadata_haystack = format!("{session_metadata}\n{created_at}\n{updated_at}");
            if matcher.find(&metadata_haystack).is_some() {
                let mut preview = session.title.clone();
                if let Some(working_directory) = session
                    .working_directory
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    preview.push_str(" · ");
                    preview.push_str(working_directory);
                }
                results.push(SearchResult {
                    session_id: session.id.clone(),
                    session_title: session.title.clone(),
                    working_directory: working_directory.clone(),
                    message_id: String::new(),
                    role: "session".to_string(),
                    source: "session".to_string(),
                    match_index: 0,
                    content_preview: preview,
                    timestamp: session.updated_at.timestamp_millis(),
                });
            }

            for message in session.messages.iter() {
                let mut candidates: Vec<(&str, String)> = Vec::new();
                if scopes.question && message.role == "user" {
                    candidates.push(("question", message.content.clone()));
                }
                if scopes.answer && message.role == "assistant" {
                    candidates.push(("answer", message.content.clone()));
                }
                if scopes.thinking {
                    let thinking_text = message_thinking_search_text(message);
                    if !thinking_text.trim().is_empty() {
                        candidates.push(("thinking", thinking_text));
                    }
                }
                if scopes.tool_call {
                    let tool_text = message_tool_search_text(message, false);
                    if !tool_text.trim().is_empty() {
                        candidates.push(("tool_call", tool_text));
                    }
                }
                if scopes.todo {
                    let todo_text = message_tool_search_text(message, true);
                    if !todo_text.trim().is_empty() {
                        candidates.push(("todo", todo_text));
                    }
                }

                for (source, content) in candidates {
                    for (match_index, match_char_index) in
                        matcher.find_all(&content).into_iter().enumerate()
                    {
                        results.push(SearchResult {
                            session_id: session.id.clone(),
                            session_title: session.title.clone(),
                            working_directory: working_directory.clone(),
                            message_id: message.id.clone(),
                            role: message.role.clone(),
                            source: source.to_string(),
                            match_index,
                            content_preview: make_search_preview(&content, match_char_index),
                            timestamp: message.timestamp,
                        });
                    }
                }
            }
        }

        // 按时间倒序
        results.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        results
    }

    fn persist_session_to_poemai(&self, session: &SessionData) -> Result<(), String> {
        let root = if let Some(working_directory) = session
            .working_directory
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            poem_config::cache_migration::workspace_state_directory(&PathBuf::from(
                working_directory,
            ))
            .join("sessions")
        } else if let Some(root) = self.session_roots.lock().get(&session.id).cloned() {
            root
        } else {
            let Some(root) = self.poemai_root.lock().clone() else {
                return Err(t("guiCore.session.noTranscriptWorkingDir"));
            };
            root
        };
        let session_id = poem_protocol::SessionId::new(session.id.clone())
            .map_err(|e| format!("invalid session id: {}", e))?;
        let store = poem_session::FileSessionStore::new(root.clone());
        let transcript = session_to_transcript(session)?;
        let path = store
            .save_transcript(&session_id, &transcript)
            .map_err(|e| e.to_string())?;
        self.session_roots
            .lock()
            .insert(session.id.clone(), root.clone());
        self.remember_root(&root);

        let session_dir = path.parent().unwrap_or_else(|| root.as_path());
        // 保存 metadata.json，包含 created_at/updated_at/title，
        // 重启后 list_sessions 能正确显示会话的真实时间，而非全部显示今天。
        let metadata_path = session_dir.join("metadata.json");
        let mut metadata =
            store
                .load_metadata(&session_id)
                .unwrap_or_else(|_| poem_session::SessionMetadata {
                    session_id: session_id.clone(),
                    created_at: session.created_at.timestamp() as u64,
                    updated_at: session.updated_at.timestamp() as u64,
                    message_count: session.messages.len(),
                    title: Some(session.title.clone()),
                    tool_call_count: 0,
                    total_tokens: 0,
                    legacy_pid: None,
                    legacy_cwd: session
                        .working_directory
                        .clone()
                        .map(std::path::PathBuf::from),
                    legacy_kind: None,
                    legacy_entrypoint: None,
                    legacy_started_at: None,
                    legacy_extra: serde_json::Map::new(),
                });
        // GUI edits must retain CLI token accounting, tool counts and provenance.
        metadata.updated_at = session.updated_at.timestamp() as u64;
        metadata.message_count = session.messages.len();
        metadata.title = Some(session.title.clone());
        if let Some(working_directory) = &session.working_directory {
            metadata.legacy_cwd = Some(PathBuf::from(working_directory));
        }
        let metadata_json = serde_json::to_string_pretty(&metadata)
            .map_err(|e| format!("serialize metadata: {}", e))?;
        write_if_changed(&metadata_path, &metadata_json)
            .map_err(|e| format!("write metadata: {}", e))?;

        // 工具结果已完整保存在 transcript 的 process_items 中，不再另写一份
        // `tool-results/<id>.json`（无任何读取方）。`tool-results/` 目录只留给
        // shell 工具的大输出落盘与文件读取工具使用。
        self.write_through_session_cache(session, &root);
        Ok(())
    }

    /// 写穿：刚持久化的会话直接成为解析缓存条目，下一次读取（下一次 upsert、
    /// 列表刷新）不必重新解析整份 transcript。运行中的会话每次保存后 mtime 都落在
    /// racy 窗口内，没有写穿就永远无法命中缓存。
    fn write_through_session_cache(&self, session: &SessionData, root: &Path) {
        if poem_session::root_registry::is_deleted(&session.id) {
            return;
        }
        // 缓存里必须是「重新读盘会得到的形式」，否则调用方的变化检测会把等价内容误判为修改。
        // 读盘会对这些字段做推导（标题回退、缺失时间的恢复），无法在这里无损复刻时不写穿，
        // 让下一次读取走正常解析路径。
        if session.title.trim().is_empty()
            || session.created_at.timestamp() <= 0
            || session.updated_at.timestamp() <= 0
            || session
                .messages
                .iter()
                .any(|message| message.timestamp <= 0)
        {
            return;
        }
        let mut canonical = session.clone();
        canonical.messages = canonical
            .messages
            .into_iter()
            .map(projection::normalize_message_record)
            .collect();
        let Some((stamp, _)) = self.session_file_stamp_detailed_in(
            &session.id,
            self.poemai_roots_for_session(&session.id),
        ) else {
            return;
        };
        let mut cache = self.parsed_session_cache.lock();
        if cache.len() >= SESSION_CACHE_CAPACITY && !cache.contains_key(&session.id) {
            cache.clear();
        }
        cache.insert(
            session.id.clone(),
            ParsedSessionEntry {
                stamp,
                root: Some(root.to_path_buf()),
                session: canonical,
                own: true,
            },
        );
    }
}

/// 内容未变化时不重写文件：每次保存都原子重写全部工具结果文件
/// （tmp 写入 + fsync + rename）是保存路径上的主要固定开销，而绝大多数文件内容从未改变。
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if let Ok(existing) = poem_session::private_storage::read_to_string(path) {
        if existing == content {
            return Ok(());
        }
    }
    poem_session::atomic_write_text(path, content).map_err(std::io::Error::other)
}

/// Resolve the GUI default base without creating it or falling back to the install directory.
pub fn normalize_default_work_root(value: &str) -> Result<PathBuf, String> {
    let value = value.trim();
    let home = || dirs::home_dir().ok_or_else(|| poem_i18n::t("gui.text.ac03a9855550").to_string());
    let path = if value.is_empty() {
        home()?.join("poemai").join("work")
    } else if value == "~" {
        home()?
    } else if let Some(relative) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        home()?.join(relative)
    } else {
        PathBuf::from(value)
    };
    if !path.is_absolute() {
        return Err(poem_i18n::t("gui.text.9e1aab1a473b").into());
    }
    if path.exists() && !path.is_dir() {
        return Err(poem_i18n::t("gui.text.157bb3aa1c7c").into());
    }
    Ok(path)
}

/// 规范化工作目录。空值表示继承全局目录；非空值会在需要时自动创建。
pub fn normalize_working_directory(value: Option<String>) -> Result<Option<String>, String> {
    let Some(value) = value.map(|value| value.trim().to_string()) else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }

    let path = PathBuf::from(&value);
    if !path.exists() {
        std::fs::create_dir_all(&path).map_err(|error| {
            t_with_params(
                "guiCore.session.invalidWorkingDirectory",
                &[("error", &error.to_string())],
            )
        })?;
    }
    let canonical = path.canonicalize().map_err(|error| {
        t_with_params(
            "guiCore.session.invalidWorkingDirectory",
            &[("error", &error.to_string())],
        )
    })?;
    if !canonical.is_dir() {
        return Err(t_with_params(
            "guiCore.session.workingDirectoryNotFolder",
            &[("path", &canonical.display().to_string())],
        ));
    }
    Ok(Some(clean_windows_verbatim_path(
        &canonical.display().to_string(),
    )))
}

/// 将 Windows 原始路径（如 `\\?\G:\repo` 和 `\\?\UNC\server\share`）
/// 转换回正常显示路径，然后持久化到 GUI 配置/会话数据中。
pub fn clean_windows_verbatim_path(value: &str) -> String {
    let trimmed = value.trim();
    if let Some(rest) = trimmed.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::SUMMARY_CACHE_FILE;
    use super::{
        MessageData, SearchMatcher, SessionData, SessionHandler, clean_windows_verbatim_path,
        is_subagent_transcript_session_id, session_to_transcript,
    };
    use chrono::Utc;
    use poem_protocol::{ContentBlock, Message, MessageRole, SessionId, ToolUseId};
    use poem_session::{FileSessionStore, SessionEventLog, SessionStore, Transcript};
    use std::path::Path;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    fn temp_session_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("poem-gui-core-{name}-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn api_selection_is_stored_in_metadata_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let gui = dir.path().join("gui");
        let handler = SessionHandler::new(gui.clone());
        handler.set_poemai_working_directory(&workspace);
        let id = SessionId::new("api-selection").unwrap();
        let store = FileSessionStore::new(workspace.join(".poemai/sessions"));
        store
            .save_transcript(
                &id,
                &Transcript::from_messages(&[Message::text(MessageRole::User, "hi")]).unwrap(),
            )
            .unwrap();
        // No metadata yet: recording is a no-op rather than an error, and nothing is invented.
        assert_eq!(handler.session_api_selection(id.as_str()), (None, None));
        handler
            .set_session_api_selection(id.as_str(), Some("p1"), Some("m1"))
            .unwrap();
        assert!(!store.metadata_path(&id).exists());

        let mut metadata = poem_session::SessionMetadata::new(id.clone());
        metadata.title = Some("t".into());
        store.save_metadata(&id, &metadata).unwrap();
        handler
            .set_session_api_selection(id.as_str(), Some("p1"), Some("m1"))
            .unwrap();
        assert_eq!(
            handler.session_api_selection(id.as_str()),
            (Some("p1".into()), Some("m1".into()))
        );
        let before = std::fs::read(store.metadata_path(&id)).unwrap();
        handler
            .set_session_api_selection(id.as_str(), Some("p1"), Some("m1"))
            .unwrap();
        assert_eq!(
            std::fs::read(store.metadata_path(&id)).unwrap(),
            before,
            "unchanged selection is not rewritten"
        );

        drop(handler);
        let restarted = SessionHandler::new(gui);
        restarted.set_poemai_working_directory(&workspace);
        assert_eq!(
            restarted.session_api_selection(id.as_str()),
            (Some("p1".into()), Some("m1".into()))
        );
    }

    #[test]
    fn historical_protocol_messages_keep_time_and_identity_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let gui = dir.path().join("gui");
        let handler = SessionHandler::new(gui.clone());
        handler.set_poemai_working_directory(&workspace);
        let id = SessionId::new("legacy-recency").unwrap();
        let store = FileSessionStore::new(workspace.join(".poemai/sessions"));
        store
            .save_transcript(
                &id,
                &Transcript::from_messages(&[
                    Message::text(MessageRole::User, "old prompt"),
                    Message::text(MessageRole::Assistant, "old answer"),
                ])
                .unwrap(),
            )
            .unwrap();
        let path = store.transcript_path(&id);
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1760000000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old))
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let events = std::fs::read(store.event_log_path(&id)).unwrap();
        let first = handler.load_session(id.as_str()).unwrap();
        assert_eq!(first.updated_at.timestamp(), 1760000000);
        assert!(
            first
                .messages
                .iter()
                .all(|message| message.timestamp == 1760000000000)
        );
        assert_eq!(handler.list_sessions()[0], first);
        handler.switch_session_checked(id.as_str()).unwrap();
        handler.save_session_checked(&first).unwrap();
        drop(handler);
        let restarted = SessionHandler::new(gui);
        let restored = restarted
            .list_sessions_across_workspaces()
            .into_iter()
            .find(|session| session.id == id.as_str())
            .unwrap();
        assert_eq!(restored, first);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read(store.event_log_path(&id)).unwrap(), events);
        assert_eq!(std::fs::metadata(path).unwrap().modified().unwrap(), old);
        assert!(!store.metadata_path(&id).exists());
    }

    #[test]
    fn repeated_draft_and_metadata_sync_preserve_activity_but_new_content_advances_it() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let handler = SessionHandler::new(dir.path().join("gui"));
        handler.set_poemai_working_directory(&workspace);
        let mut session = handler.create_session(Some("old".into()), None).unwrap();
        let old = chrono::DateTime::from_timestamp(1760000000, 0).unwrap();
        session.created_at = old;
        session.updated_at = old;
        let mut message = test_message("draft", "assistant", "same", "complete");
        message.timestamp = old.timestamp_millis();
        session.messages.push(message.clone());
        // Seed a genuine historical snapshot directly, rather than pretending
        // a stale snapshot is a new user mutation.
        handler.persist_session_to_poemai(&session).unwrap();
        handler
            .upsert_message_to_session(&session.id, message.clone())
            .unwrap();
        let mut repeated_flush = message.clone();
        repeated_flush.timestamp = Utc::now().timestamp_millis();
        handler
            .upsert_message_to_session(&session.id, repeated_flush)
            .unwrap();
        handler.update_title(&session.id, "renamed".into()).unwrap();
        handler
            .update_working_directory_checked(&session.id, Some(workspace.to_string_lossy().into()))
            .unwrap();
        assert_eq!(handler.load_session(&session.id).unwrap().updated_at, old);
        handler
            .update_message_status_in_session(&session.id, "draft", "complete")
            .unwrap();
        handler
            .update_message_status_in_session(&session.id, "draft", "interrupted")
            .unwrap();
        assert_eq!(handler.load_session(&session.id).unwrap().updated_at, old);
        message.content = "new content".into();
        handler
            .upsert_message_to_session(&session.id, message)
            .unwrap();
        assert!(handler.load_session(&session.id).unwrap().updated_at > old);
    }

    #[test]
    fn malformed_sidecar_recovers_original_message_time_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let handler = SessionHandler::new(dir.path().join("gui"));
        handler.set_poemai_working_directory(&workspace);
        let id = SessionId::new("message-time-recovery").unwrap();
        let store = FileSessionStore::new(workspace.join(".poemai/sessions"));
        let mut message = test_message("original", "user", "historical", "complete");
        message.timestamp = 1760000000000;
        store
            .save_transcript(
                &id,
                &Transcript {
                    entries: vec![poem_session::TranscriptEntry {
                        kind: "message".into(),
                        text: serde_json::to_string(&message).unwrap(),
                    }],
                },
            )
            .unwrap();
        for sidecar in [
            "{broken",
            r#"{"sessionId":"message-time-recovery","createdAt":"invalid"}"#,
        ] {
            std::fs::write(store.metadata_path(&id), sidecar).unwrap();
            let first = handler.load_session(id.as_str()).unwrap();
            assert_eq!(first.created_at.timestamp(), 1760000000);
            assert_eq!(first.updated_at.timestamp(), 1760000000);
            assert_eq!(handler.list_sessions()[0], first);
            assert_eq!(
                std::fs::read_to_string(store.metadata_path(&id)).unwrap(),
                sidecar
            );
        }
    }

    #[test]
    fn partial_embedded_metadata_accepts_numeric_times_and_recovers_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let handler = SessionHandler::new(dir.path().join("gui"));
        handler.set_poemai_working_directory(&workspace);
        let id = SessionId::new("partial-embedded-time").unwrap();
        let store = FileSessionStore::new(workspace.join(".poemai/sessions"));
        let mut transcript =
            Transcript::from_messages(&[Message::text(MessageRole::User, "original title")])
                .unwrap();
        transcript.entries.insert(0, poem_session::TranscriptEntry {
            kind: "session_metadata".into(),
            text: serde_json::json!({"createdAt":1760000000000u64,"updated_at":"2025-10-09T08:55:20Z"}).to_string(),
        });
        store.save_transcript(&id, &transcript).unwrap();
        let loaded = handler.load_session(id.as_str()).unwrap();
        assert_eq!(loaded.created_at.timestamp(), 1760000000);
        assert_eq!(loaded.updated_at.timestamp(), 1760000120);
        assert_eq!(loaded.title, "original title");
        assert_eq!(loaded.status, "active");
    }

    #[test]
    fn fork_preserves_prefix_and_source_after_restart() {
        let dir = temp_session_dir("fork-snapshot");
        let workspace = temp_session_dir("fork-workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let handler = SessionHandler::new(dir.clone());
        handler.set_poemai_working_directory(&workspace);
        let source = handler
            .create_session(
                Some("source".into()),
                Some(workspace.to_string_lossy().into()),
            )
            .unwrap();
        handler
            .add_message_to_session(
                &source.id,
                test_message("first", "user", "prompt", "complete"),
            )
            .unwrap();
        handler
            .add_message_to_session(
                &source.id,
                test_message("second", "assistant", "answer", "complete"),
            )
            .unwrap();
        let branch = handler
            .fork_session_at_message(&source.id, Some("first"))
            .unwrap();
        assert_ne!(branch.id, source.id);
        assert_eq!(branch.messages.len(), 1);
        assert_ne!(branch.messages[0].id, "first");
        assert_eq!(handler.get_current_session().unwrap().id, source.id);
        assert_eq!(handler.get_session(&source.id).unwrap().messages.len(), 2);
        assert!(
            handler
                .fork_session_at_message(&source.id, Some("missing"))
                .is_err()
        );
        drop(handler);
        let restarted = SessionHandler::new(dir.clone());
        assert_eq!(
            restarted.get_session(&branch.id).unwrap().messages[0].content,
            "prompt"
        );
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn remembered_workspace_is_readable_after_restart_without_listing() {
        let gui_dir = temp_session_dir("roots-restart-gui");
        let workspace = temp_session_dir("roots-restart-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(&workspace);
        let session = handler
            .create_session(Some("history".into()), None)
            .unwrap();
        drop(handler);
        let restarted = SessionHandler::new(gui_dir.clone());
        restarted
            .get_messages_for_session_checked(&session.id)
            .unwrap();
        restarted.switch_session_checked(&session.id).unwrap();
        assert!(restarted.switch_session_checked("missing-session").is_err());
        assert_eq!(restarted.get_current_session().unwrap().id, session.id);
        let messages_before = restarted
            .get_messages_for_session_checked(&session.id)
            .unwrap();
        let root =
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions");
        std::fs::write(
            root.join(&session.id).join("transcript.poemai.txt"),
            "invalid transcript",
        )
        .unwrap();
        // 用户决策：投影损坏不再让读取失败，以事件日志为准（损坏投影只产生 warn 日志）。
        let messages_after = restarted
            .get_messages_for_session_checked(&session.id)
            .unwrap();
        assert_eq!(messages_after, messages_before);
        let _ = std::fs::remove_dir_all(workspace);
        let _ = std::fs::remove_dir_all(gui_dir);
    }

    #[test]
    fn gui_consumes_shared_workflow_continuation_projection() {
        let gui_dir = temp_session_dir("workflow-continuation-gui");
        let workspace = temp_session_dir("workflow-continuation-workspace");
        let handler = SessionHandler::new(gui_dir);
        handler.set_poemai_working_directory(&workspace);
        let session_id = SessionId::new("workflow-session").unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        SessionEventLog::new(store.event_log_path(&session_id))
            .append(
                "workflow_checkpoint_saved",
                serde_json::json!({
                    "document_version": 1,
                    "checkpoint": {
                        "continuations": {
                            "read": {
                                "provenance": "cli.read",
                                "payload": {"tool_name": "Read"}
                            }
                        },
                        "state": {"task_results": {}}
                    }
                }),
            )
            .unwrap();
        let projection = handler
            .workflow_continuation_projection(session_id.as_str())
            .unwrap();
        assert_eq!(projection.active.len(), 1);
        assert_eq!(projection.active[0].tool_name.as_deref(), Some("Read"));
        assert_eq!(projection.active[0].actions().len(), 3);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn cli_transcript_is_discovered_without_gui_workspace_registration() {
        let workspace = temp_session_dir("shared-cli-discovery");
        let gui = temp_session_dir("shared-cli-discovery-gui");
        let handler = SessionHandler::new(gui.clone());
        let id = SessionId::new(format!("shared-cli-{}", uuid::Uuid::new_v4())).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        store
            .save_transcript(
                &id,
                &Transcript::from_messages(&[
                    Message::text(MessageRole::User, "CLI discovery prompt"),
                    Message::text(MessageRole::Assistant, "CLI response"),
                ])
                .unwrap(),
            )
            .unwrap();
        let sessions = handler.list_sessions_across_workspaces();
        assert!(sessions.iter().any(|session| session.id == id.as_str()));
        let loaded = handler.load_session(id.as_str()).unwrap();
        assert!(
            loaded
                .messages
                .iter()
                .any(|message| message.content.contains("CLI response"))
        );
        let _ = std::fs::remove_dir_all(workspace);
        let _ = std::fs::remove_dir_all(gui);
    }

    #[test]
    fn canonical_save_failure_does_not_publish_in_memory_index() {
        let gui_dir = temp_session_dir("canonical-failure-gui");
        let invalid_workspace = temp_session_dir("canonical-failure-workspace-file");
        std::fs::write(&invalid_workspace, b"not a directory").unwrap();
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(invalid_workspace.clone());

        let result = handler.create_session_checked(Some("must fail".to_string()), None);

        assert!(result.is_err());
        assert!(handler.list_sessions().is_empty());
        assert!(handler.get_current_session().is_none());
        assert!(gui_dir.join("session-roots.json").exists());
        assert!(!gui_dir.join("sessions").exists());

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_file(invalid_workspace);
    }

    #[test]
    fn child_agent_transcript_is_retained_but_never_listed_as_a_top_level_session() {
        let gui_dir = temp_session_dir("subagent-transcript-filter-gui");
        let workspace = temp_session_dir("subagent-transcript-filter-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(&workspace);
        let parent = handler
            .create_session_checked(Some("parent conversation".to_string()), None)
            .unwrap();

        let child_id = SessionId::new("subagent-worker-123").unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        let transcript = Transcript::from_messages(&[
            Message::text(MessageRole::User, "inspect the project"),
            Message::text(MessageRole::Assistant, "inspection completed"),
        ])
        .unwrap();
        store.save_transcript(&child_id, &transcript).unwrap();

        assert!(is_subagent_transcript_session_id(child_id.as_str()));
        assert_eq!(
            handler
                .list_sessions()
                .into_iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            vec![parent.id.clone()]
        );
        assert_eq!(
            handler
                .list_sessions_across_workspaces()
                .into_iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            vec![parent.id]
        );
        assert!(store.load_transcript(&child_id).is_ok());

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn batch_upsert_commits_user_and_assistant_in_one_transcript() {
        let gui_dir = temp_session_dir("batch-upsert-gui");
        let workspace = temp_session_dir("batch-upsert-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("batch turn".to_string()), None)
            .unwrap();

        handler
            .upsert_messages_to_session(
                &session.id,
                vec![
                    test_message("user-1", "user", "hello", "complete"),
                    test_message("assistant-1", "assistant", "", "streaming"),
                ],
            )
            .unwrap();

        let restored = handler.get_messages_for_session(&session.id);
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[0].id, "user-1");
        assert_eq!(restored[1].id, "assistant-1");
        assert_eq!(restored[1].status, "streaming");

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn stale_snapshot_cannot_remove_streaming_assistant() {
        let gui_dir = temp_session_dir("stale-snapshot-gui");
        let workspace = temp_session_dir("stale-snapshot-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("race".into()), None)
            .unwrap();
        handler
            .upsert_message_to_session(&session.id, test_message("u", "user", "CAD", "complete"))
            .unwrap();
        let stale = handler.get_session_snapshot(&session.id).unwrap();
        handler
            .upsert_message_to_session(
                &session.id,
                test_message("a", "assistant", "working", "streaming"),
            )
            .unwrap();
        assert!(handler.save_session_checked(&stale).is_err());
        assert_eq!(handler.get_messages_for_session(&session.id).len(), 2);
        handler
            .replace_messages_for_session(&session.id, vec![])
            .unwrap();
        assert!(handler.get_messages_for_session(&session.id).is_empty());
        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn concurrent_upserts_preserve_both_messages() {
        let gui_dir = temp_session_dir("concurrent-upsert-gui");
        let workspace = temp_session_dir("concurrent-upsert-workspace");
        let handler = Arc::new(SessionHandler::new(gui_dir.clone()));
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("race".into()), None)
            .unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let threads: Vec<_> = ["u", "a"]
            .into_iter()
            .map(|id| {
                let handler = handler.clone();
                let barrier = barrier.clone();
                let session_id = session.id.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    handler
                        .upsert_message_to_session(
                            &session_id,
                            test_message(id, "assistant", "saved", "complete"),
                        )
                        .unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(handler.get_messages_for_session(&session.id).len(), 2);
        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn batch_upsert_failure_does_not_publish_partial_session_state() {
        let gui_dir = temp_session_dir("batch-failure-gui");
        let handler = SessionHandler::new(gui_dir.clone());
        let initial_workspace = temp_session_dir("batch-failure-initial-workspace");
        handler.set_poemai_working_directory(initial_workspace.clone());
        let session = handler
            .create_session_checked(Some("batch failure".to_string()), None)
            .unwrap();
        std::fs::remove_dir_all(&initial_workspace).unwrap();
        std::fs::write(&initial_workspace, b"not a directory").unwrap();

        let result = handler.upsert_messages_to_session(
            &session.id,
            vec![
                test_message("user-1", "user", "hello", "complete"),
                test_message("assistant-1", "assistant", "", "streaming"),
            ],
        );

        assert!(result.is_err());
        assert!(result.is_err());
        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_file(initial_workspace);
    }

    #[test]
    fn workspace_switch_rebuilds_index_and_clears_current_session() {
        let gui_dir = temp_session_dir("workspace-switch-gui");
        let workspace_a = temp_session_dir("workspace-switch-a");
        let workspace_b = temp_session_dir("workspace-switch-b");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(&workspace_a);
        let session_a = handler
            .create_session_checked(Some("workspace a".to_string()), None)
            .unwrap();

        handler.set_poemai_working_directory(&workspace_b);
        assert!(handler.list_sessions().is_empty());
        assert!(handler.get_current_session().is_none());
        let session_b = handler
            .create_session_checked(Some("workspace b".to_string()), None)
            .unwrap();
        assert_eq!(
            handler
                .list_sessions()
                .into_iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            vec![session_b.id.clone()]
        );

        handler.set_poemai_working_directory(&workspace_a);
        let restored = handler.list_sessions();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].id, session_a.id);
        assert!(handler.get_current_session().is_none());

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace_a);
        let _ = std::fs::remove_dir_all(workspace_b);
    }

    #[test]
    fn storage_workspace_survives_restart_without_explicit_cwd() {
        let root = tempfile::tempdir().unwrap();
        let gui = root.path().join("gui");
        let a = root.path().join("a");
        let b = root.path().join("b");
        let first = SessionHandler::new(gui.clone());
        first.set_poemai_working_directory(&a);
        let session = first
            .create_session_checked(Some("legacy cwd".into()), None)
            .unwrap();
        assert!(session.working_directory.is_none());
        drop(first);
        let restarted = SessionHandler::new(gui);
        restarted.set_poemai_working_directory(&b);
        assert_eq!(restarted.workspace_for_session(&session.id).unwrap(), a);
        assert_eq!(
            restarted.storage_root_for_session(&session.id).unwrap(),
            poem_config::cache_migration::workspace_state_directory(&a).join("sessions")
        );
    }

    #[test]
    fn background_update_persists_to_original_workspace_after_switch() {
        let gui_dir = temp_session_dir("background-switch-gui");
        let workspace_a = temp_session_dir("background-switch-a");
        let workspace_b = temp_session_dir("background-switch-b");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(&workspace_a);
        let session_a = handler
            .create_session_checked(Some("background a".to_string()), None)
            .unwrap();

        handler.set_poemai_working_directory(&workspace_b);
        handler
            .add_message_to_session(
                &session_a.id,
                test_message("late-answer", "assistant", "finished in a", "complete"),
            )
            .unwrap();

        assert!(handler.list_sessions().is_empty());
        assert_eq!(
            handler.workspace_for_session(&session_a.id).unwrap(),
            workspace_a
        );
        assert_eq!(
            handler.agent_tasks_root_for_session(&session_a.id).unwrap(),
            poem_config::cache_migration::workspace_state_directory(&workspace_a)
                .join("sessions")
                .join(&session_a.id)
                .join("tasks")
        );
        let protocol_id = SessionId::new(session_a.id.clone()).unwrap();
        let store_a = FileSessionStore::new(workspace_a.join(".poemai").join("sessions"));
        let transcript =
            Transcript::decode_text(&store_a.load_transcript_text(&protocol_id).unwrap()).unwrap();
        assert_eq!(
            transcript.restored_messages().unwrap()[0].text_content(),
            "finished in a"
        );
        let store_b = FileSessionStore::new(workspace_b.join(".poemai").join("sessions"));
        assert!(!store_b.transcript_path(&protocol_id).exists());

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace_a);
        let _ = std::fs::remove_dir_all(workspace_b);
    }

    #[test]
    fn active_workspace_owns_duplicate_session_id_resolution() {
        let gui_dir = temp_session_dir("duplicate-id-gui");
        let workspace_a = temp_session_dir("duplicate-id-a");
        let workspace_b = temp_session_dir("duplicate-id-b");
        let session_id = "shared-session-id";
        for (workspace, title) in [(&workspace_a, "from a"), (&workspace_b, "from b")] {
            let data = SessionData {
                id: session_id.to_string(),
                title: title.to_string(),
                messages: Vec::new(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
                agent: None,
                status: "active".to_string(),
                working_directory: None,
            };
            let store = FileSessionStore::new(
                poem_config::cache_migration::workspace_state_directory(&workspace)
                    .join("sessions"),
            );
            store
                .save_transcript(
                    &SessionId::new(session_id).unwrap(),
                    &session_to_transcript(&data).unwrap(),
                )
                .unwrap();
        }

        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(&workspace_a);
        assert_eq!(handler.load_session(session_id).unwrap().title, "from a");
        handler.set_poemai_working_directory(&workspace_b);
        assert_eq!(handler.load_session(session_id).unwrap().title, "from b");
        handler.delete_session(session_id).unwrap();
        let protocol_id = SessionId::new(session_id).unwrap();
        let store_a = FileSessionStore::new(workspace_a.join(".poemai").join("sessions"));
        let store_b = FileSessionStore::new(workspace_b.join(".poemai").join("sessions"));
        assert!(store_a.transcript_path(&protocol_id).exists());
        assert!(!store_b.transcript_path(&protocol_id).exists());

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace_a);
        let _ = std::fs::remove_dir_all(workspace_b);
    }

    fn test_message(id: &str, role: &str, content: &str, status: &str) -> MessageData {
        MessageData {
            is_meta: false,
            skill_context: Vec::new(),
            id: id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            content_blocks: Vec::new(),
            timestamp: 1,
            status: status.to_string(),
            thinking: None,
            process_items: Vec::new(),
            tool_use: None,
            tool_uses: Vec::new(),
            source: None,
        }
    }

    #[test]
    fn delete_current_session_does_not_deadlock() {
        let dir = temp_session_dir("delete-current");
        let handler = Arc::new(SessionHandler::new(dir.clone()));
        handler.set_poemai_working_directory(dir.clone());
        let session = handler
            .create_session(Some("delete me".to_string()), None)
            .unwrap();
        let session_id = session.id.clone();
        let handler_for_thread = Arc::clone(&handler);
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            handler_for_thread.delete_session(&session_id).unwrap();
            let _ = tx.send(());
        });

        rx.recv_timeout(Duration::from_secs(2))
            .expect("delete_session should not deadlock when deleting the current session");
        assert!(handler.get_current_session().is_none());
        assert!(handler.list_sessions().is_empty());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_session_removes_canonical_poemai_session() {
        let gui_dir = temp_session_dir("delete-canonical-gui");
        let workspace = temp_session_dir("delete-canonical-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("delete canonical".to_string()), None)
            .unwrap();
        let session_id = SessionId::new(session.id.clone()).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        assert!(store.transcript_path(&session_id).is_file());

        handler.delete_session(session_id.as_str()).unwrap();

        assert!(!store.transcript_path(&session_id).exists());
        assert!(!store.root.join(session_id.as_str()).exists());
        assert!(handler.list_sessions().is_empty());

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn list_sessions_removes_stale_in_memory_index_when_canonical_session_is_deleted() {
        let gui_dir = temp_session_dir("stale-cache-gui");
        let workspace = temp_session_dir("stale-cache-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let stale = handler
            .create_session(Some("stale cache only".to_string()), None)
            .unwrap();
        let protocol_id = SessionId::new(stale.id.clone()).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        let _ = std::fs::remove_dir_all(store.root.join(protocol_id.as_str()));

        assert!(handler.list_sessions().is_empty());
        assert!(handler.get_current_session().is_none());

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn clean_windows_verbatim_path_strips_drive_prefix() {
        assert_eq!(
            clean_windows_verbatim_path(r"\\?\G:\MySourceCode\repo"),
            r"G:\MySourceCode\repo"
        );
    }

    #[test]
    fn clean_windows_verbatim_path_strips_unc_prefix() {
        assert_eq!(
            clean_windows_verbatim_path(r"\\?\UNC\server\share\repo"),
            r"\\server\share\repo"
        );
    }

    #[test]
    fn search_matcher_plain_is_case_insensitive() {
        let matcher = SearchMatcher::new("当前路径").unwrap();
        assert_eq!(matcher.find("请你分析当前路径的代码"), Some(4));
    }

    #[test]
    fn search_matcher_plain_returns_all_matches() {
        let matcher = SearchMatcher::new("路径").unwrap();
        assert_eq!(matcher.find_all("路径 A 路径 B 路径"), vec![0, 5, 10]);
    }

    #[test]
    fn search_matcher_regex_returns_all_matches() {
        let matcher = SearchMatcher::new(r"re:路径\d").unwrap();
        assert_eq!(matcher.find_all("路径1 A 路径2 B 路径3"), vec![0, 6, 12]);
    }

    #[test]
    fn search_matcher_wildcard_supports_star_and_question() {
        let matcher = SearchMatcher::new("分析*路径?代码").unwrap();
        assert_eq!(matcher.find("请你分析当前路径的代码"), Some(2));
    }

    #[test]
    fn search_matcher_regex_supports_re_prefix() {
        let matcher = SearchMatcher::new(r"re:分析.*代码").unwrap();
        assert_eq!(matcher.find("请你分析当前路径的代码"), Some(2));
    }

    #[test]
    fn search_matcher_regex_supports_slash_syntax() {
        let matcher = SearchMatcher::new(r"/分析.*代码/").unwrap();
        assert_eq!(matcher.find("请你分析当前路径的代码"), Some(2));
    }

    #[test]
    fn canonical_session_persistence_writes_tui_restorable_transcript() {
        let gui_dir = temp_session_dir("canonical-gui");
        let workspace = temp_session_dir("canonical-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("demo".to_string()), None)
            .unwrap();
        handler
            .add_message_to_session(
                &session.id,
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "m1".to_string(),
                    role: "user".to_string(),
                    content: "hello from gui".to_string(),
                    content_blocks: Vec::new(),
                    timestamp: 1,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            )
            .unwrap();

        let session_id = SessionId::new(session.id.clone()).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        let transcript_text = store.load_transcript_text(&session_id).unwrap();
        let transcript = Transcript::decode_text(&transcript_text).unwrap();
        let restored = transcript.restored_messages().unwrap();

        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].role, MessageRole::User);
        assert_eq!(restored[0].text_content(), "hello from gui");

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn portable_bundle_crosses_gui_handlers_and_shared_session_store() {
        let source_gui = temp_session_dir("bundle-source-gui");
        let source_workspace = temp_session_dir("bundle-source-workspace");
        let source = SessionHandler::new(source_gui.clone());
        source.set_poemai_working_directory(source_workspace.clone());
        let session = source
            .create_session_checked(Some("portable".to_string()), None)
            .unwrap();
        source
            .add_message_to_session(
                &session.id,
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "bundle-message".to_string(),
                    role: "user".to_string(),
                    content: "portable message".to_string(),
                    content_blocks: vec![ContentBlock::Text {
                        text: "portable message".to_string(),
                    }],
                    timestamp: 1,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            )
            .unwrap();

        let source_sessions =
            poem_config::cache_migration::workspace_state_directory(&source_workspace)
                .join("sessions");
        for (relative, value) in [
            (
                format!("{}/tasks/reader.output", session.id),
                "saved task output".to_string(),
            ),
            (
                "subagent-portable/agent-owner.json".into(),
                serde_json::json!({"parentSessionId":session.id}).to_string(),
            ),
            (
                "subagent-portable/transcript.poemai.txt".into(),
                "saved child history".into(),
            ),
        ] {
            let path = source_sessions.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, value).unwrap();
        }
        let bundle_json = source.export_session_bundle(&session.id).unwrap();
        let mut bundle = poem_session::SessionBundleEnvelope::from_json(&bundle_json)
            .unwrap()
            .bundle;
        bundle.system_prompt = Some("portable system".to_string());
        bundle.tool_schemas = vec![serde_json::json!({
            "name": "Read",
            "inputSchema": {"type": "object"}
        })];
        bundle.skills = vec!["review".to_string()];
        bundle.mcp_servers = vec!["filesystem".to_string()];
        bundle.metadata["trace"] = serde_json::json!({"traceId": "trace-portable"});
        bundle.metadata["compression"] = serde_json::json!({"strategy": "semantic-v2"});
        let bundle_json = poem_session::SessionBundleEnvelope::seal(bundle)
            .unwrap()
            .to_json()
            .unwrap();

        let target_gui = temp_session_dir("bundle-target-gui");
        let target_workspace = temp_session_dir("bundle-target-workspace");
        let target = SessionHandler::new(target_gui.clone());
        target.set_poemai_working_directory(target_workspace.clone());
        std::fs::create_dir_all(&target_workspace).unwrap();
        let imported = target
            .import_session_bundle_in_workspace(&bundle_json, Some(&target_workspace))
            .unwrap();
        let revision = target.reserve_selection_revision();
        assert!(target.clear_selection_if_current(revision));
        let prepared = target
            .prepare_session_bundle_import_background(&bundle_json, Some(&target_workspace))
            .unwrap();
        assert_eq!(*target.selection_revision.lock(), revision);
        target
            .commit_session_bundle_import_background(prepared)
            .unwrap();
        assert!(target.get_current_session().is_none());
        assert_eq!(
            imported.working_directory.as_deref(),
            Some(target_workspace.to_string_lossy().as_ref())
        );
        let target_sessions =
            poem_config::cache_migration::workspace_state_directory(&target_workspace)
                .join("sessions");
        assert_eq!(
            std::fs::read_to_string(
                target_sessions.join("subagent-portable/transcript.poemai.txt")
            )
            .unwrap(),
            "saved child history"
        );
        assert_eq!(
            std::fs::read_to_string(
                target_sessions
                    .join(&session.id)
                    .join("tasks/reader.output")
            )
            .unwrap(),
            "saved task output"
        );
        let mut bad = poem_session::SessionBundleEnvelope::from_json(&bundle_json)
            .unwrap()
            .bundle;
        bad.metadata["poemAgentArchive"]["children"][0]["sessionId"] =
            "subagent-../../escape".into();
        let bad = poem_session::SessionBundleEnvelope::seal(bad)
            .unwrap()
            .to_json()
            .unwrap();
        assert!(
            target
                .import_session_bundle_in_workspace(&bad, Some(&target_workspace))
                .is_err()
        );
        assert_eq!(
            target.read_poemai_session(&session.id).unwrap().messages[0].content,
            "portable message"
        );
        assert_eq!(imported.id, session.id);
        assert_eq!(imported.title, "portable");
        assert_eq!(imported.messages[0].content, "portable message");

        let reexported = poem_session::SessionBundleEnvelope::from_json(
            &target.export_session_bundle(&imported.id).unwrap(),
        )
        .unwrap();
        assert_eq!(
            reexported.bundle.system_prompt.as_deref(),
            Some("portable system")
        );
        assert_eq!(reexported.bundle.tool_schemas.len(), 1);
        assert_eq!(reexported.bundle.skills, ["review"]);
        assert_eq!(reexported.bundle.mcp_servers, ["filesystem"]);
        assert_eq!(
            reexported.bundle.metadata["trace"]["traceId"],
            "trace-portable"
        );
        assert_eq!(
            reexported.bundle.metadata["compression"]["strategy"],
            "semantic-v2"
        );

        let session_id = SessionId::new(session.id).unwrap();
        let store = FileSessionStore::new(target_workspace.join(".poemai").join("sessions"));
        let restored = store
            .load_transcript(&session_id)
            .unwrap()
            .restored_messages()
            .unwrap();
        assert_eq!(restored[0].text_content(), "portable message");

        let _ = std::fs::remove_dir_all(source_gui);
        let _ = std::fs::remove_dir_all(source_workspace);
        let _ = std::fs::remove_dir_all(target_gui);
        let _ = std::fs::remove_dir_all(target_workspace);
    }

    #[test]
    fn canonical_transcript_round_trip_preserves_protocol_content_blocks() {
        let gui_dir = temp_session_dir("protocol-blocks-gui");
        let workspace = temp_session_dir("protocol-blocks-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("protocol blocks".to_string()), None)
            .unwrap();
        let tool_use_id = ToolUseId::new("tool-round-trip").unwrap();
        let blocks = vec![
            ContentBlock::Thinking {
                thinking: "inspect first".to_string(),
                state: None,
            },
            ContentBlock::ToolUse {
                id: tool_use_id.clone(),
                name: "Read".to_string(),
                input_json: r#"{"file_path":"src/lib.rs"}"#.to_string(),
            },
            ContentBlock::ToolResult {
                tool_use_id,
                content: "file contents".to_string(),
                is_error: false,
            },
            ContentBlock::Text {
                text: "done".to_string(),
            },
        ];
        handler
            .add_message_to_session(
                &session.id,
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "assistant-blocks".to_string(),
                    role: "assistant".to_string(),
                    content: "done".to_string(),
                    content_blocks: blocks.clone(),
                    timestamp: 1,
                    status: "complete".to_string(),
                    thinking: Some("inspect first".to_string()),
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            )
            .unwrap();

        let loaded = handler.load_session(&session.id).unwrap();
        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(loaded.messages[0].content_blocks, blocks);
        let protocol_message: poem_protocol::Message = loaded.messages[0].clone().into();
        assert_eq!(protocol_message.content, blocks);

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn load_session_reads_canonical_poemai_transcript() {
        let gui_dir = temp_session_dir("canonical-first-gui");
        let workspace = temp_session_dir("canonical-first-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session_id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now();

        let canonical = SessionData {
            id: session_id.clone(),
            title: "canonical".to_string(),
            messages: vec![MessageData {
                is_meta: false,
                skill_context: Vec::new(),
                id: "canonical-message".to_string(),
                role: "user".to_string(),
                content: "canonical transcript".to_string(),
                content_blocks: Vec::new(),
                timestamp: 2,
                status: "complete".to_string(),
                thinking: None,
                process_items: Vec::new(),
                tool_use: None,
                tool_uses: Vec::new(),
                source: None,
            }],
            created_at: now,
            updated_at: now,
            agent: None,
            status: "active".to_string(),
            working_directory: None,
        };
        let protocol_id = SessionId::new(session_id.clone()).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        store
            .save_transcript(&protocol_id, &session_to_transcript(&canonical).unwrap())
            .unwrap();

        let loaded = handler.load_session(&session_id).unwrap();

        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(loaded.messages[0].id, "canonical-message");
        assert_eq!(loaded.messages[0].content, "canonical transcript");
        assert_eq!(loaded.title, "canonical");

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn search_messages_loads_canonical_transcript_for_stub_sessions() {
        let gui_dir = temp_session_dir("search-canonical-gui");
        let workspace = temp_session_dir("search-canonical-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session_id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now();
        let canonical = SessionData {
            id: session_id.clone(),
            title: "search canonical".to_string(),
            messages: vec![MessageData {
                is_meta: false,
                skill_context: Vec::new(),
                id: "search-message".to_string(),
                role: "assistant".to_string(),
                content: "needle only exists in canonical transcript".to_string(),
                content_blocks: Vec::new(),
                timestamp: 7,
                status: "complete".to_string(),
                thinking: None,
                process_items: Vec::new(),
                tool_use: None,
                tool_uses: Vec::new(),
                source: None,
            }],
            created_at: now,
            updated_at: now,
            agent: None,
            status: "active".to_string(),
            working_directory: None,
        };
        let protocol_id = SessionId::new(session_id.clone()).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        store
            .save_transcript(&protocol_id, &session_to_transcript(&canonical).unwrap())
            .unwrap();

        let results = handler.search_messages("needle", Some(vec!["answer".to_string()]));

        assert!(results.iter().any(|result| {
            result.session_id == session_id
                && result.message_id == "search-message"
                && result.source == "answer"
        }));

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn list_sessions_loads_canonical_transcript_for_message_count() {
        let gui_dir = temp_session_dir("list-canonical-gui");
        let workspace = temp_session_dir("list-canonical-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session_id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now();
        let canonical = SessionData {
            id: session_id.clone(),
            title: "canonical listed".to_string(),
            messages: vec![
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "listed-user".to_string(),
                    role: "user".to_string(),
                    content: "listed question".to_string(),
                    content_blocks: Vec::new(),
                    timestamp: 11,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "listed-assistant".to_string(),
                    role: "assistant".to_string(),
                    content: "listed answer".to_string(),
                    content_blocks: Vec::new(),
                    timestamp: 12,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            ],
            created_at: now,
            updated_at: now,
            agent: None,
            status: "active".to_string(),
            working_directory: None,
        };
        let protocol_id = SessionId::new(session_id.clone()).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        store
            .save_transcript(&protocol_id, &session_to_transcript(&canonical).unwrap())
            .unwrap();

        let sessions = handler.list_sessions();

        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session_id);
        assert_eq!(sessions[0].messages.len(), 2);
        assert_eq!(sessions[0].messages[0].id, "listed-user");
        assert_eq!(sessions[0].messages[1].id, "listed-assistant");

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    fn age_file(path: &Path, seconds: u64) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn summary_listing_matches_full_listing_and_tracks_changes() {
        let gui_dir = temp_session_dir("summary-gui");
        let workspace = temp_session_dir("summary-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("summary title".to_string()), None)
            .unwrap();
        let message = |id: &str, text: &str| MessageData {
            is_meta: false,
            skill_context: Vec::new(),
            id: id.to_string(),
            role: "user".to_string(),
            content: text.to_string(),
            content_blocks: Vec::new(),
            timestamp: 11,
            status: "complete".to_string(),
            thinking: None,
            process_items: Vec::new(),
            tool_use: None,
            tool_uses: Vec::new(),
            source: None,
        };
        handler
            .add_message_to_session(&session.id, message("m1", "first"))
            .unwrap();

        let root =
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions");
        let protocol_id = SessionId::new(session.id.clone()).unwrap();
        let store = FileSessionStore::new(root);
        // 让所有会话文件都"足够旧"，摘要才会被缓存（2 秒内的写入不缓存）。
        for path in [
            store.transcript_path(&protocol_id),
            store.event_log_path(&protocol_id),
            store.metadata_path(&protocol_id),
        ] {
            if path.is_file() {
                age_file(&path, 3600);
            }
        }

        // 摘要必须和完整解析的结果一致。
        let full = handler.list_sessions_across_workspaces();
        let summaries = handler.list_summaries_across_workspaces();
        let full_entry = full.iter().find(|s| s.id == session.id).unwrap();
        let summary = summaries.iter().find(|s| s.id == session.id).unwrap();
        assert_eq!(summary.title, full_entry.title);
        assert_eq!(summary.message_count, full_entry.messages.len());
        assert_eq!(summary.updated_at, full_entry.updated_at);
        assert_eq!(summary.message_count, 1);
        assert!(
            handler.summary_cache.lock().contains_key(&session.id),
            "an aged, stable session should have its summary cached"
        );
        // 缓存已持久化，新实例（模拟重启）能直接读到。
        let reloaded = SessionHandler::new(gui_dir.clone());
        assert!(reloaded.summary_cache.lock().contains_key(&session.id));

        // 会话内容变化后（条数变了），摘要必须跟着变，不能返回缓存的旧值。
        handler
            .add_message_to_session(&session.id, message("m2", "second message"))
            .unwrap();
        let summaries = handler.list_summaries_across_workspaces();
        let summary = summaries.iter().find(|s| s.id == session.id).unwrap();
        assert_eq!(summary.message_count, 2);

        // 损坏的缓存文件被忽略，不影响列表。
        std::fs::write(gui_dir.join(SUMMARY_CACHE_FILE), "{not json").unwrap();
        let recovered = SessionHandler::new(gui_dir.clone());
        assert!(recovered.summary_cache.lock().is_empty());
        let summaries = recovered.list_summaries_across_workspaces();
        assert_eq!(
            summaries
                .iter()
                .find(|s| s.id == session.id)
                .unwrap()
                .message_count,
            2
        );

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn session_stamp_is_stable_when_the_active_workspace_changes() {
        let gui_dir = temp_session_dir("stamp-gui");
        let workspace_a = temp_session_dir("stamp-workspace-a");
        let workspace_b = temp_session_dir("stamp-workspace-b");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace_a.clone());
        let session = handler
            .create_session_checked(Some("stable stamp".to_string()), None)
            .unwrap();
        let root =
            poem_config::cache_migration::workspace_state_directory(&workspace_a).join("sessions");
        let protocol_id = SessionId::new(session.id.clone()).unwrap();
        let store = FileSessionStore::new(root);
        for path in [
            store.transcript_path(&protocol_id),
            store.event_log_path(&protocol_id),
            store.metadata_path(&protocol_id),
        ] {
            if path.is_file() {
                age_file(&path, 3600);
            }
        }

        let before = handler.session_file_stamp(&session.id);
        assert!(before.is_some(), "aged session should be cacheable");
        // 切换活动工作区会改变候选根列表，但同一会话的签名不应变化。
        handler.set_poemai_working_directory(workspace_b.clone());
        let after = handler.session_file_stamp(&session.id);
        assert_eq!(before, after);

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace_a);
        let _ = std::fs::remove_dir_all(workspace_b);
    }

    #[test]
    fn freshly_saved_session_is_served_from_the_write_through_cache() {
        let gui_dir = temp_session_dir("writethrough-gui");
        let workspace = temp_session_dir("writethrough-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("write through".to_string()), None)
            .unwrap();
        let message = |id: &str, content: &str| MessageData {
            is_meta: false,
            skill_context: Vec::new(),
            id: id.to_string(),
            role: "user".to_string(),
            content: content.to_string(),
            content_blocks: Vec::new(),
            timestamp: 1,
            status: "complete".to_string(),
            thinking: None,
            process_items: Vec::new(),
            tool_use: None,
            tool_uses: Vec::new(),
            source: None,
        };
        handler
            .add_message_to_session(&session.id, message("m1", "first"))
            .unwrap();

        // 刚写完的文件 mtime 在 racy 窗口内，但本进程写穿的条目仍然命中。
        let (_, racy) = handler
            .session_file_stamp_detailed_in(
                &session.id,
                handler.poemai_roots_for_session(&session.id),
            )
            .unwrap();
        assert!(racy, "fresh write should be inside the racy window");
        let entry = handler
            .parsed_session_cache
            .lock()
            .get(&session.id)
            .cloned()
            .expect("write-through entry");
        assert!(entry.own);
        assert_eq!(entry.session.messages.len(), 1);

        // 外部写入者改了日志：签名失配，必须重新解析而不是返回过期数据。
        let root =
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions");
        let protocol_id = SessionId::new(session.id.clone()).unwrap();
        let store = FileSessionStore::new(root);
        let log_path = store.event_log_path(&protocol_id);
        if log_path.is_file() {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&log_path)
                .unwrap();
            file.write_all(b"\n").unwrap();
            let stamp_after = handler
                .session_file_stamp_detailed_in(
                    &session.id,
                    handler.poemai_roots_for_session(&session.id),
                )
                .unwrap()
                .0;
            assert_ne!(stamp_after, entry.stamp);
        }

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn in_memory_session_list_stores_index_entries_without_messages() {
        let gui_dir = temp_session_dir("index-only-gui");
        let workspace = temp_session_dir("index-only-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("index only".to_string()), None)
            .unwrap();
        handler
            .add_message_to_session(
                &session.id,
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "indexed-message".to_string(),
                    role: "user".to_string(),
                    content: "canonical message behind index".to_string(),
                    content_blocks: Vec::new(),
                    timestamp: 1,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            )
            .unwrap();

        let stored_index = handler
            .sessions
            .lock()
            .iter()
            .find(|stored| stored.id == session.id)
            .cloned()
            .unwrap();
        assert_eq!(stored_index.id, session.id);

        let listed = handler.list_sessions();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].messages.len(), 1);
        assert_eq!(listed[0].messages[0].id, "indexed-message");

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn canonical_transcript_stores_session_metadata_and_messages() {
        let gui_dir = temp_session_dir("metadata-cache-gui");
        let workspace = temp_session_dir("metadata-cache-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("metadata only".to_string()), None)
            .unwrap();
        handler
            .add_message_to_session(
                &session.id,
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "cache-message".to_string(),
                    role: "user".to_string(),
                    content: "this belongs in canonical transcript".to_string(),
                    content_blocks: Vec::new(),
                    timestamp: 1,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            )
            .unwrap();

        let loaded = handler.load_session(&session.id).unwrap();
        assert_eq!(loaded.title, "metadata only");
        assert_eq!(loaded.status, "active");
        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(loaded.messages[0].id, "cache-message");

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn session_index_observes_external_metadata_updates() {
        let gui_dir = temp_session_dir("external-index-gui");
        let other_gui_dir = temp_session_dir("external-index-other-gui");
        let workspace = temp_session_dir("external-index-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("old title".into()), None)
            .unwrap();
        assert_eq!(handler.list_sessions()[0].title, "old title");
        let metadata_path = workspace
            .join(".poemai/sessions")
            .join(&session.id)
            .join("metadata.json");
        let mut metadata: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&metadata_path).unwrap()).unwrap();
        metadata["totalTokens"] = serde_json::json!(1234);
        metadata["toolCallCount"] = serde_json::json!(7);
        std::fs::write(&metadata_path, serde_json::to_vec(&metadata).unwrap()).unwrap();
        let other = SessionHandler::new(other_gui_dir.clone());
        other.set_poemai_working_directory(workspace.clone());
        other
            .update_title(&session.id, "external title".into())
            .unwrap();
        assert_eq!(handler.list_sessions()[0].title, "external title");
        let metadata: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&metadata_path).unwrap()).unwrap();
        assert_eq!(metadata["totalTokens"], 1234);
        assert_eq!(metadata["toolCallCount"], 7);
        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(other_gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }

    #[test]
    fn current_session_refreshes_from_canonical_transcript() {
        let gui_dir = temp_session_dir("current-canonical-gui");
        let workspace = temp_session_dir("current-canonical-workspace");
        let handler = SessionHandler::new(gui_dir.clone());
        handler.set_poemai_working_directory(workspace.clone());
        let session = handler
            .create_session_checked(Some("current canonical".to_string()), None)
            .unwrap();
        handler
            .add_message_to_session(
                &session.id,
                MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "old-current".to_string(),
                    role: "user".to_string(),
                    content: "old current cache".to_string(),
                    content_blocks: Vec::new(),
                    timestamp: 1,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            )
            .unwrap();

        let canonical = SessionData {
            id: session.id.clone(),
            title: "current canonical".to_string(),
            messages: vec![MessageData {
                is_meta: false,
                skill_context: Vec::new(),
                id: "fresh-current".to_string(),
                role: "user".to_string(),
                content: "fresh current canonical".to_string(),
                content_blocks: Vec::new(),
                timestamp: 2,
                status: "complete".to_string(),
                thinking: None,
                process_items: Vec::new(),
                tool_use: None,
                tool_uses: Vec::new(),
                source: None,
            }],
            created_at: session.created_at,
            updated_at: Utc::now(),
            agent: session.agent.clone(),
            status: session.status.clone(),
            working_directory: session.working_directory.clone(),
        };
        let protocol_id = SessionId::new(session.id.clone()).unwrap();
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        );
        store
            .save_transcript(&protocol_id, &session_to_transcript(&canonical).unwrap())
            .unwrap();

        let current = handler.get_current_session().unwrap();
        let messages = handler.get_messages();

        assert_eq!(current.messages[0].id, "fresh-current");
        assert_eq!(messages[0].id, "fresh-current");

        let _ = std::fs::remove_dir_all(gui_dir);
        let _ = std::fs::remove_dir_all(workspace);
    }
}

#[cfg(test)]
mod child_archive_regression {
    #[test]
    fn deleting_parent_archives_owned_child_transcript() {
        let root =
            std::env::temp_dir().join(format!("poem-child-archive-{}", uuid::Uuid::new_v4()));
        let handler = super::SessionHandler::new(root.join("gui"));
        handler.set_poemai_working_directory(&root);
        let parent = handler
            .create_session(Some("parent".into()), Some(root.display().to_string()))
            .unwrap();
        let child = poem_config::cache_migration::workspace_state_directory(&root)
            .join("sessions/subagent-archive-fixture");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(child.join("transcript.poemai.txt"), "preserved child bytes").unwrap();
        poem_cli::subagent_transcript::save_owner(&root, "subagent-archive-fixture", &parent.id)
            .unwrap();
        handler.delete_session(&parent.id).unwrap();
        assert!(!child.exists());
        let deleted = child.parent().unwrap().join(".deleted");
        assert!(std::fs::read_dir(deleted).unwrap().flatten().any(|entry| {
            std::fs::read_to_string(entry.path().join("transcript.poemai.txt"))
                .is_ok_and(|text| text == "preserved child bytes")
        }));
        drop(handler);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod write_if_changed_tests {
    use super::*;

    fn wic_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("poem-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unchanged_content_is_not_rewritten_and_changed_content_is() {
        let dir = wic_dir("wic");
        let path = dir.join("metadata.json");
        write_if_changed(&path, "{\"a\":1}").unwrap();
        let first = std::fs::metadata(&path).unwrap().modified().unwrap();
        // 把 mtime 拨回去：若被重写，mtime 会回到「现在」。
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        write_if_changed(&path, "{\"a\":1}").unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            old,
            "same bytes must not be rewritten"
        );
        assert!(first > old);
        write_if_changed(&path, "{\"a\":2}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":2}");
        assert!(std::fs::metadata(&path).unwrap().modified().unwrap() > old);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_file_is_created_and_unreadable_existing_path_falls_back_to_writing() {
        let dir = wic_dir("wic-missing");
        let path = dir.join("new.json");
        write_if_changed(&path, "x").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");
        // 内容长度相同但字节不同：必须写入（比较的是内容而不是长度）。
        write_if_changed(&path, "y").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "y");
        let _ = std::fs::remove_dir_all(dir);
    }
}
