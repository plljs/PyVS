//! GUI 运行环境

use crate::session::SessionHandler;
use parking_lot::Mutex;
use poem_api::ApiCancellationToken;
use poem_cli::CliContext;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonically increasing generation for persisted permission/runtime settings.
/// Session-scoped grants are valid only for the generation in which they were
/// created; persistence changes advance this value and invalidate stale grants.
static PERMISSION_CONFIG_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Return the current persisted permission configuration generation.
pub fn permission_config_epoch() -> u64 {
    PERMISSION_CONFIG_EPOCH.load(Ordering::Acquire)
}

/// Invalidate session-scoped permission grants after a persisted config change.
pub fn bump_permission_config_epoch() -> u64 {
    PERMISSION_CONFIG_EPOCH
        .fetch_add(1, Ordering::AcqRel)
        .saturating_add(1)
}

/// 会话内对某个目录的临时授权。只读与写入分开记：读授权不会放行写。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPathGrant {
    directory: String,
    class: OperationClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperationClass {
    Read,
    /// 写入、读写、执行都按“会改动或运行东西”处理，授权更严。
    Mutating,
}

fn operation_class(operation: &str) -> OperationClass {
    if operation.trim().eq_ignore_ascii_case("read") {
        OperationClass::Read
    } else {
        OperationClass::Mutating
    }
}

/// 规范化为用 `/` 分隔、Windows 下忽略大小写的路径；含 `..` 的路径不做会话授权（避免绕过目录范围）。
fn normalize_grant_path(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let unified = trimmed.replace('\\', "/");
    if unified.split('/').any(|part| part == "..") {
        return None;
    }
    let unified = unified.trim_end_matches('/').to_string();
    Some(if cfg!(windows) {
        unified.to_ascii_lowercase()
    } else {
        unified
    })
}

/// 授权的目录：路径的父目录；根目录或没有父目录的路径只授权它自己。
fn grant_directory(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() && !parent.ends_with(':') => parent.to_string(),
        _ => path.to_string(),
    }
}

impl SandboxPathGrant {
    fn covers(&self, path: &str, class: OperationClass) -> bool {
        // 读授权只覆盖读；写授权覆盖读和写。
        let class_ok = self.class == OperationClass::Mutating || class == OperationClass::Read;
        class_ok
            && (path == self.directory
                || path
                    .strip_prefix(self.directory.as_str())
                    .is_some_and(|rest| rest.starts_with('/')))
    }
}

/// 会话级权限档位覆盖：只存在于进程内存，不落盘，应用重启后失效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPermissionOverride {
    /// 内置档位（`ask_external` / `risk_only` / `full_access`），真正决定行为。
    pub level: String,
    /// 界面选中的预设 id（可能是自定义别名），仅用于显示。
    pub preset_id: String,
}

static SESSION_PERMISSION_OVERRIDES: once_cell::sync::Lazy<
    parking_lot::RwLock<HashMap<String, SessionPermissionOverride>>,
> = once_cell::sync::Lazy::new(|| parking_lot::RwLock::new(HashMap::new()));

static SESSION_PERMISSION_OVERRIDE_REVISION: AtomicU64 = AtomicU64::new(0);

/// 会话级覆盖每变化一次就递增，供挂起的权限请求感知并重新判定。
pub fn session_permission_override_revision() -> u64 {
    SESSION_PERMISSION_OVERRIDE_REVISION.load(Ordering::Acquire)
}

/// 设置（`Some`）或清除（`None`）某个会话的档位覆盖。拒绝规则与 dontAsk 仍然优先于它。
pub fn set_session_permission_override(session_id: &str, value: Option<SessionPermissionOverride>) {
    SESSION_PERMISSION_OVERRIDE_REVISION.fetch_add(1, Ordering::AcqRel);
    let mut map = SESSION_PERMISSION_OVERRIDES.write();
    match value {
        Some(value) => {
            map.insert(session_id.to_string(), value);
        }
        None => {
            map.remove(session_id);
        }
    }
}

/// 读取某个会话的档位覆盖。
pub fn session_permission_override(session_id: &str) -> Option<SessionPermissionOverride> {
    SESSION_PERMISSION_OVERRIDES.read().get(session_id).cloned()
}

/// 当前正在运行的查询上下文。
#[derive(Debug, Clone)]
pub struct ActiveQueryContext {
    pub session_id: String,
    pub assistant_message_id: String,
}

/// GUI 运行环境
pub struct GuiRuntime {
    /// 当前 GUI 工作区。共享 CLI/TUI 配置仍为权威来源。
    working_directory: Arc<Mutex<PathBuf>>,
    /// 会话处理器
    pub session_handler: Arc<SessionHandler>,
    /// 数据目录
    pub data_dir: PathBuf,
    /// 是否正在查询
    pub is_querying: Arc<Mutex<bool>>,
    /// 取消令牌
    pub cancel_token: Arc<Mutex<Option<ApiCancellationToken>>>,
    /// 当前正在运行的查询上下文。
    pub active_query: Arc<Mutex<Option<ActiveQueryContext>>>,
    query_id: Arc<AtomicU64>,
    active_query_id: Arc<Mutex<Option<u64>>>,
    /// GUI 进程内所有查询、手动 Agent 和任务视图共享的会话级 Agent 状态。
    pub session_agent_state: poem_cli::session_agent_state::SessionAgentStateRegistry,
    /// Settings and queries share controllers only within the same workspace.
    mcp_runtimes: Arc<poem_cli::mcp_workspace_registry::WorkspaceMcpRegistry>,
    /// GUI 与 TUI 共用语义的 IDE MCP server manager。
    pub ide_mcp_server_manager: Arc<std::sync::Mutex<poem_mcp::McpServerManager>>,
    /// 已由服务端验证并打开的 permission request -> IDE tab 绑定。
    pub ide_diff_tabs: Arc<Mutex<HashMap<String, String>>>,
    /// 按 GUI session 隔离的运行态 allow 规则；只在当前进程会话内生效，不写入设置。
    pub permission_session_allow_rules:
        Arc<std::sync::Mutex<HashMap<String, Vec<poem_permission::PermissionRuleValue>>>>,
    /// 按 GUI 会话保存的沙箱网络临时授权。该缓存不写入磁盘，
    /// 但与普通权限会话授权共享同一配置指纹失效周期。
    pub sandbox_session_allow_hosts: Arc<std::sync::Mutex<HashMap<String, Vec<String>>>>,
    /// 按 GUI 会话保存的沙箱**文件路径**临时授权（目录前缀 + 操作类别）。同样不写磁盘，
    /// 与其它会话授权共享配置指纹失效周期。
    pub sandbox_session_allow_paths: Arc<std::sync::Mutex<HashMap<String, Vec<SandboxPathGrant>>>>,
    permission_session_epoch: AtomicU64,
    /// Last shared permission-source fingerprint observed by this GUI
    /// runtime. It is intentionally process-wide: when a new query/resolver
    /// notices an external settings edit, all session grants are revoked,
    /// including grants belonging to other GUI sessions.
    permission_session_fingerprint: std::sync::Mutex<Option<u64>>,
    /// 每会话 CLI 运行时状态，由 GUI 查询和宿主斜杠命令共享。
    ///
    /// GUI 查询在每轮前重新加载持久配置，但仅会话状态（如计划模式、
    /// 额外工作目录和提示词/MCP 缓存）必须跨轮次存活，与 TUI 中一样。
    pub cli_contexts: Arc<Mutex<HashMap<String, Arc<Mutex<CliContext>>>>>,
    memory_workers: Mutex<
        HashMap<
            String,
            (
                String,
                poem_cli::memos_scheduler_runtime::DurableSchedulerWorker,
            ),
        >,
    >,
    memory_workers_stopped: std::sync::atomic::AtomicBool,
    memory_expiry_worker: Mutex<
        Option<(
            Arc<std::sync::atomic::AtomicBool>,
            std::thread::JoinHandle<()>,
        )>,
    >,
}

impl GuiRuntime {
    /// 创建运行环境
    pub fn new(working_dir: Option<String>) -> Self {
        // 使用用户数据目录
        let data_dir = poem_config::cache_migration::gui_state_directory();

        // 确保目录存在
        if !data_dir.exists() {
            std::fs::create_dir_all(&data_dir).ok();
        }

        let sessions_dir = data_dir.join("sessions");
        // 会话根注册表存储在 GUI 会话存储旁边。
        // 在 SessionHandler 首次记录工作区之前创建此目录；
        // 否则第一个根映射将在重启时丢失。
        let _ = std::fs::create_dir_all(&sessions_dir);
        let working_directory = working_dir
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));

        if let Err(error) =
            poem_config::cache_migration::ensure_runtime_directories(&working_directory)
        {
            tracing::warn!(%error, "failed to initialize one or more runtime directories");
        }

        let session_handler = Arc::new(SessionHandler::new(sessions_dir));
        session_handler.set_poemai_working_directory(&working_directory);
        // `cleanupPeriodDays`：启动时在后台清理超过保留期的会话（可恢复，见 `spawn_retention_sweep`）。
        // 配置加载要读盘解析，不能放在窗口显示之前的同步启动路径上，所以连同清理一起放进后台线程。
        {
            let handler = session_handler.clone();
            let cwd = working_directory.clone();
            let _ = std::thread::Builder::new()
                .name("gui-retention-config".to_string())
                .spawn(move || {
                    let retention_days = poem_config::load_runtime_config(
                        &cwd,
                        None,
                        crate::query::cli_env_config_from_process(),
                        poem_config::ConfigOverrides::default(),
                    )
                    .ok()
                    .and_then(|resolved| resolved.project.cleanup_period_days);
                    handler.spawn_retention_sweep(retention_days);
                });
        }

        Self {
            working_directory: Arc::new(Mutex::new(working_directory)),
            session_handler,
            data_dir,
            is_querying: Arc::new(Mutex::new(false)),
            cancel_token: Arc::new(Mutex::new(None)),
            active_query: Arc::new(Mutex::new(None)),
            query_id: Arc::new(AtomicU64::new(0)),
            active_query_id: Arc::new(Mutex::new(None)),
            session_agent_state: poem_cli::session_agent_state::SessionAgentStateRegistry::default(
            ),
            mcp_runtimes: Default::default(),
            ide_mcp_server_manager: Arc::new(std::sync::Mutex::new(
                poem_mcp::McpServerManager::new(),
            )),
            ide_diff_tabs: Arc::new(Mutex::new(HashMap::new())),
            permission_session_allow_rules: Arc::new(std::sync::Mutex::new(HashMap::new())),
            sandbox_session_allow_hosts: Arc::new(std::sync::Mutex::new(HashMap::new())),
            sandbox_session_allow_paths: Arc::new(std::sync::Mutex::new(HashMap::new())),
            permission_session_epoch: AtomicU64::new(permission_config_epoch()),
            permission_session_fingerprint: std::sync::Mutex::new(None),
            cli_contexts: Arc::new(Mutex::new(HashMap::new())),
            memory_workers: Mutex::new(HashMap::new()),
            memory_workers_stopped: std::sync::atomic::AtomicBool::new(false),
            memory_expiry_worker: Mutex::new(None),
        }
    }

    /// 初始化
    pub fn init(&self) {
        tracing::info!(data_dir = %self.data_dir.display(), "GUI runtime initialized");
        if let Err(error) = self.mcp_runtimes.start_source_monitor() {
            tracing::error!(%error, "MCP source monitor unavailable");
        }
        self.start_memory_expiry_worker();
    }

    /// Periodically reap expired SQLite memories across GUI workspaces. The worker
    /// is process-wide and uses the same per-workspace database path as MemOS.
    fn start_memory_expiry_worker(&self) {
        let mut slot = self.memory_expiry_worker.lock();
        if slot.is_some() {
            return;
        }
        self.memory_workers_stopped.store(false, Ordering::Release);
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_stopped = stopped.clone();
        let session_handler = self.session_handler.clone();
        if let Ok(handle) = std::thread::Builder::new()
            .name("memos-expiry".into())
            .spawn(move || {
                // 首次扫描延后：启动时前端正在加载会话列表，这里再全量扫一遍会话并为每个工作区
                // 各建一个运行时，只会和界面抢磁盘。过期清理不要求立即完成。
                for _ in 0..30 {
                    if thread_stopped.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                while !thread_stopped.load(Ordering::Acquire) {
                    // 只用到工作目录，摘要足够；完整列表会解析每个会话的全部消息。
                    let sessions = session_handler.list_summaries_across_workspaces();
                    let mut roots = sessions
                        .into_iter()
                        .filter_map(|session| session.working_directory.map(PathBuf::from))
                        .map(|workspace| {
                            poem_config::cache_migration::workspace_state_directory(&workspace)
                                .join("sessions")
                        })
                        .collect::<std::collections::BTreeSet<_>>();
                    // Session enumeration skips workspaces whose transcript is
                    // temporarily unavailable. Keep registered roots in the TTL
                    // sweep so expiration still runs after session deletion/close.
                    for workspace in poem_session::root_registry::roots() {
                        roots.insert(workspace);
                    }
                    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                    roots.insert(
                        poem_config::cache_migration::workspace_state_directory(&cwd)
                            .join("sessions"),
                    );
                    for root in roots {
                        if thread_stopped.load(Ordering::Acquire) {
                            break;
                        }
                        let db = root
                            .parent()
                            .map(|workspace_state| workspace_state.join("memory.sqlite"));
                        let Some(db) = db else { continue };
                        if !db.is_file() {
                            continue;
                        }
                        let Ok(async_runtime) = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        else {
                            continue;
                        };
                        let result = async_runtime.block_on(async move {
                            use poem_db::MemoryStore as _;
                            let store = poem_db::sqlite_async::SqliteMemoryStore::new(db).await?;
                            let deleted = store.clear_expired().await;
                            deleted
                        });
                        if let Err(error) = result {
                            tracing::debug!(%error, "memory expiration sweep deferred");
                        }
                    }
                    for _ in 0..60 {
                        if thread_stopped.load(Ordering::Acquire) {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_secs(1));
                    }
                }
            })
        {
            *slot = Some((stopped, handle));
        }
    }

    /// 更新当前 GUI 工作区。
    pub fn set_working_directory(&self, working_directory: impl Into<PathBuf>) {
        let working_directory = working_directory.into();
        self.session_handler
            .set_poemai_working_directory(&working_directory);
        *self.working_directory.lock() = working_directory;
    }

    /// 返回当前 GUI 工作区。
    pub fn working_directory(&self) -> PathBuf {
        self.working_directory.lock().clone()
    }

    pub fn mcp_runtime_for_context(
        &self,
        context: &CliContext,
    ) -> Result<poem_cli::mcp_workspace_registry::WorkspaceMcpOwner, String> {
        self.mcp_runtimes.for_context(context)
    }

    pub fn shutdown_mcp_runtimes(&self) {
        self.mcp_runtimes.shutdown();
    }

    pub fn revalidate_mcp_sources(&self) -> usize {
        self.mcp_runtimes.revalidate_sources()
    }

    /// 开始查询
    pub fn start_query(&self) -> ApiCancellationToken {
        self.try_start_query()
            .map(|lease| lease.token)
            .unwrap_or_else(ApiCancellationToken::new)
    }

    /// 原子地保留单个 GUI 查询槽位。旧的先检查后设置序列
    /// 允许两个命令同时通过检查。
    pub fn try_start_query(&self) -> Option<QueryLease> {
        let mut active_query_id = self.active_query_id.lock();
        let mut querying = self.is_querying.lock();
        if *querying {
            return None;
        }
        let id = self
            .query_id
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let token = ApiCancellationToken::new();
        *self.cancel_token.lock() = Some(token.clone());
        *active_query_id = Some(id);
        *querying = true;
        Some(QueryLease { id, token })
    }

    /// 更新当前查询上下文。
    pub fn set_active_query_context(&self, session_id: String, assistant_message_id: String) {
        *self.active_query.lock() = Some(ActiveQueryContext {
            session_id,
            assistant_message_id,
        });
    }

    /// 结束查询
    pub fn end_query(&self) {
        *self.active_query_id.lock() = None;
        *self.is_querying.lock() = false;
        *self.cancel_token.lock() = None;
        *self.active_query.lock() = None;
    }

    /// 仅释放拥有槽位的租约。旧请求的延迟完成
    /// 绝不能清除新请求的状态。
    pub fn end_query_if(&self, query_id: u64) -> bool {
        let mut active = self.active_query_id.lock();
        if *active != Some(query_id) {
            return false;
        }
        *active = None;
        *self.is_querying.lock() = false;
        *self.cancel_token.lock() = None;
        *self.active_query.lock() = None;
        true
    }

    /// 取消当前查询但保留其 token/上下文，直到工作器
    /// 报告终止事件并调用 `end_query`。
    pub fn cancel_query(&self) -> bool {
        if *self.is_querying.lock() {
            if let Some(token) = self.cancel_token.lock().as_ref() {
                token.cancel();
            }
            true
        } else {
            false
        }
    }

    /// Session controls must never cancel a query belonging to another panel.
    pub fn cancel_query_for_session(&self, session_id: &str) -> bool {
        let _lease = self.active_query_id.lock();
        let active = self.active_query.lock();
        if !active
            .as_ref()
            .is_some_and(|query| query.session_id == session_id)
        {
            return false;
        }
        if let Some(token) = self.cancel_token.lock().as_ref() {
            token.cancel();
            true
        } else {
            false
        }
    }

    /// 是否正在查询
    pub fn is_querying(&self) -> bool {
        *self.is_querying.lock()
    }

    /// 获取当前取消令牌
    pub fn current_cancellation_token(&self) -> Option<ApiCancellationToken> {
        self.cancel_token.lock().clone()
    }

    /// Drop process-local session grants when persisted permission settings
    /// advance. Called at every query/context refresh before installing a
    /// permission resolver.
    pub fn refresh_permission_session_rules(&self) {
        let current = permission_config_epoch();
        let previous = self
            .permission_session_epoch
            .swap(current, Ordering::AcqRel);
        if previous != current {
            self.permission_session_allow_rules
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
            self.sandbox_session_allow_hosts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
            self.sandbox_session_allow_paths
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
        }
    }

    /// Refresh the process-wide permission fingerprint before installing a
    /// resolver. A resolver created after an external TUI/CLI edit must not
    /// inherit stale grants that were created by an older resolver.
    pub fn refresh_permission_session_rules_for_config(
        &self,
        workspace_root: &std::path::Path,
        overrides: &poem_config::ConfigOverrides,
    ) {
        self.refresh_permission_session_rules();
        let fingerprint = poem_config::permission_config_fingerprint(workspace_root, overrides);
        let mut stored = self
            .permission_session_fingerprint
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *stored != Some(fingerprint) {
            self.permission_session_allow_rules
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
            self.sandbox_session_allow_hosts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
            self.sandbox_session_allow_paths
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
        }
        *stored = Some(fingerprint);
    }

    /// Return whether a GUI session has a live, process-local grant for a
    /// normalized sandbox host.
    pub fn sandbox_session_host_allowed(&self, session_id: &str, host: &str) -> bool {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() {
            return false;
        }
        self.sandbox_session_allow_hosts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(session_id)
            .is_some_and(|hosts| hosts.iter().any(|allowed| allowed == &host))
    }

    /// Record a process-local sandbox host grant for one GUI session.
    pub fn remember_sandbox_session_host(&self, session_id: &str, host: &str) {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() {
            return;
        }
        let mut grants = self
            .sandbox_session_allow_hosts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let hosts = grants.entry(session_id.to_string()).or_default();
        if !hosts.iter().any(|allowed| allowed == &host) {
            hosts.push(host);
        }
    }

    /// 当前会话是否已经授权过覆盖该路径与操作的目录。
    pub fn sandbox_session_path_allowed(
        &self,
        session_id: &str,
        path: &str,
        operation: &str,
    ) -> bool {
        let Some(path) = normalize_grant_path(path) else {
            return false;
        };
        let class = operation_class(operation);
        self.sandbox_session_allow_paths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(session_id)
            .is_some_and(|grants| grants.iter().any(|grant| grant.covers(&path, class)))
    }

    /// 记录一次会话级的路径授权：授权该文件所在的目录（目录本身被访问时就是它自己）。
    pub fn remember_sandbox_session_path(&self, session_id: &str, path: &str, operation: &str) {
        let Some(path) = normalize_grant_path(path) else {
            return;
        };
        let directory = grant_directory(&path);
        let grant = SandboxPathGrant {
            directory,
            class: operation_class(operation),
        };
        let mut grants = self
            .sandbox_session_allow_paths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let list = grants.entry(session_id.to_string()).or_default();
        if !list.contains(&grant) {
            list.push(grant);
        }
    }

    /// 获取当前查询上下文。
    pub fn active_query_context(&self) -> Option<ActiveQueryContext> {
        self.active_query.lock().clone()
    }

    /// 返回 GUI 会话的活跃 CLI 上下文，刷新磁盘支持的配置
    /// 同时保留会话范围的运行时状态。
    pub fn cli_context_for_session(
        &self,
        session_id: &str,
        mut fresh: CliContext,
    ) -> Result<Arc<Mutex<CliContext>>, String> {
        fresh.mcp_runtime = self.mcp_runtime_for_context(&fresh)?;
        let mut contexts = self.cli_contexts.lock();
        let Some(shared) = contexts.get(session_id).cloned() else {
            fresh
                .config
                .insert("currentSessionId".to_string(), session_id.to_string());
            let shared = Arc::new(Mutex::new(fresh));
            contexts.insert(session_id.to_string(), shared.clone());
            drop(contexts);
            self.refresh_memory_worker(session_id, &shared);
            return Ok(shared);
        };

        {
            let existing = shared.lock();
            fresh.additional_working_dirs = existing.additional_working_dirs.clone();
            fresh.additional_read_dirs = existing.additional_read_dirs.clone();
            fresh.tool_read_file_state = existing.tool_read_file_state.clone();
            fresh.plan_slug_cache = existing.plan_slug_cache.clone();
            fresh.skill_listing_state = existing.skill_listing_state.clone();
            fresh.mcp_instructions_state = existing.mcp_instructions_state.clone();
            fresh.system_prompt_section_cache = existing.system_prompt_section_cache.clone();
            fresh.channel_runtime = existing.channel_runtime.clone();
            fresh.lsp_server_manager = existing.lsp_server_manager.clone();
            fresh.session_agent_state = existing.session_agent_state.clone();
            fresh.session_pending_plan_runtimes = existing.session_pending_plan_runtimes.clone();
            fresh.is_brief_only = existing.is_brief_only;
            fresh.brief_meta_messages = existing.brief_meta_messages.clone();

            poem_cli::plan::refresh_session_permission_mode(&existing, &mut fresh);
        }
        fresh
            .config
            .insert("currentSessionId".to_string(), session_id.to_string());
        *shared.lock() = fresh;
        drop(contexts);
        self.refresh_memory_worker(session_id, &shared);
        Ok(shared)
    }

    fn refresh_memory_worker(&self, session_id: &str, shared: &Arc<Mutex<CliContext>>) {
        if self.memory_workers_stopped.load(Ordering::Acquire) {
            return;
        }
        let Ok(session) = poem_protocol::SessionId::new(session_id) else {
            return;
        };
        let Some(snapshot) = shared.try_lock().map(|guard| guard.clone()) else {
            return;
        };
        let context = match poem_cli::memos_scheduler_runtime::reload_scheduler_context(snapshot) {
            Ok(context) => context,
            Err(error) => {
                let removed = self.memory_workers.lock().remove(session_id);
                if let Some((_, mut worker)) = removed {
                    let _ = worker.shutdown();
                }
                tracing::warn!(%error,"memory scheduler configuration reload failed");
                return;
            }
        };
        let enabled = poem_cli::memory::memory_mode(&context).is_ok_and(|mode| mode == "memos")
            && context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryScheduler")
                .and_then(|value| {
                    poem_config::memory_scheduler::MemorySchedulerSettings::parse(value).ok()
                })
                .is_some_and(|settings| settings.enabled);
        let scope = poem_cli::memos_scheduler_runtime::scheduler_scope_key(&context, &session);
        let mut workers = self.memory_workers.lock();
        if self.memory_workers_stopped.load(Ordering::Acquire) {
            return;
        }
        if !self
            .cli_contexts
            .lock()
            .get(session_id)
            .is_some_and(|current| Arc::ptr_eq(current, shared))
        {
            return;
        }
        if workers
            .get(session_id)
            .is_some_and(|(old, worker)| old != &scope || worker.is_finished())
            || !enabled
        {
            if let Some((_, mut worker)) = workers.remove(session_id) {
                if let Err(error) = worker.shutdown() {
                    tracing::warn!(%error,"memory scheduler shutdown failed");
                }
            }
        }
        if !enabled {
            return;
        }
        if let Some((_, worker)) = workers.get(session_id) {
            if let Err(error) = worker.wake() {
                tracing::warn!(%error,"memory scheduler wake failed");
            }
            return;
        }
        let weak = Arc::downgrade(shared);
        match poem_cli::memos_scheduler_runtime::DurableSchedulerWorker::start(
            session,
            30,
            100,
            std::time::Duration::from_secs(1),
            move || {
                let context = weak.upgrade().ok_or_else(|| poem_cli::CliError::Config {
                    reason: "GUI memory session removed".into(),
                })?;
                let snapshot = context
                    .try_lock()
                    .map(|guard| guard.clone())
                    .ok_or_else(|| poem_cli::CliError::Config {
                        reason: "GUI session context busy".into(),
                    })?;
                poem_cli::memos_scheduler_runtime::reload_scheduler_context(snapshot)
            },
            |result| match result {
                Err(error) => tracing::debug!(%error,"memory scheduler pass deferred"),
                Ok(outcomes) => {
                    for outcome in outcomes {
                        if let Some(error) = outcome.error {
                            tracing::warn!(%error,label=%outcome.label,"memory scheduler task failed");
                        }
                    }
                }
            },
        ) {
            Ok(worker) => {
                workers.insert(session_id.to_string(), (scope, worker));
            }
            Err(error) => tracing::warn!(%error,"memory scheduler start failed"),
        }
    }

    pub fn refresh_memory_workers(&self) {
        let contexts = self
            .cli_contexts
            .lock()
            .iter()
            .map(|(id, context)| (id.clone(), context.clone()))
            .collect::<Vec<_>>();
        for (id, context) in contexts {
            self.refresh_memory_worker(&id, &context);
        }
    }
    /// 丢弃已删除 GUI 会话的所有进程本地状态。
    pub fn shutdown_memory_workers(&self) {
        self.memory_workers_stopped.store(true, Ordering::Release);
        if let Some((stopped, handle)) = self.memory_expiry_worker.lock().take() {
            stopped.store(true, Ordering::Release);
            let _ = handle.join();
        }
        let workers = std::mem::take(&mut *self.memory_workers.lock());
        for (_, (_, mut worker)) in workers {
            if let Err(error) = worker.shutdown() {
                tracing::warn!(%error,"memory scheduler shutdown failed");
            }
        }
    }
    pub fn remove_cli_context(&self, session_id: &str) {
        self.cli_contexts.lock().remove(session_id);
        let removed = self.memory_workers.lock().remove(session_id);
        if let Some((_, mut worker)) = removed {
            if let Err(error) = worker.shutdown() {
                tracing::warn!(%error,"memory scheduler shutdown failed");
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueryLease {
    pub id: u64,
    pub token: ApiCancellationToken,
}

impl Default for GuiRuntime {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use super::GuiRuntime;

    #[test]
    fn query_sessions_share_the_management_mcp_owner() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = GuiRuntime::new(Some(dir.path().to_string_lossy().into_owned()));
        let context = poem_cli::CliContext::snapshot().with_workspace_root(dir.path());
        for session in ["first", "second", "first"] {
            let shared = runtime
                .cli_context_for_session(session, context.clone())
                .unwrap();
            assert!(std::sync::Arc::ptr_eq(
                &runtime.mcp_runtime_for_context(&context).unwrap(),
                &shared.lock().mcp_runtime
            ));
        }
        let other_dir = tempfile::tempdir().unwrap();
        let other = poem_cli::CliContext::snapshot().with_workspace_root(other_dir.path());
        let first_owner = runtime.mcp_runtime_for_context(&context).unwrap();
        let other_owner = runtime.mcp_runtime_for_context(&other).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&first_owner, &other_owner));
        let moved = runtime
            .cli_context_for_session("first", other.clone())
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &other_owner,
            &moved.lock().mcp_runtime
        ));
        let kept = runtime
            .cli_context_for_session("second", context.clone())
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &first_owner,
            &kept.lock().mcp_runtime
        ));
        runtime.set_working_directory(other_dir.path());
        assert!(std::sync::Arc::ptr_eq(
            &first_owner,
            &runtime.mcp_runtime_for_context(&context).unwrap()
        ));
        runtime.shutdown_mcp_runtimes();
        assert!(runtime.mcp_runtime_for_context(&other).is_err());
        assert!(
            first_owner
                .lock()
                .unwrap()
                .sync_without_startup(&context)
                .is_empty()
        );
        runtime.shutdown_memory_workers();
    }

    #[test]
    fn memory_worker_follows_session_enable_disable_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = GuiRuntime::new(Some(dir.path().to_string_lossy().into_owned()));
        let mut context =
            poem_cli::CliContext::snapshot().with_workspace_root(dir.path().to_path_buf());
        context.runtime_config_overrides.setting_sources =
            Some(vec![poem_config::SettingSource::Project]);
        // `memoryScheduler` 是仅用户级字段，写在工作区文件里会被忽略。这里由宿主层（managed）
        // 固定提供它，而不去改进程级环境变量；开关记忆调度只靠工作区里的 `memoryMode` 切换。
        let mut managed = poem_config::ProjectConfig::default();
        managed.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":true}),
        );
        context.runtime_config_overrides.managed_settings = Some(managed);
        // GuiRuntime::new 可能已经创建 `.poem`；这里必须容忍已存在。
        std::fs::create_dir_all(dir.path().join(".poem")).unwrap();
        let settings = dir.path().join(".poem/settings.json");
        std::fs::write(&settings, r#"{"memoryMode":"memos"}"#).unwrap();
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":true}),
        );
        runtime
            .cli_context_for_session("memory-worker", context.clone())
            .unwrap();
        assert_eq!(runtime.memory_workers.lock().len(), 1);
        runtime
            .cli_context_for_session("memory-worker", context.clone())
            .unwrap();
        assert_eq!(runtime.memory_workers.lock().len(), 1);
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":false}),
        );
        std::fs::write(&settings, r#"{"memoryMode":"native"}"#).unwrap();
        runtime.refresh_memory_workers();
        assert!(runtime.memory_workers.lock().is_empty());
        context.runtime_config.project.legacy_extra.insert(
            "memoryScheduler".into(),
            serde_json::json!({"enabled":true}),
        );
        std::fs::write(&settings, r#"{"memoryMode":"memos"}"#).unwrap();
        runtime.refresh_memory_workers();
        assert_eq!(
            runtime.memory_workers.lock().len(),
            1,
            "settings save refresh starts without another query"
        );
        let stale = runtime
            .cli_context_for_session("memory-worker", context.clone())
            .unwrap();
        assert_eq!(runtime.memory_workers.lock().len(), 1);
        runtime.remove_cli_context("memory-worker");
        assert!(runtime.memory_workers.lock().is_empty());
        assert!(runtime.cli_contexts.lock().is_empty());
        runtime.refresh_memory_worker("memory-worker", &stale);
        assert!(
            runtime.memory_workers.lock().is_empty(),
            "removed context cannot restore its worker"
        );
        runtime
            .cli_context_for_session("memory-worker", context.clone())
            .unwrap();
        assert_eq!(runtime.memory_workers.lock().len(), 1);
        runtime.shutdown_memory_workers();
        assert!(runtime.memory_workers.lock().is_empty());
        runtime
            .cli_context_for_session("memory-worker", context)
            .unwrap();
        assert!(
            runtime.memory_workers.lock().is_empty(),
            "exit shutdown forbids worker resurrection"
        );
    }

    #[test]
    fn query_slot_is_atomic_and_lease_owned() {
        let runtime = GuiRuntime::default();
        let first = runtime
            .try_start_query()
            .expect("first query should reserve slot");
        assert!(runtime.try_start_query().is_none());
        assert!(runtime.end_query_if(first.id + 1) == false);
        assert!(runtime.is_querying());
        assert!(runtime.end_query_if(first.id));
        assert!(!runtime.is_querying());
        assert!(!runtime.end_query_if(first.id));
    }
}
