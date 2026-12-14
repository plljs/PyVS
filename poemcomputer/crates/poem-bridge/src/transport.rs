//! 桥接传输层。
//!
//! 为桥接通信实现 SSE、WebSocket 和混合传输。

use crate::error::{BridgeError, BridgeResult};
use async_trait::async_trait;
use futures::StreamExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, broadcast, mpsc};

/// 传输事件。
#[derive(Debug, Clone)]
pub enum TransportEvent {
    /// 已连接。
    Connected,
    /// 已断开。
    Disconnected {
        /// 原因。
        reason: Option<String>,
    },
    /// 已接收消息。
    Message {
        /// 消息内容。
        content: String,
    },
    /// 发生错误。
    Error {
        /// 错误消息。
        message: String,
    },
}

/// 桥接传输 trait。
#[async_trait]
pub trait BridgeTransport: Send + Sync {
    /// 连接到传输层。
    async fn connect(&mut self) -> BridgeResult<()>;

    /// 断开传输层连接。
    async fn disconnect(&mut self) -> BridgeResult<()>;

    /// 发送消息。
    async fn send(&mut self, message: &str) -> BridgeResult<()>;

    /// 接收事件。
    fn events(&self) -> broadcast::Receiver<TransportEvent>;

    /// 检查是否已连接。
    fn is_connected(&self) -> bool;

    /// 获取最后的序列号。
    fn last_sequence(&self) -> u64;
}

/// SSE 传输配置。
#[derive(Debug, Clone)]
pub struct SseTransportConfig {
    /// SSE 端点 URL。
    pub url: String,
    /// 授权令牌。
    pub token: Option<String>,
    /// 断开时重新连接。
    pub auto_reconnect: bool,
    /// 最大重连次数。
    pub max_reconnect_attempts: u32,
    /// 重连延迟基数。
    pub reconnect_delay_base: Duration,
    /// 连接超时。
    pub timeout: Duration,
}

impl Default for SseTransportConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            token: None,
            auto_reconnect: true,
            max_reconnect_attempts: 10,
            reconnect_delay_base: Duration::from_secs(1),
            timeout: Duration::from_secs(30),
        }
    }
}

/// SSE 传输实现。
pub struct SseTransport {
    config: SseTransportConfig,
    connected: Arc<AtomicBool>,
    last_sequence: Arc<AtomicU64>,
    event_sender: broadcast::Sender<TransportEvent>,
    cancel_tx: Mutex<Option<mpsc::Sender<()>>>,
}

impl SseTransport {
    /// 创建新的 SSE 传输。
    pub fn new(config: SseTransportConfig) -> Self {
        let (event_sender, _) = broadcast::channel(100);
        Self {
            config,
            connected: Arc::new(AtomicBool::new(false)),
            last_sequence: Arc::new(AtomicU64::new(0)),
            event_sender,
            cancel_tx: Mutex::new(None),
        }
    }

    /// 从行中解析 SSE 事件字段。
    fn parse_event_field(line: &str) -> Option<(String, String)> {
        if line.is_empty() {
            return None;
        }

        let colon_pos = line.find(':')?;
        let field = line[..colon_pos].to_string();
        let value = if line.len() > colon_pos + 1 {
            let rest = &line[colon_pos + 1..];
            // 处理冒号后的前导空格
            rest.strip_prefix(' ').unwrap_or(rest).to_string()
        } else {
            String::new()
        };

        Some((field, value))
    }

    /// 从事件 ID 提取序列号。
    fn extract_sequence(id: &str) -> Option<u64> {
        // 格式为“seq-{number}”或纯数字
        if let Some(stripped) = id.strip_prefix("seq-") {
            stripped.parse().ok()
        } else {
            id.parse().ok()
        }
    }
}

#[async_trait]
impl BridgeTransport for SseTransport {
    async fn connect(&mut self) -> BridgeResult<()> {
        if self.connected.load(Ordering::SeqCst) {
            return Ok(());
        }

        // 创建取消通道
        let (cancel_tx, mut cancel_rx) = mpsc::channel::<()>(1);
        *self.cancel_tx.lock().await = Some(cancel_tx);

        let url = self.config.url.clone();
        let token = self.config.token.clone();
        let timeout = self.config.timeout;
        let event_sender = self.event_sender.clone();
        let last_sequence = self.last_sequence.clone();
        let connected = self.connected.clone();
        let auto_reconnect = self.config.auto_reconnect;
        let max_reconnect_attempts = self.config.max_reconnect_attempts;
        let mut reconnect_delay_base = self.config.reconnect_delay_base;

        // 启动 SSE 读取任务
        tokio::spawn(async move {
            let client = reqwest::Client::builder()
                .timeout(timeout)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());

            let mut retry_count = 0u32;
            let mut current_event_id = String::new();

            loop {
                // 检查是否取消
                if cancel_rx.try_recv().is_ok() {
                    tracing::info!("SSE transport cancelled");
                    break;
                }

                // 构建请求
                let mut request = client.get(&url);
                if let Some(ref t) = token {
                    request = request.bearer_auth(t);
                }

                // 添加 Last-Event-ID 标头以支持重连
                if !current_event_id.is_empty() {
                    request = request.header("Last-Event-ID", &current_event_id);
                }

                match request.send().await {
                    Ok(response) => {
                        if !response.status().is_success() {
                            let status = response.status().as_u16();
                            let _ = event_sender.send(TransportEvent::Error {
                                message: format!("SSE connection failed with status {}", status),
                            });
                            break;
                        }

                        // 标记为已连接
                        connected.store(true, Ordering::SeqCst);
                        retry_count = 0;
                        let _ = event_sender.send(TransportEvent::Connected);
                        tracing::info!("SSE transport connected to {}", url);

                        // 读取 SSE 流
                        let mut stream = response.bytes_stream();
                        let mut event_data = String::new();
                        let mut event_type = String::new();
                        let mut buffer = String::new();

                        while let Some(chunk_result) = stream.next().await {
                            // 检查是否取消
                            if cancel_rx.try_recv().is_ok() {
                                tracing::info!("SSE stream cancelled");
                                break;
                            }

                            match chunk_result {
                                Ok(bytes) => {
                                    buffer.push_str(&String::from_utf8_lossy(&bytes));

                                    // 处理完整行
                                    while let Some(newline_pos) = buffer.find('\n') {
                                        let line = buffer[..newline_pos].trim_end_matches('\r');
                                        let line = line.to_string();
                                        buffer = buffer[newline_pos + 1..].to_string();

                                        if let Some((field, value)) = Self::parse_event_field(&line)
                                        {
                                            match field.as_str() {
                                                "id" => {
                                                    current_event_id = value.clone();
                                                    if let Some(seq) =
                                                        Self::extract_sequence(&value)
                                                    {
                                                        last_sequence.store(seq, Ordering::SeqCst);
                                                    }
                                                }
                                                "event" => {
                                                    event_type = value;
                                                }
                                                "data" => {
                                                    if !event_data.is_empty() {
                                                        event_data.push('\n');
                                                    }
                                                    event_data.push_str(&value);
                                                }
                                                "retry" => {
                                                    // 解析重试超时时间（毫秒）
                                                    if let Ok(ms) = value.parse::<u64>() {
                                                        reconnect_delay_base =
                                                            Duration::from_millis(ms);
                                                    }
                                                }
                                                _ => {}
                                            }
                                        } else if line.is_empty() {
                                            // 空行表示分发事件
                                            if !event_data.is_empty() {
                                                tracing::debug!(
                                                    "SSE received message: {} bytes",
                                                    event_data.len()
                                                );
                                                let _ =
                                                    event_sender.send(TransportEvent::Message {
                                                        content: event_data.clone(),
                                                    });
                                            }
                                            event_data.clear();
                                            event_type.clear();
                                        }
                                    }
                                }
                                Err(e) => {
                                    tracing::error!("SSE read error: {}", e);
                                    break;
                                }
                            }
                        }

                        // 标记为已断开
                        connected.store(false, Ordering::SeqCst);
                        let _ = event_sender.send(TransportEvent::Disconnected { reason: None });
                        tracing::info!("SSE stream ended");
                    }
                    Err(e) => {
                        tracing::error!("SSE connection error: {}", e);
                        retry_count += 1;

                        if retry_count > max_reconnect_attempts {
                            let _ = event_sender.send(TransportEvent::Error {
                                message: format!(
                                    "Max retries ({}) exceeded: {}",
                                    max_reconnect_attempts, e
                                ),
                            });
                            break;
                        }

                        if !auto_reconnect {
                            let _ = event_sender.send(TransportEvent::Disconnected {
                                reason: Some(format!("Connection failed: {}", e)),
                            });
                            break;
                        }

                        // 指数退避
                        let delay = reconnect_delay_base * (1 << std::cmp::min(retry_count, 5));
                        tracing::info!(
                            "Reconnecting in {:?} (attempt {}/{})",
                            delay,
                            retry_count,
                            max_reconnect_attempts
                        );
                        tokio::time::sleep(delay).await;
                    }
                }
            }

            // 退出时确保处于断开状态
            connected.store(false, Ordering::SeqCst);
        });

        Ok(())
    }

    async fn disconnect(&mut self) -> BridgeResult<()> {
        let mut cancel_guard = self.cancel_tx.lock().await;
        if let Some(tx) = cancel_guard.take() {
            let _ = tx.send(()).await;
        }
        self.connected.store(false, Ordering::SeqCst);
        let _ = self.event_sender.send(TransportEvent::Disconnected {
            reason: Some("Client disconnect".to_string()),
        });
        tracing::info!("SSE transport disconnected");
        Ok(())
    }

    async fn send(&mut self, _message: &str) -> BridgeResult<()> {
        // SSE 是只读的，双向通信请使用 HybridTransport
        Err(BridgeError::Transport(
            "SSE transport is read-only, use HybridTransport or WebSocketTransport for sending"
                .to_string(),
        ))
    }

    fn events(&self) -> broadcast::Receiver<TransportEvent> {
        self.event_sender.subscribe()
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    fn last_sequence(&self) -> u64 {
        self.last_sequence.load(Ordering::SeqCst)
    }
}

/// WebSocket 传输配置。
#[derive(Debug, Clone)]
pub struct WebSocketTransportConfig {
    /// WebSocket URL（ws:// 或 wss://）。
    pub url: String,
    /// 授权令牌。
    pub token: Option<String>,
    /// Ping 间隔。
    pub ping_interval: Duration,
    /// Pong 超时。
    pub pong_timeout: Duration,
    /// 连接超时。
    pub connect_timeout: Duration,
}

impl Default for WebSocketTransportConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            token: None,
            ping_interval: Duration::from_secs(30),
            pong_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(30),
        }
    }
}

/// 使用 tokio-tungstenite 的 WebSocket 传输实现。
pub struct WebSocketTransport {
    config: WebSocketTransportConfig,
    connected: Arc<AtomicBool>,
    event_sender: broadcast::Sender<TransportEvent>,
    write_tx: Mutex<Option<mpsc::Sender<String>>>,
    cancel_tx: Mutex<Option<mpsc::Sender<()>>>,
}

impl WebSocketTransport {
    /// 创建新的 WebSocket 传输。
    pub fn new(config: WebSocketTransportConfig) -> Self {
        let (event_sender, _) = broadcast::channel(100);
        Self {
            config,
            connected: Arc::new(AtomicBool::new(false)),
            event_sender,
            write_tx: Mutex::new(None),
            cancel_tx: Mutex::new(None),
        }
    }
}

#[async_trait]
impl BridgeTransport for WebSocketTransport {
    async fn connect(&mut self) -> BridgeResult<()> {
        if self.connected.load(Ordering::SeqCst) {
            return Ok(());
        }

        let url = self.config.url.clone();
        let token = self.config.token.clone();
        let ping_interval = self.config.ping_interval;
        let pong_timeout = self.config.pong_timeout;
        let event_sender = self.event_sender.clone();
        let connected = self.connected.clone();

        // 创建通道
        let (write_tx, mut write_rx) = mpsc::channel::<String>(100);
        let (cancel_tx, mut cancel_rx) = mpsc::channel::<()>(1);

        *self.write_tx.lock().await = Some(write_tx);
        *self.cancel_tx.lock().await = Some(cancel_tx);

        tokio::spawn(async move {
            use tokio_tungstenite::{
                connect_async_with_config, tungstenite::protocol::WebSocketConfig,
            };

            let ws_url = match url.parse::<url::Url>() {
                Ok(u) => u,
                Err(e) => {
                    let _ = event_sender.send(TransportEvent::Error {
                        message: format!("Invalid WebSocket URL: {}", e),
                    });
                    return;
                }
            };

            // 配置 WebSocket
            let config = WebSocketConfig {
                max_message_size: Some(10 * 1024 * 1024), // 10MB
                max_frame_size: Some(5 * 1024 * 1024),    // 5MB
                ..Default::default()
            };

            // 构建带授权标头的请求
            let request = {
                use tokio_tungstenite::tungstenite::handshake::client::Request;
                let mut builder = Request::builder()
                    .uri(ws_url.as_str())
                    .method("GET")
                    .header("Host", ws_url.host_str().unwrap_or("localhost"))
                    .header("Connection", "Upgrade")
                    .header("Upgrade", "websocket")
                    .header("Sec-WebSocket-Version", "13")
                    .header(
                        "Sec-WebSocket-Key",
                        tokio_tungstenite::tungstenite::handshake::client::generate_key(),
                    );

                if let Some(ref t) = token {
                    builder = builder.header("Authorization", format!("Bearer {}", t));
                }

                match builder.body(()) {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = event_sender.send(TransportEvent::Error {
                            message: format!("Failed to build WebSocket request: {}", e),
                        });
                        return;
                    }
                }
            };

            // 建立连接
            let ws_result = connect_async_with_config(request, Some(config), false).await;

            let (ws_stream, _) = match ws_result {
                Ok(r) => r,
                Err(e) => {
                    let _ = event_sender.send(TransportEvent::Error {
                        message: format!("WebSocket connection failed: {}", e),
                    });
                    return;
                }
            };

            connected.store(true, Ordering::SeqCst);
            let _ = event_sender.send(TransportEvent::Connected);
            tracing::info!("WebSocket transport connected to {}", url);

            use futures::SinkExt;
            use tokio_tungstenite::tungstenite::Message;

            let (mut ws_sender, mut ws_receiver) = ws_stream.split();
            let mut last_pong = std::time::Instant::now();

            loop {
                tokio::select! {
                    // 检查是否取消
                    _ = cancel_rx.recv() => {
                        tracing::info!("WebSocket transport cancelled");
                        break;
                    }

                    // 处理传入消息
                    msg = ws_receiver.next() => {
                        match msg {
                            Some(Ok(Message::Text(text))) => {
                                let _ = event_sender.send(TransportEvent::Message { content: text });
                            }
                            Some(Ok(Message::Binary(data))) => {
                                // 尽可能将二进制作为 UTF-8 文本处理
                                if let Ok(text) = String::from_utf8(data) {
                                    let _ = event_sender.send(TransportEvent::Message { content: text });
                                }
                            }
                            Some(Ok(Message::Ping(data))) => {
                                // 使用 pong 响应
                                let _ = ws_sender.send(Message::Pong(data)).await;
                            }
                            Some(Ok(Message::Pong(_))) => {
                                last_pong = std::time::Instant::now();
                            }
                            Some(Ok(Message::Close(_))) => {
                                tracing::info!("WebSocket closed by server");
                                break;
                            }
                            Some(Err(e)) => {
                                tracing::error!("WebSocket receive error: {}", e);
                                break;
                            }
                            None => {
                                tracing::info!("WebSocket stream ended");
                                break;
                            }
                            _ => {}
                        }
                    }

                    // 处理传出消息
                    msg = write_rx.recv() => {
                        match msg {
                            Some(text) => {
                                if let Err(e) = ws_sender.send(Message::Text(text)).await {
                                    tracing::error!("WebSocket send error: {}", e);
                                    break;
                                }
                            }
                            None => {
                                tracing::info!("Write channel closed");
                                break;
                            }
                        }
                    }

                    // 定期发送 ping
                    _ = tokio::time::sleep(ping_interval) => {
                        if last_pong.elapsed() > pong_timeout {
                            tracing::error!("WebSocket pong timeout");
                            let _ = event_sender.send(TransportEvent::Error {
                                message: "Pong timeout".to_string(),
                            });
                            break;
                        }
                        if let Err(e) = ws_sender.send(Message::Ping(vec![])).await {
                            tracing::error!("WebSocket ping error: {}", e);
                            break;
                        }
                    }
                }
            }

            // 关闭连接
            let _ = ws_sender.send(Message::Close(None)).await;
            connected.store(false, Ordering::SeqCst);
            let _ = event_sender.send(TransportEvent::Disconnected { reason: None });
            tracing::info!("WebSocket transport disconnected");
        });

        Ok(())
    }

    async fn disconnect(&mut self) -> BridgeResult<()> {
        let mut cancel_guard = self.cancel_tx.lock().await;
        if let Some(tx) = cancel_guard.take() {
            let _ = tx.send(()).await;
        }
        *self.write_tx.lock().await = None;
        self.connected.store(false, Ordering::SeqCst);
        let _ = self.event_sender.send(TransportEvent::Disconnected {
            reason: Some("Client disconnect".to_string()),
        });
        tracing::info!("WebSocket transport disconnected");
        Ok(())
    }

    async fn send(&mut self, message: &str) -> BridgeResult<()> {
        let write_guard = self.write_tx.lock().await;
        if let Some(ref tx) = *write_guard {
            tx.send(message.to_string())
                .await
                .map_err(|e| BridgeError::Transport(format!("Send failed: {}", e)))?;
            Ok(())
        } else {
            Err(BridgeError::Transport("Not connected".to_string()))
        }
    }

    fn events(&self) -> broadcast::Receiver<TransportEvent> {
        self.event_sender.subscribe()
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    fn last_sequence(&self) -> u64 {
        0 // WebSocket doesn't use sequence numbers
    }
}

/// 混合传输：使用 SSE 接收、HTTP POST 发送。
pub struct HybridTransport {
    sse: SseTransport,
    post_url: String,
    token: Option<String>,
    client: reqwest::Client,
}

impl HybridTransport {
    /// 创建新的混合传输。
    pub fn new(sse_config: SseTransportConfig, post_url: String, token: Option<String>) -> Self {
        Self {
            sse: SseTransport::new(sse_config),
            post_url,
            token,
            client: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl BridgeTransport for HybridTransport {
    async fn connect(&mut self) -> BridgeResult<()> {
        self.sse.connect().await
    }

    async fn disconnect(&mut self) -> BridgeResult<()> {
        self.sse.disconnect().await
    }

    async fn send(&mut self, message: &str) -> BridgeResult<()> {
        let mut request = self
            .client
            .post(&self.post_url)
            .header("Content-Type", "application/json")
            .body(message.to_string());

        if let Some(ref token) = self.token {
            request = request.bearer_auth(token);
        }

        let response = request
            .send()
            .await
            .map_err(|e| BridgeError::Transport(format!("POST failed: {}", e)))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(BridgeError::Transport(format!(
                "POST failed with status {}: {}",
                status, body
            )));
        }

        Ok(())
    }

    fn events(&self) -> broadcast::Receiver<TransportEvent> {
        self.sse.events()
    }

    fn is_connected(&self) -> bool {
        self.sse.is_connected()
    }

    fn last_sequence(&self) -> u64 {
        self.sse.last_sequence()
    }
}

/// 用于配置的传输类型。
#[derive(Debug, Clone)]
pub enum TransportType {
    /// SSE 传输。
    Sse(SseTransportConfig),
    /// WebSocket 传输。
    WebSocket(WebSocketTransportConfig),
    /// 混合传输。
    Hybrid {
        sse: SseTransportConfig,
        post_url: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sse_transport_creation() {
        let config = SseTransportConfig {
            url: "https://example.com/events".to_string(),
            token: Some("test-token".to_string()),
            ..Default::default()
        };
        let transport = SseTransport::new(config);
        assert!(!transport.is_connected());
    }

    #[test]
    fn test_websocket_transport_creation() {
        let config = WebSocketTransportConfig {
            url: "wss://example.com/ws".to_string(),
            token: Some("test-token".to_string()),
            ..Default::default()
        };
        let transport = WebSocketTransport::new(config);
        assert!(!transport.is_connected());
    }

    #[test]
    fn test_hybrid_transport_creation() {
        let sse_config = SseTransportConfig {
            url: "https://example.com/events".to_string(),
            ..Default::default()
        };
        let transport = HybridTransport::new(
            sse_config,
            "https://example.com/post".to_string(),
            Some("test-token".to_string()),
        );
        assert!(!transport.is_connected());
    }

    #[test]
    fn test_parse_event_field() {
        assert_eq!(
            SseTransport::parse_event_field("data: hello world"),
            Some(("data".to_string(), "hello world".to_string()))
        );
        assert_eq!(
            SseTransport::parse_event_field("id: 123"),
            Some(("id".to_string(), "123".to_string()))
        );
        assert_eq!(
            SseTransport::parse_event_field("event:message"),
            Some(("event".to_string(), "message".to_string()))
        );
    }

    #[test]
    fn test_extract_sequence() {
        assert_eq!(SseTransport::extract_sequence("seq-123"), Some(123));
        assert_eq!(SseTransport::extract_sequence("456"), Some(456));
        assert_eq!(SseTransport::extract_sequence("invalid"), None);
    }
}
