//! WebSocket Relay for upstream proxy.
//!
//! 借鉴 PoemAI TypeScript 项目的 relay.ts 实现。
//! 使用 CONNECT-over-WebSocket 协议进行代理转发。

use crate::ProxyError;
use futures_util::{SinkExt, StreamExt};
use poem_i18n::{t, t_with_params};
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

type ClientSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// WebSocket 消息类型。
#[derive(Debug, Clone)]
pub enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
}

/// WebSocket 连接状态。
#[derive(Debug, Clone)]
pub struct WsConnectionState {
    /// 是否已关闭。
    pub closed: bool,
}

impl WsConnectionState {
    pub fn new() -> Self {
        Self { closed: false }
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn close(&mut self) {
        self.closed = true;
    }
}

impl Default for WsConnectionState {
    fn default() -> Self {
        Self::new()
    }
}

/// WebSocket 客户端配置。
#[derive(Debug, Clone)]
pub struct WsClientConfig {
    /// WebSocket URL。
    pub url: String,
    /// 超时时间。
    pub timeout: std::time::Duration,
    /// 心跳间隔。
    pub heartbeat_interval: std::time::Duration,
    /// 最大帧大小。
    pub max_frame_size: usize,
}

impl Default for WsClientConfig {
    fn default() -> Self {
        Self {
            url: "ws://localhost:8080".to_string(),
            timeout: std::time::Duration::from_secs(30),
            heartbeat_interval: std::time::Duration::from_secs(30),
            max_frame_size: 1 << 20, // 1 MB
        }
    }
}

/// WebSocket 客户端。
///
/// 用于建立到代理服务器的 WebSocket 连接并转发数据。
pub struct WsClient {
    /// 配置。
    config: WsClientConfig,
    /// 已完成握手的 WebSocket 连接。
    socket: Option<Arc<TokioMutex<ClientSocket>>>,
    /// 连接状态。
    state: WsConnectionState,
    closed: Arc<AtomicBool>,
    /// 代理端点和 CONNECT 目标使用的统一网络 Sandbox 门控。
    network_guard: Option<poem_sandbox::NetworkGuard>,
}

impl WsClient {
    /// 创建新的 WebSocket 客户端。
    pub fn new(config: WsClientConfig) -> Self {
        Self {
            config,
            socket: None,
            state: WsConnectionState::new(),
            closed: Arc::new(AtomicBool::new(false)),
            network_guard: None,
        }
    }

    /// 设置代理连接和 CONNECT 目标使用的统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: poem_sandbox::NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    fn check_url(&self, url: &str) -> Result<(), ProxyError> {
        let Some(network_guard) = self.network_guard.as_ref() else {
            return Ok(());
        };
        network_guard.check_url(url).map_err(|error| {
            ProxyError::Unavailable(t_with_params(
                "proxy.ws.sandboxDeniedProxy",
                &[("error", &error.to_string())],
            ))
        })
    }

    fn check_connect_target(&self, target: &str) -> Result<(), ProxyError> {
        let host = target
            .rsplit_once(':')
            .map(|(host, _)| host.trim_matches(['[', ']']))
            .unwrap_or(target)
            .trim();
        if host.is_empty() {
            return Err(ProxyError::ProtocolError(
                t("proxy.ws.connectTargetHostEmpty").into(),
            ));
        }
        let Some(network_guard) = self.network_guard.as_ref() else {
            return Ok(());
        };
        network_guard.check_domain(host).map_err(|error| {
            ProxyError::Unavailable(t_with_params(
                "proxy.ws.sandboxDeniedConnectTarget",
                &[("error", &error.to_string())],
            ))
        })
    }

    /// 连接到代理服务器。
    ///
    /// 执行 ws/wss 握手并建立 WebSocket 连接。
    pub async fn connect(&mut self) -> Result<(), ProxyError> {
        self.check_url(&self.config.url)?;
        parse_ws_url(&self.config.url)?;
        let connect = tokio_tungstenite::connect_async(&self.config.url);
        let (socket, _) = tokio::time::timeout(self.config.timeout, connect)
            .await
            .map_err(|_| ProxyError::Timeout)?
            .map_err(|error| {
                ProxyError::ConnectionFailed(t_with_params(
                    "proxy.ws.handshakeFailed",
                    &[("error", &error.to_string())],
                ))
            })?;

        self.socket = Some(Arc::new(TokioMutex::new(socket)));
        self.state.closed = false;
        self.closed.store(false, Ordering::Release);
        tracing::info!(
            "{}",
            t_with_params("proxy.ws.clientConnected", &[("url", &self.config.url)])
        );

        Ok(())
    }

    /// 发送 CONNECT 请求。
    ///
    /// `target` 是目标地址（格式: "host:port"）。
    pub async fn send_connect(&mut self, target: &str) -> Result<(), ProxyError> {
        self.check_connect_target(target)?;
        if !self.is_connected() {
            return Err(ProxyError::Unavailable(t("proxy.ws.notConnected").into()));
        }

        let connect_request = format!("CONNECT {} HTTP/1.1\r\nHost: {}\r\n\r\n", target, target);
        self.send_message(Message::Text(connect_request.into()))
            .await?;
        let response = String::from_utf8(self.recv().await?).map_err(|error| {
            ProxyError::ProtocolError(t_with_params(
                "proxy.ws.connectResponseNotUtf8",
                &[("error", &error.to_string())],
            ))
        })?;

        // 检查响应码
        if !response.contains("200") && !response.contains("201") {
            return Err(ProxyError::ProtocolError(t_with_params(
                "proxy.ws.connectResponseError",
                &[("response", response.trim())],
            )));
        }

        tracing::debug!(
            "{}",
            t_with_params("proxy.ws.connectSuccess", &[("response", response.trim())])
        );
        Ok(())
    }

    /// 发送数据到代理。
    ///
    /// `data` 是要发送的数据。
    pub async fn send(&mut self, data: &[u8]) -> Result<(), ProxyError> {
        if data.len() > self.config.max_frame_size {
            return Err(ProxyError::ProtocolError(t_with_params(
                "proxy.ws.frameSizeExceeded",
                &[
                    ("size", &data.len().to_string()),
                    ("max", &self.config.max_frame_size.to_string()),
                ],
            )));
        }
        if !self.is_connected() {
            return Err(ProxyError::Unavailable(t("proxy.ws.notConnected").into()));
        }
        self.send_message(Message::Binary(data.to_vec())).await
    }

    /// 从代理接收数据。
    ///
    /// 返回接收到的数据。
    pub async fn recv(&mut self) -> Result<Vec<u8>, ProxyError> {
        if !self.is_connected() {
            return Err(ProxyError::Unavailable(t("proxy.ws.notConnected").into()));
        }

        let socket = self
            .socket
            .as_ref()
            .cloned()
            .ok_or_else(|| ProxyError::Unavailable(t("proxy.ws.notConnected").into()))?;
        loop {
            let next = {
                let mut socket = socket.lock().await;
                tokio::time::timeout(self.config.timeout, socket.next())
                    .await
                    .map_err(|_| ProxyError::Timeout)?
            };
            match next {
                Some(Ok(Message::Text(text))) => return self.validate_received(text.into_bytes()),
                Some(Ok(Message::Binary(data))) => return self.validate_received(data),
                Some(Ok(Message::Ping(payload))) => {
                    self.send_message(Message::Pong(payload)).await?;
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => {
                    self.mark_closed();
                    return Ok(Vec::new());
                }
                Some(Ok(Message::Frame(_))) => {}
                Some(Err(error)) => {
                    self.mark_closed();
                    return Err(ProxyError::ConnectionFailed(t_with_params(
                        "proxy.ws.readFailed",
                        &[("error", &error.to_string())],
                    )));
                }
            }
        }
    }

    async fn send_message(&self, message: Message) -> Result<(), ProxyError> {
        let socket = self
            .socket
            .as_ref()
            .cloned()
            .ok_or_else(|| ProxyError::Unavailable(t("proxy.ws.notConnected").into()))?;
        let mut socket = socket.lock().await;
        tokio::time::timeout(self.config.timeout, socket.send(message))
            .await
            .map_err(|_| ProxyError::Timeout)?
            .map_err(|error| {
                ProxyError::ConnectionFailed(t_with_params(
                    "proxy.ws.writeFailed",
                    &[("error", &error.to_string())],
                ))
            })
    }

    fn validate_received(&self, data: Vec<u8>) -> Result<Vec<u8>, ProxyError> {
        if data.len() > self.config.max_frame_size {
            return Err(ProxyError::ProtocolError(t_with_params(
                "proxy.ws.messageSizeExceeded",
                &[
                    ("size", &data.len().to_string()),
                    ("max", &self.config.max_frame_size.to_string()),
                ],
            )));
        }
        Ok(data)
    }

    fn mark_closed(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// 检查是否已连接。
    pub fn is_connected(&self) -> bool {
        self.socket.is_some() && !self.closed.load(Ordering::Acquire)
    }

    /// 关闭连接。
    pub async fn close(&mut self) {
        if let Some(socket) = self.socket.take() {
            let mut socket = socket.lock().await;
            let _ = socket.close(None).await;
        }
        self.state.close();
        self.mark_closed();
        tracing::info!("{}", t("proxy.ws.connectionClosed"));
    }

    /// 启动心跳（后台任务）。
    pub fn spawn_heartbeat(&self) -> tokio::task::JoinHandle<()> {
        let interval = self.config.heartbeat_interval;
        let socket = self.socket.clone();
        let closed = self.closed.clone();

        tokio::spawn(async move {
            let mut timer = tokio::time::interval(interval);
            loop {
                timer.tick().await;
                if closed.load(Ordering::Acquire) {
                    break;
                }
                let Some(socket) = socket.as_ref() else { break };
                if socket
                    .lock()
                    .await
                    .send(Message::Ping(Vec::new()))
                    .await
                    .is_err()
                {
                    closed.store(true, Ordering::Release);
                    break;
                }
            }
        })
    }
}

/// 解析 WebSocket URL。
///
/// 支持 ws://、wss:// 协议。
fn parse_ws_url(url: &str) -> Result<(String, u16), ProxyError> {
    let url = url.trim();

    // 验证协议
    if !url.starts_with("ws://") && !url.starts_with("wss://") {
        return Err(ProxyError::ProtocolError(t_with_params(
            "proxy.ws.unsupportedProtocol",
            &[("url", url)],
        )));
    }

    // 提取主机和端口
    let host_port = url
        .strip_prefix("ws://")
        .or_else(|| url.strip_prefix("wss://"))
        .ok_or_else(|| ProxyError::ProtocolError(t("proxy.ws.invalidUrlFormat").into()))?;

    // 默认端口
    let default_port = if url.starts_with("wss://") { 443 } else { 80 };

    // 处理路径部分
    let host_port = host_port.split('/').next().unwrap_or(host_port);

    let parts: Vec<&str> = host_port.split(':').collect();
    let host = parts[0].to_string();
    let port = if parts.len() > 1 {
        parts[1]
            .parse::<u16>()
            .map_err(|_| ProxyError::ProtocolError(t("proxy.ws.invalidPort").into()))?
    } else {
        default_port
    };

    Ok((host, port))
}

/// WebSocket 服务器配置。
#[derive(Debug, Clone)]
pub struct WsServerConfig {
    /// 监听地址。
    pub listen_addr: String,
    /// 监听端口。
    pub port: u16,
    /// 最大并发连接数。
    pub max_connections: usize,
    /// 超时时间。
    pub timeout: std::time::Duration,
}

impl Default for WsServerConfig {
    fn default() -> Self {
        Self {
            listen_addr: "0.0.0.0".to_string(),
            port: 8080,
            max_connections: 100,
            timeout: std::time::Duration::from_secs(300),
        }
    }
}

/// WebSocket 服务器。
///
/// 接受来自客户端的 WebSocket 连接并转发流量。
pub struct WsServer {
    /// 配置。
    config: WsServerConfig,
    /// 活跃连接。
    connections: Arc<TokioMutex<HashMap<String, WsConnectionState>>>,
}

impl WsServer {
    /// 创建新的 WebSocket 服务器。
    pub fn new(config: WsServerConfig) -> Self {
        Self {
            config,
            connections: Arc::new(TokioMutex::new(HashMap::new())),
        }
    }

    /// 启动服务器。
    pub async fn start(&self) -> Result<tokio::net::TcpListener, ProxyError> {
        let addr = format!("{}:{}", self.config.listen_addr, self.config.port);
        let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| {
            ProxyError::ConnectionFailed(t_with_params(
                "proxy.ws.bindFailed",
                &[("error", &e.to_string())],
            ))
        })?;

        tracing::info!(
            "{}",
            t_with_params("proxy.ws.serverStarted", &[("addr", &addr)])
        );
        Ok(listener)
    }

    /// 停止服务器。
    pub async fn stop(&self) {
        let mut connections = self.connections.lock().await;
        connections.clear();
        tracing::info!("{}", t("proxy.ws.serverStopped"));
    }

    /// 处理客户端连接。
    pub async fn handle_client(&self, stream: tokio::net::TcpStream) {
        let client_id = match stream.peer_addr() {
            Ok(addr) => addr.to_string(),
            Err(_) => "unknown".to_string(),
        };
        tracing::debug!(
            "{}",
            t_with_params("proxy.ws.newClientConnected", &[("clientId", &client_id)])
        );

        {
            let mut conns = self.connections.lock().await;
            if conns.len() >= self.config.max_connections {
                tracing::warn!(
                    "{}",
                    t_with_params("proxy.ws.rejectMaxConnections", &[("clientId", &client_id)])
                );
                return;
            }
            conns.insert(client_id.clone(), WsConnectionState::new());
        }
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
            max_message_size: Some(1 << 20),
            max_frame_size: Some(1 << 20),
            ..Default::default()
        };
        let upgraded = tokio::time::timeout(
            self.config.timeout,
            tokio_tungstenite::accept_async_with_config(stream, Some(config)),
        )
        .await;
        if let Ok(Ok(mut socket)) = upgraded {
            loop {
                let next = tokio::time::timeout(self.config.timeout, socket.next()).await;
                match next {
                    Ok(Some(Ok(Message::Text(text)))) => {
                        if socket.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Ok(Some(Ok(Message::Binary(data)))) => {
                        if socket.send(Message::Binary(data)).await.is_err() {
                            break;
                        }
                    }
                    Ok(Some(Ok(Message::Ping(data)))) => {
                        if socket.send(Message::Pong(data)).await.is_err() {
                            break;
                        }
                    }
                    Ok(Some(Ok(Message::Pong(_)))) | Ok(Some(Ok(Message::Frame(_)))) => {}
                    Ok(Some(Ok(Message::Close(_)))) => break,
                    Ok(Some(Err(error))) => {
                        tracing::error!(
                            "{}",
                            t_with_params(
                                "proxy.ws.readError",
                                &[("clientId", &client_id), ("error", &error.to_string())]
                            )
                        );
                        break;
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        } else {
            tracing::warn!(
                "{}",
                t_with_params(
                    "proxy.ws.handshakeFailedOrTimeout",
                    &[("clientId", &client_id)]
                )
            );
        }

        // 清理连接
        {
            let mut conns = self.connections.lock().await;
            conns.remove(&client_id);
        }
    }

    /// 获取统计信息。
    pub async fn stats(&self) -> (usize, usize) {
        let conns = self.connections.lock().await;
        (conns.len(), conns.keys().count())
    }
}

/// 代理环境变量生成器。
///
/// 借鉴 TS PoemAI 的 getUpstreamProxyEnv 函数。
pub struct UpstreamProxyEnv {
    /// 代理 URL。
    proxy_url: String,
    /// CA 证书路径。
    ca_cert_path: Option<String>,
    /// 要绕过的域名列表。
    bypass_domains: Vec<String>,
}

impl UpstreamProxyEnv {
    /// 创建环境变量生成器。
    pub fn new(proxy_url: impl Into<String>) -> Self {
        Self {
            proxy_url: proxy_url.into(),
            ca_cert_path: None,
            bypass_domains: vec![
                "poemai.dev".to_string(),
                "api.openai.com".to_string(),
                "github.com".to_string(),
                "pypi.org".to_string(),
                "crates.io".to_string(),
            ],
        }
    }

    /// 设置 CA 证书路径。
    pub fn with_ca_cert(mut self, path: impl Into<String>) -> Self {
        self.ca_cert_path = Some(path.into());
        self
    }

    /// 添加绕过域名。
    pub fn add_bypass_domain(mut self, domain: impl Into<String>) -> Self {
        self.bypass_domains.push(domain.into());
        self
    }

    /// 生成环境变量映射。
    pub fn generate(&self) -> HashMap<String, String> {
        let mut env = HashMap::new();

        // 代理 URL
        let proxy_host = self.extract_host(&self.proxy_url);
        let proxy_port = self.extract_port(&self.proxy_url);

        env.insert(
            "HTTP_PROXY".to_string(),
            format!("http://{}:{}", proxy_host, proxy_port),
        );
        env.insert(
            "https_proxy".to_string(),
            format!("http://{}:{}", proxy_host, proxy_port),
        );
        env.insert(
            "ALL_PROXY".to_string(),
            format!("socks5://{}:{}", proxy_host, proxy_port),
        );

        // NO_PROXY：不通过代理的域名
        let no_proxy = self.bypass_domains.join(",");
        env.insert("NO_PROXY".to_string(), no_proxy.clone());
        env.insert("no_proxy".to_string(), no_proxy);

        // SSL 证书路径（如果有）
        if let Some(ref path) = self.ca_cert_path {
            env.insert("SSL_CERT_FILE".to_string(), path.clone());
        }

        // API 域名绕过
        env.insert(
            "POEM_API_DOMAINS".to_string(),
            "poemai.dev,api.openai.com".to_string(),
        );

        env
    }

    /// 提取 URL 中的主机名。
    fn extract_host(&self, url: &str) -> String {
        let url = url.trim();
        let scheme_end = if let Some(pos) = url.find("://") {
            pos + 3
        } else {
            0
        };
        let host_part = &url[scheme_end..];
        let host = host_part.split(':').next().unwrap_or(host_part);
        host.replace('/', "").to_string()
    }

    /// 提取 URL 中的端口。
    fn extract_port(&self, url: &str) -> u16 {
        let url = url.trim();
        let scheme_end = if let Some(pos) = url.find("://") {
            pos + 3
        } else {
            0
        };
        let host_part = &url[scheme_end..];
        let parts: Vec<&str> = host_part.split(':').collect();
        if parts.len() >= 2 {
            return parts[1].parse().unwrap_or(80);
        }
        80
    }
}

impl Default for UpstreamProxyEnv {
    fn default() -> Self {
        Self::new("http://localhost:8080")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ws_url_parsing() {
        let (host, port) = parse_ws_url("ws://proxy.example.com:8080").unwrap();
        assert_eq!(host, "proxy.example.com");
        assert_eq!(port, 8080);
    }

    #[test]
    fn test_ws_url_default_port() {
        let (host, port) = parse_ws_url("ws://proxy.example.com").unwrap();
        assert_eq!(host, "proxy.example.com");
        assert_eq!(port, 80);

        let (host, port) = parse_ws_url("wss://secure.example.com").unwrap();
        assert_eq!(host, "secure.example.com");
        assert_eq!(port, 443);
    }

    #[test]
    fn test_ws_url_invalid() {
        assert!(parse_ws_url("ftp://example.com").is_err());
        assert!(parse_ws_url("invalid").is_err());
    }

    #[test]
    fn test_upstream_proxy_env() {
        let env = UpstreamProxyEnv::new("http://proxy.example.com:8080");
        let map = env.generate();

        assert_eq!(map["HTTP_PROXY"], "http://proxy.example.com:8080");
        assert_eq!(map["https_proxy"], "http://proxy.example.com:8080");
        assert_eq!(map["ALL_PROXY"], "socks5://proxy.example.com:8080");
    }

    #[test]
    fn test_upstream_proxy_env_bypass() {
        let env = UpstreamProxyEnv::new("http://proxy.example.com:8080")
            .add_bypass_domain("internal.example.com");
        let map = env.generate();

        assert!(map["NO_PROXY"].contains("internal.example.com"));
    }

    #[test]
    fn test_ws_client_config() {
        let config = WsClientConfig::default();
        assert_eq!(config.url, "ws://localhost:8080");
        assert_eq!(config.timeout, std::time::Duration::from_secs(30));
    }

    #[test]
    fn test_ws_server_config() {
        let config = WsServerConfig::default();
        assert_eq!(config.listen_addr, "0.0.0.0");
        assert_eq!(config.port, 8080);
        assert_eq!(config.max_connections, 100);
    }

    #[test]
    fn test_ws_connection_state() {
        let state = WsConnectionState::new();
        assert!(!state.is_closed());

        let mut state = state;
        state.close();
        assert!(state.is_closed());
    }

    #[tokio::test]
    async fn ws_client_obeys_network_guard_before_tcp_connect() {
        let mut client = WsClient::new(WsClientConfig {
            url: "ws://proxy.example.com:8080".to_string(),
            ..WsClientConfig::default()
        })
        .with_network_guard(
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
                .with_enforcement(true),
        );

        let error = client.connect().await.unwrap_err();
        assert!(
            matches!(error, ProxyError::Unavailable(ref reason) if reason.contains("Sandbox") && reason.contains("denies all network access"))
        );
    }

    #[tokio::test]
    async fn ws_client_obeys_network_guard_for_connect_target() {
        let mut client = WsClient::new(WsClientConfig::default()).with_network_guard(
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowDomains(vec![
                "localhost".to_string(),
            ]))
            .with_enforcement(true),
        );

        let error = client
            .send_connect("blocked.example:443")
            .await
            .unwrap_err();
        assert!(
            matches!(error, ProxyError::Unavailable(ref reason) if reason.contains("CONNECT") && reason.contains("not in allow list"))
        );
    }

    #[tokio::test]
    async fn websocket_client_performs_real_handshake_and_binary_roundtrip() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(message) = socket.next().await {
                match message.unwrap() {
                    Message::Binary(data) => socket.send(Message::Binary(data)).await.unwrap(),
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        });
        let mut client = WsClient::new(WsClientConfig {
            url: format!("ws://{address}/relay"),
            timeout: std::time::Duration::from_secs(2),
            ..WsClientConfig::default()
        });

        client.connect().await.unwrap();
        assert!(client.is_connected());
        client.send(b"roundtrip").await.unwrap();
        assert_eq!(client.recv().await.unwrap(), b"roundtrip");
        client.close().await;
        assert!(!client.is_connected());
        tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn websocket_client_rejects_oversized_frame_before_write() {
        let mut client = WsClient::new(WsClientConfig {
            max_frame_size: 4,
            ..WsClientConfig::default()
        });
        client.socket = None;
        client.closed.store(false, Ordering::Release);

        let error = client.send(b"12345").await.unwrap_err();
        assert!(matches!(error, ProxyError::ProtocolError(_)));
    }

    #[test]
    fn test_extract_host_port() {
        let env = UpstreamProxyEnv::new("http://proxy.example.com:8080");
        assert_eq!(
            env.extract_host("http://proxy.example.com:8080"),
            "proxy.example.com"
        );
        assert_eq!(env.extract_port("http://proxy.example.com:8080"), 8080);
    }
}
