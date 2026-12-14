//! Agent MCP 服务器初始化模块。
//!
//! 为子Agent提供独立的MCP服务器初始化能力。
//! 实现与 TS `initializeAgentMcpServers()` 对齐的功能。
//!
//! # 功能
//! - Agent专属MCP服务器管理
//! - MCP配置继承与覆盖
//! - 独立连接生命周期
//! - 工具权限隔离

use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::RwLock;
use tracing::{info, warn};

/// MCP工具信息。
#[derive(Debug, Clone)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// MCP资源信息。
#[derive(Debug, Clone)]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    pub description: String,
}

/// MCP错误类型。
#[derive(Debug, Clone)]
pub enum McpError {
    ServerNotFound(String),
    ServerAlreadyExists(String),
    NotConnected(String),
    ToolNotFound(String),
    ConnectionFailed(String),
    RuntimeUnavailable,
    ConnectionLimitExceeded { limit: usize },
    TimedOut { operation: String, server: String },
}

impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            Self::ServerNotFound(name) => write!(f, "[{code}] Server not found: {}", name),
            Self::ServerAlreadyExists(name) => {
                write!(f, "[{code}] Server already exists: {}", name)
            }
            Self::NotConnected(name) => write!(f, "[{code}] Not connected: {}", name),
            Self::ToolNotFound(name) => write!(f, "[{code}] Tool not found: {}", name),
            Self::ConnectionFailed(msg) => write!(f, "[{code}] Connection failed: {}", msg),
            Self::RuntimeUnavailable => write!(f, "[{code}] Agent MCP runtime is not configured"),
            Self::ConnectionLimitExceeded { limit } => {
                write!(f, "[{code}] Agent MCP connection limit exceeded: {limit}")
            }
            Self::TimedOut { operation, server } => {
                write!(
                    f,
                    "[{code}] Agent MCP {operation} timed out for server {server}"
                )
            }
        }
    }
}

impl McpError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-agent MCP 初始化子范围 0xP000C141–0xP000C148。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::ServerNotFound(_) => "0xP000C141",
            Self::ServerAlreadyExists(_) => "0xP000C142",
            Self::NotConnected(_) => "0xP000C143",
            Self::ToolNotFound(_) => "0xP000C144",
            Self::ConnectionFailed(_) => "0xP000C145",
            Self::RuntimeUnavailable => "0xP000C146",
            Self::ConnectionLimitExceeded { .. } => "0xP000C147",
            Self::TimedOut { .. } => "0xP000C148",
        }
    }
}

impl std::error::Error for McpError {}

/// 服务器连接状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    Disconnected,
    Connecting,
    Connected,
    Failed(String),
    Reconnecting,
}

/// 服务器状态快照。
#[derive(Debug, Clone)]
pub struct ServerStatus {
    pub name: String,
    pub state: ServerState,
    pub last_activity: Option<std::time::Instant>,
    pub tool_count: usize,
    pub resource_count: usize,
}

/// MCP服务器配置。
#[derive(Debug, Clone)]
pub struct McpServerConfig {
    pub name: String,
    pub transport_type: String,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub env: Option<HashMap<String, String>>,
}

/// 连接管理器配置。
#[derive(Debug, Clone)]
pub struct ConnectionManagerConfig {
    pub connect_timeout: std::time::Duration,
    pub request_timeout: std::time::Duration,
    pub enable_tool_cache: bool,
    pub tool_cache_ttl: std::time::Duration,
    pub max_connections: usize,
}

impl Default for ConnectionManagerConfig {
    fn default() -> Self {
        Self {
            connect_timeout: std::time::Duration::from_secs(30),
            request_timeout: std::time::Duration::from_secs(60),
            enable_tool_cache: true,
            tool_cache_ttl: std::time::Duration::from_secs(300),
            max_connections: 10,
        }
    }
}

/// 真实 MCP 后端连接完成后返回的能力快照。
#[derive(Debug, Clone, Default)]
pub struct AgentMcpServerSnapshot {
    pub tools: Vec<McpTool>,
    pub resources: Vec<McpResource>,
}

/// Agent MCP 运行时边界。
///
/// 生产代码必须显式注入真实实现；默认实现始终 fail-closed，绝不伪造连接、工具或调用结果。
#[async_trait]
pub trait AgentMcpRuntime: Send + Sync {
    fn is_available(&self) -> bool {
        true
    }

    async fn connect(
        &self,
        agent_id: &str,
        config: &McpServerConfig,
    ) -> Result<AgentMcpServerSnapshot, McpError>;

    async fn call_tool(
        &self,
        agent_id: &str,
        server_name: &str,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, McpError>;

    async fn disconnect(&self, agent_id: &str, server_name: &str) -> Result<(), McpError>;
}

#[derive(Debug, Default)]
struct UnavailableAgentMcpRuntime;

#[async_trait]
impl AgentMcpRuntime for UnavailableAgentMcpRuntime {
    fn is_available(&self) -> bool {
        false
    }

    async fn connect(
        &self,
        _agent_id: &str,
        _config: &McpServerConfig,
    ) -> Result<AgentMcpServerSnapshot, McpError> {
        Err(McpError::RuntimeUnavailable)
    }

    async fn call_tool(
        &self,
        _agent_id: &str,
        _server_name: &str,
        _tool_name: &str,
        _arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, McpError> {
        Err(McpError::RuntimeUnavailable)
    }

    async fn disconnect(&self, _agent_id: &str, _server_name: &str) -> Result<(), McpError> {
        Err(McpError::RuntimeUnavailable)
    }
}

/// 将 CLI/GUI `McpRuntimeController` 的已连接 provider lease 投影到旧 Agent MCP API。
///
/// 该适配器不重新握手、不创建第二条连接，也不会在 Agent 释放时关闭父会话共享 provider。
#[cfg(feature = "mcp")]
pub struct ProviderLeaseAgentMcpRuntime {
    providers: RwLock<HashMap<String, Arc<dyn poem_mcp::McpProvider>>>,
}

#[cfg(feature = "mcp")]
impl ProviderLeaseAgentMcpRuntime {
    pub fn new(
        providers: impl IntoIterator<Item = (String, Arc<dyn poem_mcp::McpProvider>)>,
    ) -> Self {
        Self {
            providers: RwLock::new(providers.into_iter().collect()),
        }
    }

    async fn provider(
        &self,
        server_name: &str,
    ) -> Result<Arc<dyn poem_mcp::McpProvider>, McpError> {
        self.providers
            .read()
            .await
            .get(server_name)
            .cloned()
            .ok_or_else(|| McpError::ServerNotFound(server_name.to_string()))
    }
}

#[cfg(feature = "mcp")]
#[async_trait]
impl AgentMcpRuntime for ProviderLeaseAgentMcpRuntime {
    async fn connect(
        &self,
        _agent_id: &str,
        config: &McpServerConfig,
    ) -> Result<AgentMcpServerSnapshot, McpError> {
        let provider = self.provider(&config.name).await?;
        let tools = provider
            .list_tools_metadata()
            .map_err(|error| McpError::ConnectionFailed(error.to_string()))?
            .into_iter()
            .map(|tool| {
                let input_schema = serde_json::from_str(&tool.input_schema).map_err(|error| {
                    McpError::ConnectionFailed(format!(
                        "MCP server {} returned invalid input schema for tool {}: {error}",
                        config.name, tool.name
                    ))
                })?;
                Ok(McpTool {
                    name: tool.name,
                    description: tool.description,
                    input_schema,
                })
            })
            .collect::<Result<Vec<_>, McpError>>()?;
        let resources = provider
            .list_resources()
            .map_err(|error| McpError::ConnectionFailed(error.to_string()))?
            .into_iter()
            .map(|resource| McpResource {
                uri: resource.uri,
                name: resource.name,
                description: resource.description.unwrap_or_default(),
            })
            .collect();
        Ok(AgentMcpServerSnapshot { tools, resources })
    }

    async fn call_tool(
        &self,
        _agent_id: &str,
        server_name: &str,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, McpError> {
        let provider = self.provider(server_name).await?;
        let output = provider
            .call_tool(tool_name, &arguments.to_string())
            .map_err(|error| McpError::ConnectionFailed(error.to_string()))?;
        Ok(serde_json::from_str(&output).unwrap_or(serde_json::Value::String(output)))
    }

    async fn disconnect(&self, _agent_id: &str, server_name: &str) -> Result<(), McpError> {
        let removed = self.providers.write().await.remove(server_name);
        if removed.is_some() {
            Ok(())
        } else {
            Err(McpError::ServerNotFound(server_name.to_string()))
        }
    }
}

/// Agent MCP 初始化器。
pub struct AgentMcpInitializer {
    /// 默认MCP配置。
    default_configs: Vec<McpServerConfig>,
    /// 连接管理器配置。
    connection_config: ConnectionManagerConfig,
    runtime: Arc<dyn AgentMcpRuntime>,
}

impl AgentMcpInitializer {
    /// 创建新的初始化器。
    pub fn new(default_configs: Vec<McpServerConfig>) -> Self {
        Self {
            default_configs,
            connection_config: ConnectionManagerConfig::default(),
            runtime: Arc::new(UnavailableAgentMcpRuntime),
        }
    }

    /// 使用自定义连接配置。
    pub fn with_connection_config(mut self, config: ConnectionManagerConfig) -> Self {
        self.connection_config = config;
        self
    }

    pub fn with_runtime(mut self, runtime: Arc<dyn AgentMcpRuntime>) -> Self {
        self.runtime = runtime;
        self
    }

    /// 使用宿主现有的 MCP provider lease 创建初始化器。
    #[cfg(feature = "mcp")]
    pub fn with_provider_leases(
        default_configs: Vec<McpServerConfig>,
        providers: impl IntoIterator<Item = (String, Arc<dyn poem_mcp::McpProvider>)>,
    ) -> Self {
        Self::new(default_configs)
            .with_runtime(Arc::new(ProviderLeaseAgentMcpRuntime::new(providers)))
    }

    /// 从AgentSpec读取MCP需求。
    pub fn read_mcp_requirements(spec: &serde_json::Value) -> Vec<String> {
        spec.get("mcp_servers")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 检查MCP服务器可用性。
    pub async fn check_availability(
        &self,
        required_servers: &[String],
        available_servers: &[String],
    ) -> McpAvailabilityReport {
        let available: Vec<String> = available_servers
            .iter()
            .filter(|name| required_servers.contains(name))
            .cloned()
            .collect();

        let missing: Vec<String> = required_servers
            .iter()
            .filter(|name| !available_servers.contains(name))
            .cloned()
            .collect();

        let can_init = missing.is_empty() || self.can_auto_initialize(&missing);

        McpAvailabilityReport {
            available,
            missing,
            can_initialize: can_init,
        }
    }

    /// 检查是否可以自动初始化缺失的服务器。
    fn can_auto_initialize(&self, missing: &[String]) -> bool {
        self.runtime.is_available()
            && missing.iter().all(|name| {
                self.default_configs
                    .iter()
                    .any(|config| &config.name == name)
            })
    }

    /// 初始化Agent专属MCP服务器。
    pub async fn initialize_for_agent(
        &self,
        agent_id: &str,
        required_servers: &[String],
    ) -> Result<AgentMcpManager, McpError> {
        let mut manager = AgentMcpManager::with_runtime(
            agent_id,
            self.connection_config.clone(),
            Arc::clone(&self.runtime),
        );

        for server_name in required_servers {
            // 从默认配置中查找
            let config = self
                .default_configs
                .iter()
                .find(|c| &c.name == server_name)
                .cloned();

            let config = config.ok_or_else(|| {
                warn!(
                    "MCP server {} not found in default configs for agent {}",
                    server_name, agent_id
                );
                McpError::ServerNotFound(server_name.clone())
            })?;
            manager.add_server(config).await?;
        }

        info!(
            "Initialized {} MCP servers for agent {}",
            manager.server_count(),
            agent_id
        );
        Ok(manager)
    }
}

impl Default for AgentMcpInitializer {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

/// MCP可用性报告。
#[derive(Debug, Clone)]
pub struct McpAvailabilityReport {
    /// 可用的服务器列表。
    pub available: Vec<String>,
    /// 缺失的服务器列表。
    pub missing: Vec<String>,
    /// 是否可以初始化。
    pub can_initialize: bool,
}

/// Agent MCP 管理器。
///
/// 每个Agent拥有独立的MCP服务器连接。
pub struct AgentMcpManager {
    /// Agent ID。
    agent_id: String,
    /// 服务器连接映射。
    servers: Arc<RwLock<HashMap<String, AgentMcpConnection>>>,
    server_count: AtomicUsize,
    /// 连接配置。
    config: ConnectionManagerConfig,
    runtime: Arc<dyn AgentMcpRuntime>,
}

/// Agent MCP 连接。
#[derive(Debug)]
struct AgentMcpConnection {
    /// 服务器配置。
    config: McpServerConfig,
    /// 连接状态。
    state: ServerState,
    /// 工具列表。
    tools: Vec<McpTool>,
    /// 资源列表。
    resources: Vec<McpResource>,
    /// 最后活动时间。
    last_activity: Option<std::time::Instant>,
}

impl AgentMcpManager {
    /// 创建新的Agent MCP管理器。
    pub fn new(agent_id: &str, config: ConnectionManagerConfig) -> Self {
        Self::with_runtime(agent_id, config, Arc::new(UnavailableAgentMcpRuntime))
    }

    pub fn with_runtime(
        agent_id: &str,
        config: ConnectionManagerConfig,
        runtime: Arc<dyn AgentMcpRuntime>,
    ) -> Self {
        Self {
            agent_id: agent_id.to_string(),
            servers: Arc::new(RwLock::new(HashMap::new())),
            server_count: AtomicUsize::new(0),
            config,
            runtime,
        }
    }

    /// 添加MCP服务器。
    pub async fn add_server(&mut self, config: McpServerConfig) -> Result<(), McpError> {
        let name = config.name.clone();

        if self.server_count.load(Ordering::Acquire) >= self.config.max_connections {
            return Err(McpError::ConnectionLimitExceeded {
                limit: self.config.max_connections,
            });
        }

        let mut servers = self.servers.write().await;
        if servers.contains_key(&name) {
            return Err(McpError::ServerAlreadyExists(name));
        }

        // 创建连接条目
        let connection = AgentMcpConnection {
            config,
            state: ServerState::Disconnected,
            tools: Vec::new(),
            resources: Vec::new(),
            last_activity: None,
        };

        // 添加到映射
        servers.insert(name.clone(), connection);
        self.server_count.fetch_add(1, Ordering::AcqRel);
        drop(servers);

        // 连接服务器
        self.connect_server(&name).await?;

        Ok(())
    }

    /// 连接服务器。
    async fn connect_server(&self, name: &str) -> Result<(), McpError> {
        let servers = self.servers.read().await;
        let config = servers
            .get(name)
            .ok_or_else(|| McpError::ServerNotFound(name.to_string()))?
            .config
            .clone();

        // 更新状态为连接中
        drop(servers);
        {
            let mut servers = self.servers.write().await;
            if let Some(entry) = servers.get_mut(name) {
                entry.state = ServerState::Connecting;
            }
        }

        let snapshot = match tokio::time::timeout(
            self.config.connect_timeout,
            self.runtime.connect(&self.agent_id, &config),
        )
        .await
        {
            Ok(Ok(snapshot)) => snapshot,
            Ok(Err(error)) => {
                self.mark_failed(name, &error).await;
                return Err(error);
            }
            Err(_) => {
                let error = McpError::TimedOut {
                    operation: "connect".to_string(),
                    server: name.to_string(),
                };
                self.mark_failed(name, &error).await;
                return Err(error);
            }
        };

        // 更新状态为已连接
        {
            let mut servers = self.servers.write().await;
            if let Some(entry) = servers.get_mut(name) {
                entry.state = ServerState::Connected;
                entry.tools = snapshot.tools;
                entry.resources = snapshot.resources;
                entry.last_activity = Some(std::time::Instant::now());
            }
        }

        info!("MCP server {} connected for agent {}", name, self.agent_id);
        Ok(())
    }

    async fn mark_failed(&self, name: &str, error: &McpError) {
        let mut servers = self.servers.write().await;
        if let Some(entry) = servers.get_mut(name) {
            entry.state = ServerState::Failed(error.to_string());
            entry.last_activity = Some(std::time::Instant::now());
        }
    }

    /// 移除服务器。
    pub async fn remove_server(&self, name: &str) -> Result<(), McpError> {
        let mut servers = self.servers.write().await;

        if let Some(entry) = servers.remove(name) {
            self.server_count.fetch_sub(1, Ordering::AcqRel);
            let was_connected = entry.state == ServerState::Connected;
            drop(servers);
            if was_connected {
                tokio::time::timeout(
                    self.config.request_timeout,
                    self.runtime.disconnect(&self.agent_id, name),
                )
                .await
                .map_err(|_| McpError::TimedOut {
                    operation: "disconnect".to_string(),
                    server: name.to_string(),
                })??;
            }
            info!("MCP server {} removed from agent {}", name, self.agent_id);
        }

        Ok(())
    }

    /// 获取服务器状态。
    pub async fn get_server_status(&self, name: &str) -> Option<ServerStatus> {
        let servers = self.servers.read().await;
        servers.get(name).map(|entry| ServerStatus {
            name: name.to_string(),
            state: entry.state.clone(),
            last_activity: entry.last_activity,
            tool_count: entry.tools.len(),
            resource_count: entry.resources.len(),
        })
    }

    /// 获取所有服务器状态。
    pub async fn get_all_statuses(&self) -> Vec<ServerStatus> {
        let servers = self.servers.read().await;
        servers
            .iter()
            .map(|(name, entry)| ServerStatus {
                name: name.clone(),
                state: entry.state.clone(),
                last_activity: entry.last_activity,
                tool_count: entry.tools.len(),
                resource_count: entry.resources.len(),
            })
            .collect()
    }

    /// 获取所有工具。
    pub async fn get_all_tools(&self) -> Vec<McpTool> {
        let servers = self.servers.read().await;
        servers
            .values()
            .filter(|entry| entry.state == ServerState::Connected)
            .flat_map(|entry| entry.tools.clone())
            .collect()
    }

    /// 调用工具。
    pub async fn call_tool(
        &self,
        server_name: &str,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, McpError> {
        let servers = self.servers.read().await;
        let entry = servers
            .get(server_name)
            .ok_or_else(|| McpError::ServerNotFound(server_name.to_string()))?;

        if entry.state != ServerState::Connected {
            return Err(McpError::NotConnected(server_name.to_string()));
        }

        // 检查工具是否存在
        entry
            .tools
            .iter()
            .find(|t| &t.name == tool_name)
            .ok_or_else(|| McpError::ToolNotFound(tool_name.to_string()))?;
        drop(servers);

        let result = tokio::time::timeout(
            self.config.request_timeout,
            self.runtime
                .call_tool(&self.agent_id, server_name, tool_name, arguments),
        )
        .await
        .map_err(|_| McpError::TimedOut {
            operation: format!("call_tool:{tool_name}"),
            server: server_name.to_string(),
        })??;
        let mut servers = self.servers.write().await;
        if let Some(entry) = servers.get_mut(server_name) {
            entry.last_activity = Some(std::time::Instant::now());
        }
        Ok(result)
    }

    /// 获取服务器数量。
    pub fn server_count(&self) -> usize {
        self.server_count.load(Ordering::Acquire)
    }

    /// 检查是否有已连接的服务器。
    pub async fn has_connected_servers(&self) -> bool {
        let servers = self.servers.read().await;
        servers
            .values()
            .any(|entry| entry.state == ServerState::Connected)
    }

    /// 断开所有连接。
    pub async fn disconnect_all(&self) {
        let connected = {
            let servers = self.servers.read().await;
            servers
                .iter()
                .filter(|(_, entry)| entry.state == ServerState::Connected)
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>()
        };
        for name in connected {
            let result = tokio::time::timeout(
                self.config.request_timeout,
                self.runtime.disconnect(&self.agent_id, &name),
            )
            .await;
            let mut servers = self.servers.write().await;
            if let Some(entry) = servers.get_mut(&name) {
                entry.state = match result {
                    Ok(Ok(())) => ServerState::Disconnected,
                    Ok(Err(error)) => ServerState::Failed(error.to_string()),
                    Err(_) => ServerState::Failed(
                        McpError::TimedOut {
                            operation: "disconnect".to_string(),
                            server: name.clone(),
                        }
                        .to_string(),
                    ),
                };
                entry.last_activity = Some(std::time::Instant::now());
            }
        }
    }
}

/// MCP Provider 实例。
pub enum McpProviderInstance {
    /// Agent作用域。
    AgentScoped {
        agent_id: String,
        manager: AgentMcpManager,
    },
    /// 共享作用域。
    Shared {
        /// 共享管理器使用字符串标识
        shared_manager_id: String,
    },
}

impl McpProviderInstance {
    /// 获取所有工具。
    pub async fn get_tools(&self) -> Result<Vec<McpTool>, McpError> {
        match self {
            Self::AgentScoped { manager, .. } => Ok(manager.get_all_tools().await),
            Self::Shared { shared_manager_id } => {
                Err(McpError::NotConnected(shared_manager_id.clone()))
            }
        }
    }

    /// 调用工具。
    pub async fn call_tool(
        &self,
        server_name: &str,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, McpError> {
        match self {
            Self::AgentScoped { manager, .. } => {
                manager.call_tool(server_name, tool_name, arguments).await
            }
            Self::Shared { .. } => Err(McpError::NotConnected("shared".to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct RecordingRuntime {
        connects: AtomicUsize,
        calls: AtomicUsize,
        disconnects: AtomicUsize,
    }

    #[async_trait]
    impl AgentMcpRuntime for RecordingRuntime {
        async fn connect(
            &self,
            _agent_id: &str,
            config: &McpServerConfig,
        ) -> Result<AgentMcpServerSnapshot, McpError> {
            self.connects.fetch_add(1, Ordering::SeqCst);
            Ok(AgentMcpServerSnapshot {
                tools: vec![McpTool {
                    name: format!("{}_echo", config.name),
                    description: "echo arguments".to_string(),
                    input_schema: serde_json::json!({"type": "object"}),
                }],
                resources: vec![McpResource {
                    uri: format!("mcp://{}/status", config.name),
                    name: "status".to_string(),
                    description: "server status".to_string(),
                }],
            })
        }

        async fn call_tool(
            &self,
            agent_id: &str,
            server_name: &str,
            tool_name: &str,
            arguments: &serde_json::Value,
        ) -> Result<serde_json::Value, McpError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::json!({
                "agent_id": agent_id,
                "server": server_name,
                "tool": tool_name,
                "arguments": arguments,
            }))
        }

        async fn disconnect(&self, _agent_id: &str, _server_name: &str) -> Result<(), McpError> {
            self.disconnects.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct HangingRuntime;

    #[async_trait]
    impl AgentMcpRuntime for HangingRuntime {
        async fn connect(
            &self,
            _agent_id: &str,
            _config: &McpServerConfig,
        ) -> Result<AgentMcpServerSnapshot, McpError> {
            std::future::pending().await
        }

        async fn call_tool(
            &self,
            _agent_id: &str,
            _server_name: &str,
            _tool_name: &str,
            _arguments: &serde_json::Value,
        ) -> Result<serde_json::Value, McpError> {
            std::future::pending().await
        }

        async fn disconnect(&self, _agent_id: &str, _server_name: &str) -> Result<(), McpError> {
            std::future::pending().await
        }
    }

    fn server_config(name: &str) -> McpServerConfig {
        McpServerConfig {
            name: name.to_string(),
            transport_type: "stdio".to_string(),
            command: Some("fixture-server".to_string()),
            args: None,
            env: None,
        }
    }

    #[test]
    fn test_mcp_initializer_new() {
        let initializer = AgentMcpInitializer::default();
        assert!(initializer.default_configs.is_empty());
    }

    #[test]
    fn test_read_mcp_requirements() {
        let spec = serde_json::json!({
            "mcp_servers": ["filesystem", "git"]
        });
        let requirements = AgentMcpInitializer::read_mcp_requirements(&spec);
        assert_eq!(requirements, vec!["filesystem", "git"]);
    }

    #[test]
    fn test_read_mcp_requirements_empty() {
        let spec = serde_json::json!({});
        let requirements = AgentMcpInitializer::read_mcp_requirements(&spec);
        assert!(requirements.is_empty());
    }

    #[test]
    fn test_availability_report() {
        let report = McpAvailabilityReport {
            available: vec!["filesystem".to_string()],
            missing: vec!["git".to_string()],
            can_initialize: false,
        };
        assert_eq!(report.available.len(), 1);
        assert_eq!(report.missing.len(), 1);
    }

    #[tokio::test]
    async fn test_agent_mcp_manager_new() {
        let manager = AgentMcpManager::new("test-agent", ConnectionManagerConfig::default());
        assert_eq!(manager.agent_id, "test-agent");
        assert_eq!(manager.server_count(), 0);
    }

    #[tokio::test]
    async fn default_runtime_fails_closed_without_fabricating_tools() {
        let initializer = AgentMcpInitializer::new(vec![server_config("filesystem")]);
        let error = initializer
            .initialize_for_agent("agent-default", &["filesystem".to_string()])
            .await
            .err()
            .expect("default runtime must fail closed");

        assert!(matches!(error, McpError::RuntimeUnavailable));
    }

    #[tokio::test]
    async fn availability_requires_an_available_runtime() {
        let required = vec!["filesystem".to_string()];
        let unavailable = AgentMcpInitializer::new(vec![server_config("filesystem")]);
        let unavailable_report = unavailable.check_availability(&required, &[]).await;
        assert!(!unavailable_report.can_initialize);

        let available = AgentMcpInitializer::new(vec![server_config("filesystem")])
            .with_runtime(Arc::new(RecordingRuntime::default()));
        let available_report = available.check_availability(&required, &[]).await;
        assert!(available_report.can_initialize);
    }

    #[tokio::test]
    async fn shared_provider_fails_closed_instead_of_returning_empty_tools() {
        let provider = McpProviderInstance::Shared {
            shared_manager_id: "shared-runtime".to_string(),
        };

        assert!(matches!(
            provider.get_tools().await.unwrap_err(),
            McpError::NotConnected(name) if name == "shared-runtime"
        ));
    }

    #[tokio::test]
    async fn missing_required_server_fails_closed() {
        let initializer = AgentMcpInitializer::default();
        let error = initializer
            .initialize_for_agent("agent-missing", &["missing".to_string()])
            .await
            .err()
            .expect("missing required server must fail closed");

        assert!(matches!(error, McpError::ServerNotFound(name) if name == "missing"));
    }

    #[tokio::test]
    async fn injected_runtime_connects_lists_calls_and_disconnects() {
        let runtime = Arc::new(RecordingRuntime::default());
        let initializer = AgentMcpInitializer::new(vec![server_config("filesystem")])
            .with_runtime(runtime.clone());
        let manager = initializer
            .initialize_for_agent("agent-real", &["filesystem".to_string()])
            .await
            .unwrap();

        assert_eq!(manager.server_count(), 1);
        assert!(manager.has_connected_servers().await);
        let tools = manager.get_all_tools().await;
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "filesystem_echo");
        let result = manager
            .call_tool(
                "filesystem",
                "filesystem_echo",
                &serde_json::json!({"value": "hello"}),
            )
            .await
            .unwrap();
        assert_eq!(result["agent_id"], "agent-real");
        assert_eq!(result["arguments"]["value"], "hello");

        manager.disconnect_all().await;
        assert!(!manager.has_connected_servers().await);
        assert_eq!(runtime.connects.load(Ordering::SeqCst), 1);
        assert_eq!(runtime.calls.load(Ordering::SeqCst), 1);
        assert_eq!(runtime.disconnects.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn provider_lease_runtime_reuses_connected_provider_without_second_handshake() {
        let mut registry = poem_mcp::McpRegistry::new(poem_mcp::AuthPolicy::default());
        registry.tools.push(poem_mcp::McpTool::new(
            "echo",
            "echo input",
            r#"{"type":"object"}"#,
        ));
        registry.permission_gate = registry
            .permission_gate
            .clone()
            .with_tool_rule("echo", poem_mcp::McpPermissionMode::Allow);
        registry.resources.push(
            poem_mcp::McpResource::new("mcp://fixture/status", "status", "text/plain", "ok")
                .with_description("fixture status"),
        );
        let provider: Arc<dyn poem_mcp::McpProvider> =
            Arc::new(poem_mcp::FixtureMcpProvider::new(registry));
        let initializer = AgentMcpInitializer::with_provider_leases(
            vec![server_config("fixture")],
            [("fixture".to_string(), provider)],
        );

        let manager = initializer
            .initialize_for_agent("agent-lease", &["fixture".to_string()])
            .await
            .unwrap();
        assert!(manager.has_connected_servers().await);
        assert_eq!(manager.get_all_tools().await[0].name, "echo");
        assert_eq!(
            manager
                .get_server_status("fixture")
                .await
                .unwrap()
                .resource_count,
            1
        );
        let output = manager
            .call_tool("fixture", "echo", &serde_json::json!({"value": "ok"}))
            .await
            .unwrap();
        assert!(output.as_str().unwrap().contains("mcp_tool_call name=echo"));

        manager.disconnect_all().await;
        assert!(!manager.has_connected_servers().await);
    }

    #[tokio::test]
    async fn connection_timeout_marks_server_failed() {
        let config = ConnectionManagerConfig {
            connect_timeout: std::time::Duration::from_millis(5),
            ..ConnectionManagerConfig::default()
        };
        let mut manager =
            AgentMcpManager::with_runtime("agent-timeout", config, Arc::new(HangingRuntime));
        let error = manager.add_server(server_config("slow")).await.unwrap_err();

        assert!(matches!(
            error,
            McpError::TimedOut { operation, server }
                if operation == "connect" && server == "slow"
        ));
        assert!(matches!(
            manager.get_server_status("slow").await.unwrap().state,
            ServerState::Failed(reason) if reason.contains("timed out")
        ));
        assert!(manager.get_all_tools().await.is_empty());
        assert_eq!(
            manager
                .get_server_status("slow")
                .await
                .unwrap()
                .resource_count,
            0
        );
        assert!(!manager.has_connected_servers().await);
    }

    #[tokio::test]
    async fn connection_limit_and_duplicate_names_fail_closed() {
        let runtime = Arc::new(RecordingRuntime::default());
        let config = ConnectionManagerConfig {
            max_connections: 1,
            ..ConnectionManagerConfig::default()
        };
        let mut manager = AgentMcpManager::with_runtime("agent-limit", config, runtime);
        manager.add_server(server_config("one")).await.unwrap();

        assert!(matches!(
            manager.add_server(server_config("two")).await.unwrap_err(),
            McpError::ConnectionLimitExceeded { limit: 1 }
        ));
        assert_eq!(manager.server_count(), 1);

        let runtime = Arc::new(RecordingRuntime::default());
        let mut duplicate_manager = AgentMcpManager::with_runtime(
            "agent-duplicate",
            ConnectionManagerConfig::default(),
            runtime,
        );
        duplicate_manager
            .add_server(server_config("same"))
            .await
            .unwrap();
        assert!(matches!(
            duplicate_manager
                .add_server(server_config("same"))
                .await
                .unwrap_err(),
            McpError::ServerAlreadyExists(name) if name == "same"
        ));
    }
}
