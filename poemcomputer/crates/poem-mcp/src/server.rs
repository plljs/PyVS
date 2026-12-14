//! MCP 服务器生命周期管理。
//!
//! 本模块对齐 TS `services/mcp/` 的服务器管理，提供服务器状态、连接和事件处理。
//! 新增传输层集成，支持真实服务器连接和断开。

use crate::{
    McpElicitationHandler, McpElicitationHookRuntime, McpElicitationResponder, McpError,
    McpJsonRpcWireRequest, McpJsonRpcWireResponse,
    transport::{TransportConfig, TransportConnection, TransportType},
};
use poem_i18n::{t, t_with_params};
use poem_sandbox::NetworkGuard;
use std::collections::HashMap;

/// 服务器状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    /// 未连接。
    Disconnected,
    /// 连接中。
    Connecting,
    /// 已连接。
    Connected,
    /// 初始化中。
    Initializing,
    /// 就绪。
    Ready,
    /// 错误。
    Error(String),
    /// 已关闭。
    Closed,
}

/// 服务器配置。
///
/// `Debug` 为手写实现：`env` 与 `headers` 只显示 key，value 一律显示为 `<redacted>`。
#[derive(Clone)]
pub struct McpServerConfig {
    /// 服务器名称。
    pub name: String,
    /// 传输类型（stdio/sse/streamable_http）。
    pub transport: String,
    /// 命令（stdio 模式）。
    pub command: Option<String>,
    /// 参数（stdio 模式）。
    pub args: Vec<String>,
    /// URL（SSE/HTTP 模式）。
    pub url: Option<String>,
    /// 环境变量。
    pub env: HashMap<String, String>,
    /// 超时时间（秒）。
    pub timeout_secs: u64,
    /// 是否启用。
    pub enabled: bool,
    /// 远程传输（SSE/StreamableHttp/WebSocket）附加的请求头，例如 Authorization。
    pub headers: HashMap<String, String>,
    /// 远程传输的网络守卫（SSRF 防护）。为 None 时与 `configured_mcp_provider` 一致，
    /// 等价于 `NetworkGuard::new(AllowAll)`，不会比 registry 路径更严格。
    pub network_guard: Option<NetworkGuard>,
}

impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpServerConfig")
            .field("name", &self.name)
            .field("transport", &self.transport)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("url", &self.url)
            .field("env", &RedactedMap(&self.env))
            .field("timeout_secs", &self.timeout_secs)
            .field("enabled", &self.enabled)
            .field("headers", &RedactedMap(&self.headers))
            .field("network_guard", &self.network_guard)
            .finish()
    }
}

/// Debug 辅助类型：保留 key，隐藏 value。
pub(crate) struct RedactedMap<'a>(pub(crate) &'a HashMap<String, String>);

impl std::fmt::Debug for RedactedMap<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut keys: Vec<&String> = self.0.keys().collect();
        keys.sort();
        formatter
            .debug_map()
            .entries(keys.into_iter().map(|key| (key, "<redacted>")))
            .finish()
    }
}

impl McpServerConfig {
    /// 创建 stdio 服务器配置。
    pub fn stdio(name: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transport: "stdio".to_string(),
            command: Some(command.into()),
            args: Vec::new(),
            url: None,
            env: HashMap::new(),
            timeout_secs: 30,
            enabled: true,
            headers: HashMap::new(),
            network_guard: None,
        }
    }

    /// 创建 SSE 服务器配置。
    pub fn sse(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transport: "sse".to_string(),
            command: None,
            args: Vec::new(),
            url: Some(url.into()),
            env: HashMap::new(),
            timeout_secs: 30,
            enabled: true,
            headers: HashMap::new(),
            network_guard: None,
        }
    }

    /// 创建 streamable HTTP 服务器配置。
    pub fn streamable_http(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transport: "streamable_http".to_string(),
            command: None,
            args: Vec::new(),
            url: Some(url.into()),
            env: HashMap::new(),
            timeout_secs: 30,
            enabled: true,
            headers: HashMap::new(),
            network_guard: None,
        }
    }

    /// 创建 WebSocket 服务器配置。
    pub fn websocket(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transport: "websocket".to_string(),
            command: None,
            args: Vec::new(),
            url: Some(url.into()),
            env: HashMap::new(),
            timeout_secs: 30,
            enabled: true,
            headers: HashMap::new(),
            network_guard: None,
        }
    }

    /// 设置参数。
    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.args = args;
        self
    }

    /// 设置环境变量。
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// 设置超时。
    pub fn with_timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    /// 设置远程传输请求头（例如 `Authorization`）。
    pub fn with_headers(mut self, headers: HashMap<String, String>) -> Self {
        self.headers = headers;
        self
    }

    /// 设置远程传输网络守卫（SSRF 防护）。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

/// 服务器事件。
#[derive(Debug, Clone)]
pub enum ServerEvent {
    /// 状态变更。
    StateChanged {
        /// 旧状态。
        old: ServerState,
        /// 新状态。
        new: ServerState,
    },
    /// 工具列表变更。
    ToolsChanged,
    /// 资源变更。
    ResourceChanged {
        /// 资源 URI。
        uri: String,
    },
    /// 日志消息。
    LogMessage {
        /// 日志级别。
        level: String,
        /// 消息。
        message: String,
    },
    /// 进度通知。
    Progress {
        /// 进度 token。
        token: String,
        /// 当前进度。
        progress: u64,
        /// 总量。
        total: Option<u64>,
    },
}

/// MCP 服务器实例。
///
/// 新增传输连接支持，用于真实服务器通信。
#[derive(Debug)]
pub struct McpServerInstance {
    /// 配置。
    pub config: McpServerConfig,
    /// 当前状态。
    pub state: ServerState,
    /// 已注册的工具名。
    pub tools: Vec<String>,
    /// 已注册的资源 URI。
    pub resources: Vec<String>,
    /// 已注册的 prompt 名。
    pub prompts: Vec<String>,
    /// 事件历史。
    pub events: Vec<ServerEvent>,
    /// 传输连接。
    transport: Option<TransportConnection>,
}

impl McpServerInstance {
    /// 创建服务器实例。
    pub fn new(config: McpServerConfig) -> Self {
        Self {
            config,
            state: ServerState::Disconnected,
            tools: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            events: Vec::new(),
            transport: None,
        }
    }

    /// 连接到服务器。
    ///
    /// 根据配置建立传输连接。
    pub fn connect(&mut self) -> Result<(), String> {
        if self.state != ServerState::Disconnected {
            return Err(t("mcp.serverAlreadyConnected").to_string());
        }

        self.set_state(ServerState::Connecting);

        let transport_config = TransportConfig {
            transport_type: match self.config.transport.as_str() {
                "stdio" => TransportType::Stdio,
                "sse" => TransportType::Sse,
                "streamable_http" => TransportType::StreamableHttp,
                "websocket" => TransportType::WebSocket,
                _ => {
                    self.set_state(ServerState::Error(t_with_params(
                        "mcp.unknownTransportType",
                        &[],
                    )));
                    return Err(t_with_params("mcp.unknownTransportType", &[]));
                }
            },
            command: self.config.command.clone(),
            args: self.config.args.clone(),
            url: self.config.url.clone(),
            env: self.config.env.clone(),
            working_directory: None,
            timeout: std::time::Duration::from_secs(self.config.timeout_secs),
            auto_reconnect: true,
            headers: self.config.headers.clone(),
            max_buffer_size: 1000,
            network_guard: self.config.network_guard.clone(),
            metadata_change_callback: None,
            notification_callback: None,
        };

        let mut transport = TransportConnection::new(transport_config);
        let result = (|| {
            transport.connect()?;
            self.set_state(ServerState::Initializing);
            let request_id =
                i64::try_from(transport.next_request_id()).map_err(|_| McpError::InvalidInput {
                    reason: "MCP request ID exceeded the JSON-RPC integer range".into(),
                })?;
            let initialize = transport.send_wire_request(McpJsonRpcWireRequest::new(
                request_id,
                "initialize",
                Some(serde_json::json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {
                        "name": self.config.name,
                        "version": env!("CARGO_PKG_VERSION")
                    }
                })),
            ))?;
            if let Some(error) = initialize.error {
                return Err(McpError::InvalidInput {
                    reason: format!("MCP initialize failed: {}", error.message),
                });
            }
            let protocol_version = initialize
                .result
                .as_ref()
                .and_then(|result| result.get("protocolVersion"))
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| McpError::InvalidInput {
                    reason: "MCP initialize response is missing protocolVersion".into(),
                })?;
            if !crate::SUPPORTED_PROTOCOLS.contains(&protocol_version) {
                return Err(McpError::InvalidInput {
                    reason: format!("Unsupported MCP protocol version: {protocol_version}"),
                });
            }
            transport.send_notification(crate::McpJsonRpcWireNotification::new(
                "notifications/initialized",
                None,
            ))?;
            Ok(())
        })();

        match result {
            Ok(()) => {
                self.transport = Some(transport);
                self.set_state(ServerState::Ready);
                Ok(())
            }
            Err(error) => {
                let _ = transport.close();
                let message = error.to_string();
                self.set_state(ServerState::Error(message.clone()));
                Err(message)
            }
        }
    }

    /// 断开连接。
    pub fn disconnect(&mut self) -> Result<(), String> {
        if let Some(mut transport) = self.transport.take() {
            transport.close().map_err(|e| e.to_string())?;
        }
        self.set_state(ServerState::Disconnected);
        Ok(())
    }

    /// 是否已连接到传输层。
    pub fn has_transport(&self) -> bool {
        self.transport.is_some()
    }

    /// 通过服务器传输发送标准 JSON-RPC 请求，并处理 server-to-client elicitation。
    ///
    /// `request` 是要发送给 MCP server 的标准 JSON-RPC 请求；`elicitation_handler`
    /// 负责处理等待响应期间 server 主动发起的 elicitation request/notification。
    pub fn send_jsonrpc_request_with_elicitation_dispatch<R, H>(
        &mut self,
        request: McpJsonRpcWireRequest,
        elicitation_handler: &mut McpElicitationHandler<R, H>,
    ) -> Result<McpJsonRpcWireResponse, McpError>
    where
        R: McpElicitationResponder,
        H: McpElicitationHookRuntime,
    {
        let transport = self.transport.as_mut().ok_or(McpError::NotConnected)?;
        transport.send_jsonrpc_request_with_elicitation_dispatch(
            &self.config.name,
            request,
            elicitation_handler,
        )
    }

    /// 设置状态。
    pub fn set_state(&mut self, new_state: ServerState) {
        let old = self.state.clone();
        self.events.push(ServerEvent::StateChanged {
            old,
            new: new_state.clone(),
        });
        self.state = new_state;
    }

    /// 是否就绪。
    pub fn is_ready(&self) -> bool {
        self.state == ServerState::Ready
    }

    /// 是否已连接。
    pub fn is_connected(&self) -> bool {
        matches!(
            self.state,
            ServerState::Connected | ServerState::Initializing | ServerState::Ready
        )
    }

    /// 添加工具。
    pub fn add_tool(&mut self, name: impl Into<String>) {
        self.tools.push(name.into());
    }

    /// 添加资源。
    pub fn add_resource(&mut self, uri: impl Into<String>) {
        self.resources.push(uri.into());
    }

    /// 添加 prompt。
    pub fn add_prompt(&mut self, name: impl Into<String>) {
        self.prompts.push(name.into());
    }

    /// 记录日志事件。
    pub fn log(&mut self, level: impl Into<String>, message: impl Into<String>) {
        self.events.push(ServerEvent::LogMessage {
            level: level.into(),
            message: message.into(),
        });
    }
}

/// MCP 服务器管理器。
#[derive(Debug, Default)]
pub struct McpServerManager {
    /// 服务器实例。
    pub servers: HashMap<String, McpServerInstance>,
}

impl McpServerManager {
    /// 创建服务器管理器。
    pub fn new() -> Self {
        Self {
            servers: HashMap::new(),
        }
    }

    /// 添加服务器。
    pub fn add_server(&mut self, config: McpServerConfig) -> bool {
        let name = config.name.clone();
        if self.servers.contains_key(&name) {
            return false;
        }
        self.servers.insert(name, McpServerInstance::new(config));
        true
    }

    /// 移除服务器。
    pub fn remove_server(&mut self, name: &str) -> bool {
        self.servers.remove(name).is_some()
    }

    /// 获取服务器。
    pub fn get_server(&self, name: &str) -> Option<&McpServerInstance> {
        self.servers.get(name)
    }

    /// 获取可变服务器。
    pub fn get_server_mut(&mut self, name: &str) -> Option<&mut McpServerInstance> {
        self.servers.get_mut(name)
    }

    /// 获取所有就绪的服务器。
    pub fn ready_servers(&self) -> Vec<&McpServerInstance> {
        self.servers.values().filter(|s| s.is_ready()).collect()
    }

    /// 获取所有已启用的服务器。
    pub fn enabled_servers(&self) -> Vec<&McpServerInstance> {
        self.servers.values().filter(|s| s.config.enabled).collect()
    }

    /// 服务器数量。
    pub fn len(&self) -> usize {
        self.servers.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ElicitationResult, FnElicitationResponder, McpJsonRpcWireRequest,
        NoopElicitationHookRuntime,
    };
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn server_instance_state() {
        let config = McpServerConfig::stdio("test", "mcp-server");
        let mut server = McpServerInstance::new(config);
        assert_eq!(server.state, ServerState::Disconnected);
        server.set_state(ServerState::Connected);
        assert!(server.is_connected());
        server.set_state(ServerState::Ready);
        assert!(server.is_ready());
    }

    #[test]
    fn server_manager_add_remove() {
        let mut manager = McpServerManager::new();
        let config = McpServerConfig::stdio("test", "mcp-server");
        assert!(manager.add_server(config));
        assert!(!manager.add_server(McpServerConfig::stdio("test", "other")));
        assert_eq!(manager.len(), 1);
        assert!(manager.remove_server("test"));
        assert!(manager.is_empty());
    }

    #[test]
    fn server_config_builder() {
        let config = McpServerConfig::stdio("test", "mcp")
            .with_args(vec!["--verbose".to_string()])
            .with_env("DEBUG", "1")
            .with_timeout(60);
        assert_eq!(config.command, Some("mcp".to_string()));
        assert_eq!(config.args, vec!["--verbose"]);
        assert_eq!(config.env.get("DEBUG"), Some(&"1".to_string()));
    }

    #[test]
    fn server_events() {
        let config = McpServerConfig::stdio("test", "mcp");
        let mut server = McpServerInstance::new(config);
        server.set_state(ServerState::Connected);
        server.log("info", "connected");
        assert_eq!(server.events.len(), 2);
    }

    /// 校验服务器连接状态管理。
    ///
    /// 测试服务器连接和断开的状态转换。
    #[test]
    fn server_connect_disconnect_state() {
        let config = McpServerConfig::stdio("test", "echo");
        let server = McpServerInstance::new(config);
        assert_eq!(server.state, ServerState::Disconnected);
        assert!(!server.has_transport());

        // 注意：实际连接测试需要真实的 MCP 服务器
        // 这里只测试状态管理逻辑
    }

    #[test]
    fn server_connect_rejects_unsupported_initialize_version() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = std::env::temp_dir().join(format!(
            "poem-mcp-server-bad-init-{}-{}.py",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &script_path,
            r#"import json,sys
request=json.loads(sys.stdin.readline())
print(json.dumps({"jsonrpc":"2.0","id":request["id"],"result":{"protocolVersion":"2099-01-01","capabilities":{},"serverInfo":{"name":"bad-version","version":"1"}}}),flush=True)
"#,
        )
        .unwrap();

        let mut server = McpServerInstance::new(
            McpServerConfig::stdio("bad-version", python)
                .with_args(vec![script_path.to_string_lossy().to_string()]),
        );
        let result = server.connect();
        assert!(result.is_err());
        assert!(matches!(server.state, ServerState::Error(_)));
        assert!(!server.has_transport());
        let _ = fs::remove_file(script_path);
    }

    /// 校验服务器配置传输类型。
    ///
    /// 测试不同传输类型的配置。
    #[test]
    fn server_config_transport_types() {
        let stdio_config = McpServerConfig::stdio("test", "mcp");
        assert_eq!(stdio_config.transport, "stdio");

        let sse_config = McpServerConfig::sse("test", "http://localhost:8080");
        assert_eq!(sse_config.transport, "sse");
        assert_eq!(sse_config.url, Some("http://localhost:8080".to_string()));
    }

    /// 校验 server 实例标准 JSON-RPC 调用会贯通 stdio transport 的 elicitation 分发。
    #[test]
    fn server_instance_dispatches_stdio_elicitation_during_jsonrpc_request() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_stdio_elicitation_server();
        let config = McpServerConfig::stdio("server-instance", python)
            .with_args(vec![script_path.to_string_lossy().to_string()]);
        let mut server = McpServerInstance::new(config);
        server.connect().unwrap();
        assert_eq!(server.state, ServerState::Ready);

        let mut handler = crate::McpElicitationHandler::new(
            FnElicitationResponder::new(|request| {
                assert_eq!(request.server_name, "server-instance");
                assert_eq!(request.request_id, "elicit-server-layer");
                Ok(ElicitationResult::accept(Some(json!({"approved":true}))))
            }),
            NoopElicitationHookRuntime,
        );

        let response = server
            .send_jsonrpc_request_with_elicitation_dispatch(
                McpJsonRpcWireRequest::new("client-server-layer", "tools/call", Some(json!({}))),
                &mut handler,
            )
            .unwrap();

        assert_eq!(response.id.as_stable_string(), "client-server-layer");
        assert_eq!(
            response.result,
            Some(json!({
                "elicitationAction": "accept",
                "elicitationContent": {"approved": true}
            }))
        );

        server.disconnect().unwrap();
        let _ = fs::remove_file(script_path);
    }

    /// 查找可用 Python 命令。
    fn find_python_command() -> Option<String> {
        ["python", "py"].into_iter().find_map(|command| {
            Command::new(command)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
                .filter(|status| status.success())
                .map(|_| command.to_string())
        })
    }

    /// 写入测试用 stdio MCP server 脚本。
    fn write_temp_stdio_elicitation_server() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "poem-mcp-server-elicit-{}-{}.py",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            r#"
import json
import sys

initialize_request = json.loads(sys.stdin.readline())
print(json.dumps({
    "jsonrpc": "2.0",
    "id": initialize_request["id"],
    "result": {
        "protocolVersion": "2025-06-18",
        "capabilities": {},
        "serverInfo": {"name": "elicitation-fixture", "version": "1"}
    }
}), flush=True)
initialized_notification = json.loads(sys.stdin.readline())
assert initialized_notification["method"] == "notifications/initialized"
client_request = json.loads(sys.stdin.readline())
print(json.dumps({
    "jsonrpc": "2.0",
    "id": "elicit-server-layer",
    "method": "elicitation/create",
    "params": {
        "message": "Server layer input",
        "requestedSchema": {"type": "object"}
    },
}), flush=True)
elicitation_response = json.loads(sys.stdin.readline())
print(json.dumps({
    "jsonrpc": "2.0",
    "id": client_request["id"],
    "result": {
        "elicitationAction": elicitation_response["result"]["action"],
        "elicitationContent": elicitation_response["result"].get("content"),
    },
}), flush=True)
"#,
        )
        .unwrap();
        path
    }
}

#[cfg(test)]
mod redaction_tests {
    use super::*;

    #[test]
    fn server_config_debug_hides_header_and_env_values() {
        let config = McpServerConfig::streamable_http("s", "https://h.test/mcp")
            .with_headers(HashMap::from([(
                "Authorization".into(),
                "Bearer SECRETVAL".into(),
            )]))
            .with_env("API_KEY", "ENVSECRET");
        let debug = format!("{config:?}");
        assert!(debug.contains("Authorization"));
        assert!(debug.contains("API_KEY"));
        assert!(!debug.contains("SECRETVAL"));
        assert!(!debug.contains("ENVSECRET"));
        assert!(debug.contains("<redacted>"));
    }
}
