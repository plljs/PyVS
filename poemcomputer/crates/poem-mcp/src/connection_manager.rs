//! MCP 连接管理器。
//!
//! 核心连接管理器，支持：
//! - ArcSwap 热交换（零停机替换）
//! - 工具缓存（启动前可用）

use crate::{
    McpCancellationToken, McpError, McpMetadataChangeKind, McpPrompt, McpProvider,
    McpRequestControl, McpResource, McpTool,
};
use arc_swap::ArcSwap;
use parking_lot::RwLock;
use poem_i18n::t_with_params;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub const MCP_METADATA_SCHEMA_VERSION: u64 = 1;

/// MCP 元数据缓存的隔离标识。值是由拥有者运行时提供的不透明摘要或
/// 稳定标识符；管理器对它们进行精确相等比较，从不解释权限内容。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct McpCacheScope {
    pub workspace: String,
    pub session: String,
    pub permission_scope: String,
    pub fingerprint: String,
    pub generation: u64,
    pub schema_version: u64,
}

impl McpCacheScope {
    pub fn legacy(server_name: &str) -> Self {
        Self {
            workspace: "legacy".to_string(),
            session: "legacy".to_string(),
            permission_scope: "legacy".to_string(),
            fingerprint: server_name.to_string(),
            generation: 0,
            schema_version: MCP_METADATA_SCHEMA_VERSION,
        }
    }
}

/// 服务器连接状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    /// 未连接。
    Disconnected,
    /// 正在连接。
    Connecting,
    /// 已连接。
    Connected,
    /// 连接失败。
    Failed(String),
    /// 正在重连。
    Reconnecting,
}

/// 服务器状态快照。
#[derive(Debug, Clone)]
pub struct ServerStatus {
    /// 服务器名称。
    pub name: String,
    /// 连接状态。
    pub state: ServerState,
    /// 最后活动时间。
    pub last_activity: Option<Instant>,
    /// 工具数量。
    pub tool_count: usize,
    /// 资源数量。
    pub resource_count: usize,
}

impl ServerStatus {
    /// 创建默认状态。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            state: ServerState::Disconnected,
            last_activity: None,
            tool_count: 0,
            resource_count: 0,
        }
    }
}

/// 工具缓存条目。
#[derive(Debug, Clone)]
pub struct ToolCacheEntry {
    /// 缓存的工具列表。
    pub tools: Vec<McpTool>,
    /// 缓存时间。
    pub cached_at: Instant,
    /// Schema 版本（用于失效检测）。
    pub schema_version: u64,
    pub scope: McpCacheScope,
}

#[derive(Debug, Clone)]
pub struct PromptCacheEntry {
    pub prompts: Vec<McpPrompt>,
    pub cached_at: Instant,
    pub schema_version: u64,
    pub scope: McpCacheScope,
}

/// 资源元数据缓存条目。资源与工具和 prompt 一样是可变的服务器元数据，
/// 因此它们必须共享管理器的 TTL 和 schema 失效边界，
/// 而不是被无限期保留。
#[derive(Debug, Clone)]
pub struct ResourceCacheEntry {
    pub resources: Vec<McpResource>,
    pub cached_at: Instant,
    pub schema_version: u64,
    pub scope: McpCacheScope,
}

/// 连接管理器配置。
#[derive(Debug, Clone)]
pub struct ConnectionManagerConfig {
    /// 连接超时。
    pub connect_timeout: Duration,
    /// 请求超时。
    pub request_timeout: Duration,
    /// OAuth 刷新超时（独立于握手超时）。
    ///
    /// OAuth token 刷新不应占用 MCP 握手超时预算。
    /// 设置为较短时间（如30秒）以快速失败并重试握手。
    pub oauth_refresh_timeout: Duration,
    /// 是否启用工具缓存。
    pub enable_tool_cache: bool,
    /// 工具缓存 TTL。
    pub tool_cache_ttl: Duration,
    /// 最大连接数。
    pub max_connections: usize,
}

impl Default for ConnectionManagerConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(30),
            request_timeout: Duration::from_secs(60),
            oauth_refresh_timeout: Duration::from_secs(30),
            enable_tool_cache: true,
            tool_cache_ttl: Duration::from_secs(300),
            max_connections: 100,
        }
    }
}

/// MCP 连接管理器。
///
/// 核心功能：
/// - 热交换提供者（ArcSwap 模式）
/// - 工具缓存
pub struct McpConnectionManager {
    /// 配置。
    config: ConnectionManagerConfig,

    /// 活跃提供者（ArcSwap 实现零停机替换）。
    providers: ArcSwap<HashMap<String, Arc<dyn McpProvider>>>,

    /// 每个 provider 的当前隔离作用域。作用域更新会使
    /// 该服务器的所有缓存元数据在可见之前失效。
    cache_scopes: RwLock<HashMap<String, McpCacheScope>>,

    /// 工具缓存（按服务器名）。
    tool_cache: RwLock<HashMap<String, ToolCacheEntry>>,

    /// 资源缓存（按服务器名），与 Tool/Prompt 使用相同 TTL 和失效边界。
    resource_cache: RwLock<HashMap<String, ResourceCacheEntry>>,

    /// Prompt 元数据缓存（按服务器名）。与工具缓存共享 TTL 和失效边界。
    prompt_cache: RwLock<HashMap<String, PromptCacheEntry>>,

    /// 服务器状态快照。
    server_statuses: RwLock<HashMap<String, ServerStatus>>,

    /// 阻塞 provider 操作的跨调用预算。许可被移入
    /// 阻塞 worker 中，这样超时的 worker 会继续消耗容量
    /// 直到它们实际终止。
    blocking_budget: Arc<Semaphore>,
}

impl McpConnectionManager {
    /// 创建连接管理器。
    pub fn new(config: ConnectionManagerConfig) -> Self {
        let blocking_budget = Arc::new(Semaphore::new(config.max_connections.max(1)));
        Self {
            config,
            providers: ArcSwap::new(Arc::new(HashMap::new())),
            cache_scopes: RwLock::new(HashMap::new()),
            tool_cache: RwLock::new(HashMap::new()),
            resource_cache: RwLock::new(HashMap::new()),
            prompt_cache: RwLock::new(HashMap::new()),
            server_statuses: RwLock::new(HashMap::new()),
            blocking_budget,
        }
    }

    /// 使用默认配置创建。
    pub fn with_defaults() -> Self {
        Self::new(ConnectionManagerConfig::default())
    }

    /// 热交换提供者（零停机）。
    ///
    /// 原子替换整个提供者映射，不影响正在进行的操作。
    pub fn swap_providers(&self, new_providers: HashMap<String, Arc<dyn McpProvider>>) {
        self.invalidate_all_caches();
        let scopes = new_providers
            .keys()
            .map(|name| (name.clone(), McpCacheScope::legacy(name)))
            .collect();
        *self.cache_scopes.write() = scopes;
        self.providers.store(Arc::new(new_providers));
    }

    /// 添加单个提供者。
    pub fn add_provider(&self, server_name: String, provider: Arc<dyn McpProvider>) {
        let scope = McpCacheScope::legacy(&server_name);
        self.add_provider_with_scope(server_name, provider, scope);
    }

    /// Add or hot-replace a provider with an explicit cache isolation scope.
    pub fn add_provider_with_scope(
        &self,
        server_name: String,
        provider: Arc<dyn McpProvider>,
        scope: McpCacheScope,
    ) {
        // Provider 身份即使在其逻辑作用域字符串未更改时也已更改。
        // 永远不要在 Arc 热替换之间保留元数据。
        self.invalidate_cache(&server_name);
        self.cache_scopes.write().insert(server_name.clone(), scope);
        let current_snapshot = self.providers.load();
        let mut current = (**current_snapshot).clone();
        current.insert(server_name.clone(), provider);
        self.providers.store(Arc::new(current));

        // 更新状态
        self.server_statuses
            .write()
            .insert(server_name.clone(), ServerStatus::new(&server_name));
    }

    fn cache_scope(&self, server_name: &str) -> McpCacheScope {
        self.cache_scopes
            .read()
            .get(server_name)
            .cloned()
            .unwrap_or_else(|| McpCacheScope::legacy(server_name))
    }

    /// Update a provider's cache scope. Returns true when the identity changed
    /// and all Tool/Resource/Prompt metadata was invalidated.
    pub fn update_cache_scope(&self, server_name: &str, scope: McpCacheScope) -> bool {
        let changed = self
            .cache_scopes
            .read()
            .get(server_name)
            .map(|current| current != &scope)
            .unwrap_or(true);
        if changed {
            self.invalidate_cache(server_name);
            self.cache_scopes
                .write()
                .insert(server_name.to_string(), scope);
        }
        changed
    }

    /// 移除提供者。
    pub fn remove_provider(&self, server_name: &str) {
        let current_snapshot = self.providers.load();
        let mut current = (**current_snapshot).clone();
        current.remove(server_name);
        self.providers.store(Arc::new(current));

        // 清理状态
        self.server_statuses.write().remove(server_name);
        self.cache_scopes.write().remove(server_name);
        self.tool_cache.write().remove(server_name);
        self.resource_cache.write().remove(server_name);
        self.prompt_cache.write().remove(server_name);
    }

    /// 获取提供者（如果存在）。
    pub fn get_provider(&self, server_name: &str) -> Option<Arc<dyn McpProvider>> {
        self.providers.load().get(server_name).cloned()
    }

    /// 列出所有已注册的服务器名。
    pub fn list_server_names(&self) -> Vec<String> {
        self.providers.load().keys().cloned().collect()
    }

    /// 列出所有服务器状态。
    pub fn list_server_statuses(&self) -> Vec<ServerStatus> {
        self.server_statuses.read().values().cloned().collect()
    }

    /// 检查服务器是否已连接。
    pub fn is_connected(&self, server_name: &str) -> bool {
        self.server_statuses
            .read()
            .get(server_name)
            .map(|s| s.state == ServerState::Connected)
            .unwrap_or(false)
    }

    /// 获取缓存的工具列表。
    ///
    /// 如果缓存有效则返回缓存，否则返回 None。
    pub fn get_cached_tools(&self, server_name: &str) -> Option<Vec<McpTool>> {
        if !self.config.enable_tool_cache {
            return None;
        }

        let cache = self.tool_cache.read();
        let expected_scope = self.cache_scope(server_name);
        if let Some(entry) = cache.get(server_name) {
            if entry.cached_at.elapsed() < self.config.tool_cache_ttl
                && entry.schema_version == expected_scope.schema_version
                && entry.scope == expected_scope
            {
                return Some(entry.tools.clone());
            }
        }
        None
    }

    /// Read only current, unexpired names; never refresh a missing cache.
    pub fn routing_catalog(&self, server_name: &str) -> crate::McpRoutingCatalog {
        let scope = self.cache_scope(server_name);
        let tools = self
            .get_cached_tools(server_name)
            .unwrap_or_default()
            .into_iter()
            .map(|v| v.name)
            .collect();
        let prompts = self
            .prompt_cache
            .read()
            .get(server_name)
            .filter(|entry| {
                entry.cached_at.elapsed() < self.config.tool_cache_ttl
                    && entry.schema_version == scope.schema_version
                    && entry.scope == scope
            })
            .map(|entry| entry.prompts.iter().map(|v| v.name.clone()).collect())
            .unwrap_or_default();
        let resources = self
            .resource_cache
            .read()
            .get(server_name)
            .filter(|entry| {
                entry.cached_at.elapsed() < self.config.tool_cache_ttl
                    && entry.schema_version == scope.schema_version
                    && entry.scope == scope
            })
            .map(|entry| entry.resources.iter().map(|v| v.uri.clone()).collect())
            .unwrap_or_default();
        crate::McpRoutingCatalog {
            tools,
            prompts,
            resources,
        }
    }

    /// 缓存工具列表。
    pub fn cache_tools(&self, server_name: String, tools: Vec<McpTool>, schema_version: u64) {
        let scope = self.cache_scope(&server_name);
        self.tool_cache.write().insert(
            server_name,
            ToolCacheEntry {
                tools,
                cached_at: Instant::now(),
                schema_version,
                scope,
            },
        );
    }

    /// 使缓存失效。
    pub fn invalidate_cache(&self, server_name: &str) {
        self.tool_cache.write().remove(server_name);
        self.resource_cache.write().remove(server_name);
        self.prompt_cache.write().remove(server_name);
    }

    /// Invalidate exactly the metadata family named by an MCP list-changed
    /// notification. Other cached families remain usable under the same scope.
    pub fn invalidate_metadata(&self, server_name: &str, kind: McpMetadataChangeKind) {
        match kind {
            McpMetadataChangeKind::Tools => {
                self.tool_cache.write().remove(server_name);
            }
            McpMetadataChangeKind::Resources => {
                self.resource_cache.write().remove(server_name);
            }
            McpMetadataChangeKind::Prompts => {
                self.prompt_cache.write().remove(server_name);
            }
        }
    }

    /// 使所有缓存失效。
    pub fn invalidate_all_caches(&self) {
        self.tool_cache.write().clear();
        self.resource_cache.write().clear();
        self.prompt_cache.write().clear();
    }

    /// 调用工具（同步入口，强制套用配置的 `request_timeout`）。
    ///
    /// 通过提供者调用工具，自动处理缓存、活动时间与超时预算。该方法在同步调用点
    /// （旧 `McpProvider::call_tool` 语义）上补齐超时保护：provider 自身若使用阻塞
    /// 传输，超时由内部 deadline 检查驱动；异步调用点请使用 [`Self::call_tool_async`]，
    /// 它在 tokio 运行时上用 `tokio::time::timeout` 硬性截断挂起的调用。
    pub fn call_tool(
        &self,
        server_name: &str,
        tool_name: &str,
        input_json: &str,
    ) -> Result<String, McpError> {
        let provider = self
            .get_provider(server_name)
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.serverNotFound", &[("name", server_name)]),
            })?;

        // 更新活动时间
        if let Some(status) = self.server_statuses.write().get_mut(server_name) {
            status.last_activity = Some(Instant::now());
        }

        // 用配置的 request_timeout 构造带 deadline 的控制器，让实现了 deadline 检查的
        // provider（真实 HTTP/SSE 传输）在预算耗尽时返回 TimedOut，而非无限挂起。
        let control = McpRequestControl::with_timeout(
            McpCancellationToken::new(),
            self.config.request_timeout,
        );
        provider
            .call_tool_result_with_control(tool_name, input_json, &control)
            .map(|result| result.visible_text())
    }

    /// 异步调用工具，用 `tokio::time::timeout` 硬性套用 `request_timeout`。
    ///
    /// 借鉴 Codex 的 deadline 预算模型：即便底层 provider 传输在协议层没有自愈的
    /// 超时检查，这里也会在 tokio 运行时上强制截断，超时返回 [`McpError::TimedOut`]，
    /// 避免 LLM 工具循环因单个 MCP server 挂起而无限阻塞。
    ///
    /// provider 的阻塞实现会经 `call_tool_result_with_control_async` 派发到
    /// `spawn_blocking`，因此该 future 是可取消/可超时的。
    pub async fn call_tool_async(
        &self,
        server_name: &str,
        tool_name: &str,
        input_json: &str,
    ) -> Result<String, McpError> {
        let provider = self
            .get_provider(server_name)
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.serverNotFound", &[("name", server_name)]),
            })?;

        if let Some(status) = self.server_statuses.write().get_mut(server_name) {
            status.last_activity = Some(Instant::now());
        }

        let timeout = self.config.request_timeout;
        let cancellation = McpCancellationToken::new();
        let control = McpRequestControl::with_timeout(cancellation.clone(), timeout);
        let call = provider.call_tool_result_with_control_async(
            tool_name.to_string(),
            input_json.to_string(),
            control,
        );

        match tokio::time::timeout(timeout, call).await {
            Ok(result) => result.map(|value| value.visible_text()),
            Err(_) => {
                // 运行时超时：主动取消底层调用以尽力释放 provider 侧资源。
                cancellation.cancel();
                Err(McpError::TimedOut)
            }
        }
    }

    /// 读取资源。
    pub fn read_resource(&self, server_name: &str, uri: &str) -> Result<String, McpError> {
        let provider = self
            .get_provider(server_name)
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.serverNotFound", &[("name", server_name)]),
            })?;

        provider.read_resource(uri)
    }

    /// 列出工具元数据。
    ///
    /// 优先使用缓存。
    pub fn list_tools(&self, server_name: &str) -> Result<Vec<McpTool>, McpError> {
        // 尝试使用缓存
        if let Some(cached) = self.get_cached_tools(server_name) {
            return Ok(cached);
        }

        let provider = self
            .get_provider(server_name)
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.serverNotFound", &[("name", server_name)]),
            })?;

        let tools = provider.list_tools_metadata()?;

        // 缓存结果
        if self.config.enable_tool_cache {
            self.cache_tools(
                server_name.to_string(),
                tools.clone(),
                MCP_METADATA_SCHEMA_VERSION,
            );
        }

        Ok(tools)
    }

    /// 列出所有服务器的工具（同步入口，串行遍历）。
    ///
    /// 该同步版本保留给没有 tokio 运行时的调用点使用。多 server 场景下更推荐
    /// [`Self::list_all_tools_concurrent`]，它并发拉取以避免慢 server 拖累整体延迟。
    pub fn list_all_tools(&self) -> Result<Vec<(String, Vec<McpTool>)>, McpError> {
        let providers = self.providers.load();
        let mut result = Vec::new();

        for (server_name, provider) in providers.iter() {
            // 尝试使用缓存
            if let Some(cached) = self.get_cached_tools(server_name) {
                result.push((server_name.clone(), cached));
                continue;
            }

            match provider.list_tools_metadata() {
                Ok(tools) => {
                    if self.config.enable_tool_cache {
                        self.cache_tools(
                            server_name.clone(),
                            tools.clone(),
                            MCP_METADATA_SCHEMA_VERSION,
                        );
                    }
                    result.push((server_name.clone(), tools));
                }
                Err(e) => {
                    tracing::warn!(
                        "{}",
                        t_with_params(
                            "mcp.listToolsFailed",
                            &[("server", server_name), ("error", &e.to_string())]
                        )
                    );
                }
            }
        }

        Ok(result)
    }

    /// 并发列出所有服务器的工具。
    ///
    /// 借鉴 opencode 的 `pMap` 并发模型与 Codex 的每-server 独立预算：每个未命中缓存
    /// 的 server 在独立的 `spawn_blocking` 任务里拉取工具元数据，并各自套用
    /// `request_timeout`。慢/挂起的 server 不再串行阻塞其余 server，单个失败仅记录
    /// 告警并跳过（fail-soft），返回顺序按 server 名称稳定排序以保证确定性。
    ///
    /// 结果对已缓存的 server 直接命中缓存，不发起网络调用。
    pub async fn list_all_tools_concurrent(&self) -> Vec<(String, Vec<McpTool>)> {
        use futures::stream::{FuturesUnordered, StreamExt};

        // 先在锁内快照 (server_name, provider) 对并分类缓存命中，避免跨 await 持锁。
        let providers = self.providers.load();
        let mut cached_hits: Vec<(String, Vec<McpTool>)> = Vec::new();
        let mut pending: Vec<(String, Arc<dyn McpProvider>)> = Vec::new();
        for (server_name, provider) in providers.iter() {
            if let Some(cached) = self.get_cached_tools(server_name) {
                cached_hits.push((server_name.clone(), cached));
            } else {
                pending.push((server_name.clone(), Arc::clone(provider)));
            }
        }
        drop(providers);

        let timeout = self.config.request_timeout;
        let blocking_budget = Arc::clone(&self.blocking_budget);
        let mut tasks = FuturesUnordered::new();
        for (server_name, provider) in pending {
            let blocking_budget = Arc::clone(&blocking_budget);
            tasks.push(async move {
                let work = async move {
                    let permit = blocking_budget
                        .acquire_owned()
                        .await
                        .map_err(|_| "MCP blocking operation budget closed".to_string())?;
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        provider.list_tools_metadata()
                    })
                    .await
                    .map_err(|error| error.to_string())
                };
                let outcome = tokio::time::timeout(timeout, work).await;
                (server_name, outcome)
            });
        }

        let mut fetched: Vec<(String, Vec<McpTool>)> = Vec::new();
        while let Some((server_name, outcome)) = tasks.next().await {
            match outcome {
                Ok(Ok(Ok(tools))) => {
                    if self.config.enable_tool_cache {
                        self.cache_tools(
                            server_name.clone(),
                            tools.clone(),
                            MCP_METADATA_SCHEMA_VERSION,
                        );
                    }
                    fetched.push((server_name, tools));
                }
                Ok(Ok(Err(error))) => {
                    tracing::warn!(
                        "{}",
                        t_with_params(
                            "mcp.listToolsFailed",
                            &[("server", &server_name), ("error", &error.to_string())]
                        )
                    );
                }
                Ok(Err(join_error)) => {
                    tracing::warn!(
                        "{}",
                        t_with_params(
                            "mcp.listToolsBlockingTaskFailed",
                            &[("server", &server_name), ("error", &join_error.to_string())]
                        )
                    );
                }
                Err(_) => {
                    tracing::warn!(
                        "{}",
                        t_with_params("mcp.listToolsTimeout", &[("server", &server_name)])
                    );
                }
            }
        }

        // 合并缓存命中与新拉取结果，按 server 名称稳定排序保证确定性输出。
        let mut result = cached_hits;
        result.extend(fetched);
        result.sort_by(|a, b| a.0.cmp(&b.0));
        result
    }

    /// 列出资源。
    pub fn list_resources(&self, server_name: &str) -> Result<Vec<McpResource>, McpError> {
        let expected_scope = self.cache_scope(server_name);
        if self.config.enable_tool_cache
            && let Some(entry) = self.resource_cache.read().get(server_name)
            && entry.cached_at.elapsed() < self.config.tool_cache_ttl
            && entry.schema_version == expected_scope.schema_version
            && entry.scope == expected_scope
        {
            return Ok(entry.resources.clone());
        }

        let provider = self
            .get_provider(server_name)
            .ok_or_else(|| McpError::InvalidInput {
                reason: t_with_params("mcp.serverNotFound", &[("name", server_name)]),
            })?;

        let resources = provider.list_resources()?;

        if self.config.enable_tool_cache {
            self.resource_cache.write().insert(
                server_name.to_string(),
                ResourceCacheEntry {
                    resources: resources.clone(),
                    cached_at: Instant::now(),
                    schema_version: expected_scope.schema_version,
                    scope: expected_scope,
                },
            );
        }

        Ok(resources)
    }

    pub fn list_prompts(&self, server_name: &str) -> Result<Vec<McpPrompt>, McpError> {
        let expected_scope = self.cache_scope(server_name);
        if let Some(entry) = self.prompt_cache.read().get(server_name)
            && entry.cached_at.elapsed() < self.config.tool_cache_ttl
            && entry.schema_version == expected_scope.schema_version
            && entry.scope == expected_scope
        {
            return Ok(entry.prompts.clone());
        }
        let provider = self
            .get_provider(server_name)
            .ok_or_else(|| McpError::InvalidInput {
                reason: format!("MCP server does not exist: {server_name}"),
            })?;
        let prompts = provider.list_prompts_metadata()?;
        self.prompt_cache.write().insert(
            server_name.to_string(),
            PromptCacheEntry {
                prompts: prompts.clone(),
                cached_at: Instant::now(),
                schema_version: expected_scope.schema_version,
                scope: expected_scope,
            },
        );
        Ok(prompts)
    }

    /// 更新服务器状态。
    pub fn update_server_state(&self, server_name: &str, state: ServerState) {
        if let Some(status) = self.server_statuses.write().get_mut(server_name) {
            status.state = state;
        }
    }

    /// 设置服务器状态快照；如果服务器还没有 provider，也会创建状态条目。
    pub fn set_server_status(
        &self,
        server_name: impl Into<String>,
        state: ServerState,
        tool_count: usize,
        resource_count: usize,
    ) {
        let server_name = server_name.into();
        let mut statuses = self.server_statuses.write();
        let status = statuses
            .entry(server_name.clone())
            .or_insert_with(|| ServerStatus::new(&server_name));
        status.state = state;
        status.tool_count = tool_count;
        status.resource_count = resource_count;
        status.last_activity = Some(Instant::now());
    }

    /// 标记服务器已连接。
    pub fn mark_connected(&self, server_name: &str, tool_count: usize, resource_count: usize) {
        if let Some(status) = self.server_statuses.write().get_mut(server_name) {
            status.state = ServerState::Connected;
            status.last_activity = Some(Instant::now());
            status.tool_count = tool_count;
            status.resource_count = resource_count;
        }
    }

    /// 标记服务器断开。
    pub fn mark_disconnected(&self, server_name: &str) {
        if let Some(status) = self.server_statuses.write().get_mut(server_name) {
            status.state = ServerState::Disconnected;
        }
        self.invalidate_cache(server_name);
    }

    /// 标记服务器失败。
    pub fn mark_failed(&self, server_name: &str, error: String) {
        if let Some(status) = self.server_statuses.write().get_mut(server_name) {
            status.state = ServerState::Failed(error);
        }
    }

    /// 获取统计信息。
    pub fn stats(&self) -> ConnectionManagerStats {
        let providers = self.providers.load();
        let statuses = self.server_statuses.read();

        let connected_count = statuses
            .values()
            .filter(|s| s.state == ServerState::Connected)
            .count();
        let total_tools: usize = statuses.values().map(|s| s.tool_count).sum();
        let total_resources: usize = statuses.values().map(|s| s.resource_count).sum();

        ConnectionManagerStats {
            server_count: providers.len(),
            connected_count,
            total_tools,
            total_resources,
            cache_entries: self.tool_cache.read().len(),
        }
    }

    /// 清理所有连接。
    pub fn clear(&self) {
        self.providers.store(Arc::new(HashMap::new()));
        self.cache_scopes.write().clear();
        self.tool_cache.write().clear();
        self.resource_cache.write().clear();
        self.prompt_cache.write().clear();
        self.server_statuses.write().clear();
    }
}

/// 连接管理器统计信息。
#[derive(Debug, Clone)]
pub struct ConnectionManagerStats {
    /// 服务器总数。
    pub server_count: usize,
    /// 已连接数。
    pub connected_count: usize,
    /// 工具总数。
    pub total_tools: usize,
    /// 资源总数。
    pub total_resources: usize,
    /// 缓存条目数。
    pub cache_entries: usize,
}

impl std::fmt::Display for ConnectionManagerStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "servers={}, connected={}, tools={}, resources={}, cache={}",
            self.server_count,
            self.connected_count,
            self.total_tools,
            self.total_resources,
            self.cache_entries
        )
    }
}

/// 连接管理器构建器。
pub struct ConnectionManagerBuilder {
    config: ConnectionManagerConfig,
    providers: HashMap<String, Arc<dyn McpProvider>>,
}

impl ConnectionManagerBuilder {
    /// 创建构建器。
    pub fn new() -> Self {
        Self {
            config: ConnectionManagerConfig::default(),
            providers: HashMap::new(),
        }
    }

    /// 设置配置。
    pub fn with_config(mut self, config: ConnectionManagerConfig) -> Self {
        self.config = config;
        self
    }

    /// 设置连接超时。
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.config.connect_timeout = timeout;
        self
    }

    /// 设置请求超时。
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.config.request_timeout = timeout;
        self
    }

    /// Set OAuth refresh timeout (independent of handshake timeout).
    ///
    /// OAuth token refresh should not consume handshake timeout budget.
    /// Set to a shorter time to fail fast and retry handshake.
    pub fn with_oauth_refresh_timeout(mut self, timeout: Duration) -> Self {
        self.config.oauth_refresh_timeout = timeout;
        self
    }

    /// 启用/禁用工具缓存。
    pub fn with_tool_cache(mut self, enabled: bool) -> Self {
        self.config.enable_tool_cache = enabled;
        self
    }

    /// 添加提供者。
    pub fn with_provider(mut self, name: String, provider: Arc<dyn McpProvider>) -> Self {
        self.providers.insert(name, provider);
        self
    }

    /// 构建连接管理器。
    pub fn build(self) -> McpConnectionManager {
        let manager = McpConnectionManager::new(self.config);
        if !self.providers.is_empty() {
            manager.swap_providers(self.providers);
        }
        manager
    }
}

impl Default for ConnectionManagerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::McpRequestControl;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn manager_stats() {
        let manager = McpConnectionManager::with_defaults();
        let stats = manager.stats();
        assert_eq!(stats.server_count, 0);
        assert_eq!(stats.connected_count, 0);
    }

    #[test]
    fn builder_creates_manager() {
        let manager = ConnectionManagerBuilder::new()
            .with_connect_timeout(Duration::from_secs(10))
            .with_tool_cache(false)
            .build();

        assert!(!manager.config.enable_tool_cache);
        assert_eq!(manager.config.connect_timeout, Duration::from_secs(10));
    }

    struct MetadataProvider {
        version: &'static str,
        calls: Arc<AtomicUsize>,
    }

    impl McpProvider for MetadataProvider {
        fn call_tool(&self, _name: &str, _input_json: &str) -> Result<String, McpError> {
            Ok(self.version.to_string())
        }

        fn read_resource(&self, _uri: &str) -> Result<String, McpError> {
            Ok(self.version.to_string())
        }

        fn get_prompt(&self, _name: &str) -> Result<String, McpError> {
            Ok(self.version.to_string())
        }

        fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![McpTool {
                title: None,
                output_schema: None,
                name: format!("tool_{}", self.version),
                description: self.version.to_string(),
                input_schema: "{\"type\":\"object\"}".to_string(),
                annotations: None,
                meta: None,
            }])
        }

        fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![McpResource::new(
                format!("test://{}", self.version),
                self.version,
                "text/plain",
                self.version,
            )])
        }

        fn list_prompts_metadata(&self) -> Result<Vec<McpPrompt>, McpError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![McpPrompt::new(
                format!("prompt_{}", self.version),
                self.version,
                self.version,
            )])
        }
    }

    #[test]
    fn provider_hot_swap_invalidates_tool_resource_and_prompt_caches() {
        let manager = McpConnectionManager::with_defaults();
        let first_calls = Arc::new(AtomicUsize::new(0));
        manager.add_provider(
            "server".to_string(),
            Arc::new(MetadataProvider {
                version: "v1",
                calls: first_calls.clone(),
            }),
        );
        assert_eq!(manager.list_tools("server").unwrap()[0].name, "tool_v1");
        assert_eq!(manager.list_resources("server").unwrap()[0].name, "v1");
        assert_eq!(manager.list_prompts("server").unwrap()[0].name, "prompt_v1");
        assert_eq!(manager.list_tools("server").unwrap()[0].name, "tool_v1");
        assert_eq!(manager.list_prompts("server").unwrap()[0].name, "prompt_v1");
        assert_eq!(first_calls.load(Ordering::SeqCst), 3);

        let second_calls = Arc::new(AtomicUsize::new(0));
        manager.add_provider(
            "server".to_string(),
            Arc::new(MetadataProvider {
                version: "v2",
                calls: second_calls.clone(),
            }),
        );
        assert_eq!(manager.list_tools("server").unwrap()[0].name, "tool_v2");
        assert_eq!(manager.list_resources("server").unwrap()[0].name, "v2");
        assert_eq!(manager.list_prompts("server").unwrap()[0].name, "prompt_v2");
        assert_eq!(second_calls.load(Ordering::SeqCst), 3);
    }

    fn scoped_identity(generation: u64, permission_scope: &str) -> McpCacheScope {
        McpCacheScope {
            workspace: "workspace-a".to_string(),
            session: "session-a".to_string(),
            permission_scope: permission_scope.to_string(),
            fingerprint: "fingerprint-a".to_string(),
            generation,
            schema_version: MCP_METADATA_SCHEMA_VERSION,
        }
    }

    #[test]
    fn routing_catalog_is_passive_and_drops_invalidated_or_expired_names() {
        let manager = McpConnectionManager::with_defaults();
        let calls = Arc::new(AtomicUsize::new(0));
        manager.add_provider_with_scope(
            "server".into(),
            Arc::new(MetadataProvider {
                version: "v1",
                calls: calls.clone(),
            }),
            scoped_identity(1, "permission-a"),
        );
        assert_eq!(
            manager.routing_catalog("server"),
            crate::McpRoutingCatalog::default()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        manager.list_tools("server").unwrap();
        manager.list_prompts("server").unwrap();
        manager.list_resources("server").unwrap();
        let catalog = manager.routing_catalog("server");
        assert_eq!(catalog.tools.len(), 1);
        assert_eq!(catalog.prompts.len(), 1);
        assert_eq!(catalog.resources.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        manager.invalidate_metadata("server", McpMetadataChangeKind::Tools);
        assert!(manager.routing_catalog("server").tools.is_empty());
        assert_eq!(manager.routing_catalog("server").resources.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        manager.update_cache_scope("server", scoped_identity(2, "permission-b"));
        assert_eq!(
            manager.routing_catalog("server"),
            crate::McpRoutingCatalog::default()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        manager.list_tools("server").unwrap();
        manager
            .tool_cache
            .write()
            .get_mut("server")
            .unwrap()
            .cached_at = Instant::now() - manager.config.tool_cache_ttl - Duration::from_secs(1);
        assert!(manager.routing_catalog("server").tools.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
    #[test]
    fn permission_or_generation_scope_change_invalidates_all_metadata() {
        let manager = McpConnectionManager::with_defaults();
        let calls = Arc::new(AtomicUsize::new(0));
        manager.add_provider_with_scope(
            "server".to_string(),
            Arc::new(MetadataProvider {
                version: "v1",
                calls: calls.clone(),
            }),
            scoped_identity(1, "permission-a"),
        );

        manager.list_tools("server").unwrap();
        manager.list_resources("server").unwrap();
        manager.list_prompts("server").unwrap();
        manager.list_tools("server").unwrap();
        manager.list_resources("server").unwrap();
        manager.list_prompts("server").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        assert!(manager.update_cache_scope("server", scoped_identity(2, "permission-b"),));
        manager.list_tools("server").unwrap();
        manager.list_resources("server").unwrap();
        manager.list_prompts("server").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn provider_removal_propagates_to_all_metadata_caches() {
        let manager = McpConnectionManager::with_defaults();
        let calls = Arc::new(AtomicUsize::new(0));
        manager.add_provider_with_scope(
            "server".to_string(),
            Arc::new(MetadataProvider {
                version: "v1",
                calls,
            }),
            scoped_identity(1, "permission-a"),
        );
        manager.list_tools("server").unwrap();
        manager.list_resources("server").unwrap();
        manager.list_prompts("server").unwrap();

        manager.remove_provider("server");
        assert!(manager.get_cached_tools("server").is_none());
        assert!(manager.list_tools("server").is_err());
        assert!(manager.list_resources("server").is_err());
        assert!(manager.list_prompts("server").is_err());
    }

    #[test]
    fn list_changed_notification_invalidates_only_its_metadata_family() {
        let manager = McpConnectionManager::with_defaults();
        let calls = Arc::new(AtomicUsize::new(0));
        manager.add_provider_with_scope(
            "server".to_string(),
            Arc::new(MetadataProvider {
                version: "v1",
                calls: calls.clone(),
            }),
            scoped_identity(1, "permission-a"),
        );
        manager.list_tools("server").unwrap();
        manager.list_resources("server").unwrap();
        manager.list_prompts("server").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        manager.invalidate_metadata("server", McpMetadataChangeKind::Tools);
        manager.list_tools("server").unwrap();
        manager.list_resources("server").unwrap();
        manager.list_prompts("server").unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn resource_cache_obeys_the_configured_metadata_ttl() {
        let manager = McpConnectionManager::new(ConnectionManagerConfig {
            tool_cache_ttl: Duration::ZERO,
            ..ConnectionManagerConfig::default()
        });
        let calls = Arc::new(AtomicUsize::new(0));
        manager.add_provider(
            "server".to_string(),
            Arc::new(MetadataProvider {
                version: "v1",
                calls: calls.clone(),
            }),
        );

        assert_eq!(manager.list_resources("server").unwrap()[0].name, "v1");
        assert_eq!(manager.list_resources("server").unwrap()[0].name, "v1");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// 测试用 provider：可配置每次 `list_tools_metadata`/`call_tool` 的阻塞时长。
    struct SlowProvider {
        server: String,
        block: Duration,
    }

    impl McpProvider for SlowProvider {
        fn call_tool(&self, _name: &str, _input_json: &str) -> Result<String, McpError> {
            std::thread::sleep(self.block);
            Ok(format!("{}:ok", self.server))
        }

        fn read_resource(&self, _uri: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "no resources".to_string(),
            })
        }

        fn get_prompt(&self, _name: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "no prompts".to_string(),
            })
        }

        fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
            std::thread::sleep(self.block);
            Ok(vec![McpTool {
                title: None,
                output_schema: None,
                name: format!("{}_tool", self.server),
                description: "slow tool".to_string(),
                input_schema: "{\"type\":\"object\"}".to_string(),
                annotations: None,
                meta: None,
            }])
        }
    }

    fn manager_with(
        providers: Vec<(&str, Duration)>,
        request_timeout: Duration,
    ) -> McpConnectionManager {
        let manager = McpConnectionManager::new(ConnectionManagerConfig {
            request_timeout,
            enable_tool_cache: false,
            ..ConnectionManagerConfig::default()
        });
        for (name, block) in providers {
            manager.add_provider(
                name.to_string(),
                Arc::new(SlowProvider {
                    server: name.to_string(),
                    block,
                }),
            );
        }
        manager
    }

    #[tokio::test]
    async fn call_tool_async_times_out_on_slow_provider() {
        let manager = manager_with(
            vec![("slow", Duration::from_millis(500))],
            Duration::from_millis(50),
        );
        let result = manager.call_tool_async("slow", "slow_tool", "{}").await;
        assert_eq!(result, Err(McpError::TimedOut));
    }

    #[tokio::test]
    async fn call_tool_async_returns_result_within_budget() {
        let manager = manager_with(
            vec![("fast", Duration::from_millis(10))],
            Duration::from_secs(5),
        );
        let result = manager.call_tool_async("fast", "fast_tool", "{}").await;
        assert_eq!(result, Ok("fast:ok".to_string()));
    }

    #[tokio::test]
    async fn list_all_tools_concurrent_skips_slow_server_but_keeps_fast() {
        // fast server 应在预算内返回；slow server 超时被跳过，不拖累整体。
        let manager = manager_with(
            vec![
                ("fast", Duration::from_millis(10)),
                ("slow", Duration::from_millis(800)),
            ],
            Duration::from_millis(100),
        );
        let started = Instant::now();
        let result = manager.list_all_tools_concurrent().await;
        // 并发执行：总耗时应接近超时预算，而非两 server 串行相加。
        assert!(started.elapsed() < Duration::from_millis(600));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "fast");
    }

    #[tokio::test]
    async fn list_all_tools_concurrent_output_is_sorted() {
        let manager = manager_with(
            vec![
                ("zeta", Duration::from_millis(10)),
                ("alpha", Duration::from_millis(10)),
            ],
            Duration::from_secs(5),
        );
        let result = manager.list_all_tools_concurrent().await;
        let names: Vec<&str> = result.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
    }

    struct CountingSlowProvider {
        started: Arc<AtomicUsize>,
        block: Duration,
    }

    impl McpProvider for CountingSlowProvider {
        fn call_tool(&self, _name: &str, _input_json: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "not used".to_string(),
            })
        }

        fn read_resource(&self, _uri: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "not used".to_string(),
            })
        }

        fn get_prompt(&self, _name: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "not used".to_string(),
            })
        }

        fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
            self.started.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(self.block);
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn blocking_budget_is_held_until_timed_out_worker_really_finishes() {
        let started = Arc::new(AtomicUsize::new(0));
        let manager = McpConnectionManager::new(ConnectionManagerConfig {
            request_timeout: Duration::from_millis(50),
            enable_tool_cache: false,
            max_connections: 1,
            ..ConnectionManagerConfig::default()
        });
        for name in ["one", "two"] {
            manager.add_provider(
                name.to_string(),
                Arc::new(CountingSlowProvider {
                    started: Arc::clone(&started),
                    block: Duration::from_millis(300),
                }),
            );
        }

        let result = manager.list_all_tools_concurrent().await;
        assert!(result.is_empty());
        assert_eq!(
            started.load(Ordering::SeqCst),
            1,
            "the second blocking provider must not start after the first caller times out"
        );
    }

    #[test]
    fn control_with_timeout_reports_deadline() {
        let control = McpRequestControl::with_timeout(
            crate::McpCancellationToken::new(),
            Duration::from_secs(1),
        );
        assert!(control.remaining().is_some());
        assert!(control.check().is_ok());
    }
}
