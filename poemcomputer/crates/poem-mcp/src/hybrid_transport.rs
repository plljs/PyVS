//! Hybrid Transport 实现。
//!
//! 使用 WebSocket 进行读取，HTTP POST 进行写入。
//! 对齐 TS `HybridTransport.ts` 的实现。
//!
//! ## 架构
//!
//! Hybrid transport 解决 WebSocket 写入时的并发 Firestore 写入冲突问题：
//! - 读取：通过 WebSocket 实时接收服务端推送的消息
//! - 写入：通过 HTTP POST 序列化发送，避免并发写入冲突
//!
//! ## 流程
//!
//! write(stream_event) ─┐
//!                      │ (100ms timer)
//!                      ▼
//! write(other) ───────► uploader.enqueue()
//!                      │
//!                      ▼ (SerialBatchEventUploader)
//!                      writeBatch()
//!                      │
//!                      ▼ postOnce()
//!                      │
//!                      └─► HTTP POST (单个 in-flight)
//!
//! stream_event 消息会累积在 stream_event_buffer 中最多 100ms 后入队，
//! 减少 POST 调用次数。非 stream_event 写入会先刷新缓冲区保持顺序。

use crate::{McpError, McpJsonRpcMessage, McpJsonRpcWireRequest, McpJsonRpcWireResponse};
use futures::{SinkExt, StreamExt};
use poem_i18n::{t, t_with_params};
use poem_sandbox::NetworkGuard;
use reqwest::Client;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::sync::Mutex;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message as WsMessage};

/// Hybrid transport POST 批次刷新间隔（对齐 TS `BATCH_FLUSH_INTERVAL_MS`）。
const BATCH_FLUSH_INTERVAL_MS: u64 = 100;

/// Hybrid transport 单次 POST 超时（对齐 TS `POST_TIMEOUT_MS`）。
const POST_TIMEOUT_MS: u64 = 15_000;

/// Hybrid transport 关闭宽限期（对齐 TS `CLOSE_GRACE_MS`）。
const CLOSE_GRACE_MS: u64 = 3000;

/// Hybrid transport 最大批次大小（对齐 TS `maxBatchSize: 500`）。
const MAX_BATCH_SIZE: usize = 500;

/// Hybrid transport 最大队列大小（对齐 TS `maxQueueSize: 100_000`）。
const MAX_QUEUE_SIZE: usize = 100_000;

/// Hybrid transport POST 重试基础延迟。
const POST_BASE_DELAY_MS: u64 = 500;

/// Hybrid transport POST 重试最大延迟。
const POST_MAX_DELAY_MS: u64 = 8000;

/// Hybrid transport POST 最大重试次数。
const POST_MAX_RETRIES: usize = 10;

/// Hybrid transport POST jitter 范围。
const POST_JITTER_MS: u64 = 1000;

/// Hybrid transport 最大连续失败次数（可选，用于放弃死循环）。
const MAX_CONSECUTIVE_FAILURES: Option<usize> = None;

fn check_hybrid_network_url(
    network_guard: Option<&NetworkGuard>,
    url: &str,
    context: &str,
) -> Result<(), McpError> {
    let Some(network_guard) = network_guard else {
        return Ok(());
    };
    network_guard.check_url(url).map_err(|error| McpError::Io {
        context: t_with_params("mcp.contextRejectedBySandbox", &[("context", context)]),
        description: error.to_string(),
    })
}

/// Hybrid Transport 配置。
#[derive(Debug, Clone)]
pub struct HybridTransportConfig {
    /// WebSocket URL。
    pub ws_url: String,
    /// HTTP POST URL（由 WebSocket URL 转换）。
    pub post_url: String,
    /// HTTP headers。
    pub headers: std::collections::HashMap<String, String>,
    /// Session ID。
    pub session_id: Option<String>,
    /// Authorization token。
    pub auth_token: Option<String>,
    /// 超时时间。
    pub timeout: Duration,
    /// 是否自动重连 WebSocket。
    pub auto_reconnect: bool,
    /// WebSocket 与 HTTP POST 共用的网络 Sandbox 门控。
    pub network_guard: Option<NetworkGuard>,
}

impl HybridTransportConfig {
    /// 从 WebSocket URL 创建配置。
    ///
    /// POST URL 会自动从 WebSocket URL 转换：
    /// - `wss://api.example.com/v2/session_ingress/ws/<session_id>`
    /// - → `https://api.example.com/v2/session_ingress/session/<session_id>/events`
    pub fn from_ws_url(ws_url: impl Into<String>) -> Self {
        let ws_url = ws_url.into();
        let post_url = convert_ws_url_to_post_url(&ws_url);
        Self {
            ws_url,
            post_url,
            headers: std::collections::HashMap::new(),
            session_id: None,
            auth_token: None,
            timeout: Duration::from_secs(30),
            auto_reconnect: true,
            network_guard: None,
        }
    }

    /// 设置 Authorization token。
    pub fn with_auth_token(mut self, token: impl Into<String>) -> Self {
        self.auth_token = Some(token.into());
        self
    }

    /// 设置 session ID。
    pub fn with_session_id(mut self, id: impl Into<String>) -> Self {
        self.session_id = Some(id.into());
        self
    }

    /// 设置 HTTP headers。
    pub fn with_headers(mut self, headers: std::collections::HashMap<String, String>) -> Self {
        self.headers = headers;
        self
    }

    /// 设置超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 设置是否自动重连。
    pub fn with_auto_reconnect(mut self, auto_reconnect: bool) -> Self {
        self.auto_reconnect = auto_reconnect;
        self
    }

    /// 设置统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

/// Hybrid Transport 消息类型。
#[derive(Debug, Clone)]
pub enum HybridMessage {
    /// 标准 JSON-RPC 消息。
    JsonRpc(McpJsonRpcMessage),
    /// Stream event（延迟缓冲）。
    StreamEvent(serde_json::Value),
    /// Keep-alive 消息。
    KeepAlive,
}

/// POST 批次。
#[derive(Debug, Clone)]
struct PostBatch {
    /// 消息列表。
    messages: Vec<serde_json::Value>,
    /// 入队时间。
    enqueued_at: Instant,
}

/// Serial Batch Event Uploader。
///
/// 序列化 POST 发送器，确保最多一个 in-flight POST，
/// 支持重试、背压和丢弃策略。
struct SerialBatchEventUploader {
    /// HTTP 客户端。
    client: Client,
    /// POST URL。
    post_url: String,
    /// Authorization token。
    auth_token: Option<String>,
    /// 消息队列。
    queue: VecDeque<PostBatch>,
    /// 当前队列大小（消息数）。
    queue_size: usize,
    /// 最大队列大小。
    max_queue_size: usize,
    /// 最大批次大小。
    max_batch_size: usize,
    /// 是否有 in-flight POST。
    in_flight: Arc<AtomicBool>,
    /// 连续失败次数。
    consecutive_failures: usize,
    /// 最大连续失败次数。
    max_consecutive_failures: Option<usize>,
    /// 丢弃批次回调。
    on_batch_dropped: Option<Arc<dyn Fn(usize, usize) + Send + Sync>>,
    /// 已丢弃批次计数。
    dropped_batch_count: usize,
    network_guard: Option<NetworkGuard>,
}

impl SerialBatchEventUploader {
    fn new(
        client: Client,
        post_url: String,
        auth_token: Option<String>,
        max_batch_size: usize,
        max_queue_size: usize,
        max_consecutive_failures: Option<usize>,
        on_batch_dropped: Option<Arc<dyn Fn(usize, usize) + Send + Sync>>,
        network_guard: Option<NetworkGuard>,
    ) -> Self {
        Self {
            client,
            post_url,
            auth_token,
            queue: VecDeque::new(),
            queue_size: 0,
            max_queue_size,
            max_batch_size,
            in_flight: Arc::new(AtomicBool::new(false)),
            consecutive_failures: 0,
            max_consecutive_failures,
            on_batch_dropped,
            dropped_batch_count: 0,
            network_guard,
        }
    }

    /// 将消息入队。
    ///
    /// 如果队列已满，会阻塞等待（背压）。
    async fn enqueue(&mut self, messages: Vec<serde_json::Value>) -> Result<(), McpError> {
        if messages.is_empty() {
            return Ok(());
        }

        if self.queue_size.saturating_add(messages.len()) > self.max_queue_size {
            return Err(McpError::Io {
                context: t("mcp.hybridTransportQueueFull").to_string(),
                description: t_with_params(
                    "mcp.queueSizeLimitReached",
                    &[
                        ("size", &self.queue_size.to_string()),
                        ("max", &self.max_queue_size.to_string()),
                    ],
                ),
            });
        }
        let enqueued_at = Instant::now();
        for chunk in messages.chunks(self.max_batch_size.max(1)) {
            self.queue.push_back(PostBatch {
                messages: chunk.to_vec(),
                enqueued_at,
            });
        }
        self.queue_size += messages.len();
        Ok(())
    }

    /// 等待队列耗尽。
    async fn flush(&mut self) -> Result<(), McpError> {
        while !self.queue.is_empty() {
            self.send_next_batch().await?;
        }
        Ok(())
    }

    /// Send one queued batch and retain it on failure unless the drop threshold is reached.
    async fn send_next_batch(&mut self) -> Result<(), McpError> {
        if self.in_flight.load(Ordering::Relaxed) {
            return Err(McpError::Io {
                context: t("mcp.hybridTransportPostFailed").to_string(),
                description: "hybrid uploader invariant violated: concurrent POST".to_string(),
            });
        }
        let Some(batch) = self.queue.pop_front() else {
            return Ok(());
        };
        self.queue_size -= batch.messages.len();
        self.in_flight.store(true, Ordering::Relaxed);
        let result = post_once_retry(
            &self.client,
            &self.post_url,
            &self.auth_token,
            &batch.messages,
            POST_MAX_RETRIES,
            self.network_guard.as_ref(),
        )
        .await;
        self.in_flight.store(false, Ordering::Relaxed);
        match result {
            Ok(()) => {
                self.consecutive_failures = 0;
                tracing::trace!(
                    message_count = batch.messages.len(),
                    queue_latency_ms = batch.enqueued_at.elapsed().as_millis() as u64,
                    "hybrid transport batch uploaded"
                );
                Ok(())
            }
            Err(error) => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                let should_drop = self
                    .max_consecutive_failures
                    .is_some_and(|max| self.consecutive_failures >= max.max(1));
                if should_drop {
                    self.dropped_batch_count = self.dropped_batch_count.saturating_add(1);
                    if let Some(callback) = &self.on_batch_dropped {
                        callback(self.dropped_batch_count, batch.messages.len());
                    }
                    self.consecutive_failures = 0;
                } else {
                    self.queue_size += batch.messages.len();
                    self.queue.push_front(batch);
                }
                Err(error)
            }
        }
    }

    /// 关闭 uploader。
    fn close(&mut self) {
        self.queue.clear();
        self.queue_size = 0;
    }

    /// 获取已丢弃批次计数。
    fn dropped_batch_count(&self) -> usize {
        self.dropped_batch_count
    }
}

/// 执行单次 POST，带重试。
async fn post_once_retry(
    client: &Client,
    post_url: &str,
    auth_token: &Option<String>,
    messages: &[serde_json::Value],
    max_retries: usize,
    network_guard: Option<&NetworkGuard>,
) -> Result<(), McpError> {
    let mut attempt = 0;
    let mut delay = POST_BASE_DELAY_MS;

    loop {
        attempt += 1;
        let result = post_once(client, post_url, auth_token, messages, network_guard).await;

        match result {
            Ok(()) => return Ok(()),
            Err(McpError::Io {
                context,
                description,
            }) => {
                // 4xx (except 429) 是永久错误，不重试
                if description.contains("HTTP 4") && !description.contains("HTTP 429") {
                    return Err(McpError::Io {
                        context,
                        description,
                    });
                }

                // 达到最大重试次数
                if attempt >= max_retries {
                    return Err(McpError::Io {
                        context: t("mcp.hybridTransportPostRetriesExhausted").to_string(),
                        description: t_with_params(
                            "mcp.retriesExhausted",
                            &[
                                ("retries", &max_retries.to_string()),
                                ("error", &description.to_string()),
                            ],
                        ),
                    });
                }

                // 等待后重试
                tokio::time::sleep(Duration::from_millis(delay)).await;
                delay = std::cmp::min(delay * 2, POST_MAX_DELAY_MS);
                // 添加 jitter
                delay += (rand_jitter() * POST_JITTER_MS as f64) as u64;
            }
            Err(e) => return Err(e),
        }
    }
}

/// 执行单次 POST。
async fn post_once(
    client: &Client,
    post_url: &str,
    auth_token: &Option<String>,
    messages: &[serde_json::Value],
    network_guard: Option<&NetworkGuard>,
) -> Result<(), McpError> {
    check_hybrid_network_url(network_guard, post_url, "Hybrid transport POST")?;
    let mut request = client
        .post(post_url)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_millis(POST_TIMEOUT_MS));

    if let Some(token) = auth_token {
        request = request.header("Authorization", format!("Bearer {}", token));
    }

    let body = serde_json::json!({ "events": messages });
    let response = request.json(&body).send().await.map_err(|e| McpError::Io {
        context: t("mcp.hybridTransportPostFailed").to_string(),
        description: e.to_string(),
    })?;

    let status = response.status();
    if status.is_success() {
        return Ok(());
    }

    // 4xx (except 429) 是永久错误
    if status.as_u16() >= 400 && status.as_u16() < 500 && status.as_u16() != 429 {
        return Err(McpError::Io {
            context: t("mcp.hybridTransportPostPermanentError").to_string(),
            description: format!("HTTP {}", status.as_u16()),
        });
    }

    // 429 / 5xx 是可重试错误
    Err(McpError::Io {
        context: t("mcp.hybridTransportPostRetryableError").to_string(),
        description: format!("HTTP {}", status.as_u16()),
    })
}

/// 生成随机 jitter（0.0-1.0）。
fn rand_jitter() -> f64 {
    // 使用系统时间作为随机源
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    // 将纳秒转换为 0.0-1.0 的浮点数
    (nanos as f64 / 1_000_000_000.0).min(1.0).max(0.0)
}

/// Hybrid Transport。
///
/// 结合 WebSocket（读取）和 HTTP POST（写入）的双向 transport。
pub struct HybridTransport {
    /// 配置。
    config: HybridTransportConfig,
    /// Tokio 运行时。
    runtime: Option<Runtime>,
    /// WebSocket sink（写入）。
    ws_sink:
        Option<futures::stream::SplitSink<WebSocketStream<MaybeTlsStream<TcpStream>>, WsMessage>>,
    /// WebSocket stream（读取）。
    ws_stream: Option<futures::stream::SplitStream<WebSocketStream<MaybeTlsStream<TcpStream>>>>,
    /// HTTP 客户端。
    http_client: Option<Client>,
    /// Stream event 缓冲区。
    stream_event_buffer: Vec<serde_json::Value>,
    /// Stream event 缓冲计时器。
    stream_event_timer: Option<Instant>,
    /// POST uploader。
    uploader: Option<SerialBatchEventUploader>,
    /// WebSocket reader channel 接收端。
    ws_reader_rx: Option<Arc<Mutex<Receiver<McpJsonRpcMessage>>>>,
    /// WebSocket reader 停止标志。
    ws_reader_stop: Option<Arc<AtomicBool>>,
    /// 连接状态。
    state: HybridTransportState,
}

/// Hybrid Transport 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HybridTransportState {
    /// 未连接。
    Disconnected,
    /// 连接中。
    Connecting,
    /// 已连接。
    Connected,
    /// 重连中。
    Reconnecting,
    /// 关闭中。
    Closing,
    /// 已关闭。
    Closed,
}

impl HybridTransport {
    /// 创建 Hybrid Transport。
    pub fn new(config: HybridTransportConfig) -> Self {
        Self {
            config,
            runtime: None,
            ws_sink: None,
            ws_stream: None,
            http_client: None,
            stream_event_buffer: Vec::new(),
            stream_event_timer: None,
            uploader: None,
            ws_reader_rx: None,
            ws_reader_stop: None,
            state: HybridTransportState::Disconnected,
        }
    }

    /// 建立 WebSocket 连接和 HTTP 客户端。
    pub fn connect(&mut self) -> Result<(), McpError> {
        if self.state != HybridTransportState::Disconnected {
            return Err(McpError::InvalidInput {
                reason: t_with_params(
                    "mcp.hybridTransportNotDisconnected",
                    &[("state", &format!("{:?}", self.state))],
                ),
            });
        }

        self.state = HybridTransportState::Connecting;

        if let Err(error) = check_hybrid_network_url(
            self.config.network_guard.as_ref(),
            &self.config.ws_url,
            "Hybrid transport WebSocket",
        )
        .and_then(|_| {
            check_hybrid_network_url(
                self.config.network_guard.as_ref(),
                &self.config.post_url,
                "Hybrid transport POST",
            )
        }) {
            self.state = HybridTransportState::Disconnected;
            return Err(error);
        }

        // 创建 Tokio 运行时
        let runtime = Runtime::new().map_err(|e| McpError::Io {
            context: t("mcp.createTokioRuntimeFailed").to_string(),
            description: e.to_string(),
        })?;

        // 创建 HTTP 客户端
        let client = crate::transport_network::checked_http_builder(
            Client::builder(),
            self.config.network_guard.as_ref(),
        )
        .timeout(self.config.timeout)
        .build()
        .map_err(|e| McpError::Io {
            context: t("mcp.createHttpClientFailed").to_string(),
            description: e.to_string(),
        })?;
        self.http_client = Some(client.clone());

        // 建立 WebSocket 连接
        let ws_url = self.config.ws_url.clone();
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let request = ws_url.into_client_request().map_err(|e| McpError::Io {
            context: t("mcp.connectWebSocketFailed").to_string(),
            description: e.to_string(),
        })?;
        let ws_stream = runtime.block_on(crate::transport_network::connect_websocket(
            request,
            self.config.network_guard.as_ref(),
            self.config.timeout,
        ))?;

        // 分离读写流
        let (sink, stream) = futures::StreamExt::split(ws_stream);
        self.ws_sink = Some(sink);
        self.ws_stream = Some(stream);

        // 创建 POST uploader
        let uploader = SerialBatchEventUploader::new(
            client,
            self.config.post_url.clone(),
            self.config.auth_token.clone(),
            MAX_BATCH_SIZE,
            MAX_QUEUE_SIZE,
            MAX_CONSECUTIVE_FAILURES,
            None,
            self.config.network_guard.clone(),
        );
        self.uploader = Some(uploader);

        // 启动 WebSocket reader task
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel::<McpJsonRpcMessage>(256);
        let rx = Arc::new(Mutex::new(rx));

        if let Some(stream) = self.ws_stream.take() {
            let stop = stop_flag.clone();
            runtime.spawn(async move {
                hybrid_ws_reader(stream, tx, stop).await;
            });
        }

        self.ws_reader_rx = Some(rx);
        self.ws_reader_stop = Some(stop_flag);

        // 最后保存 runtime
        self.runtime = Some(runtime);
        self.state = HybridTransportState::Connected;

        Ok(())
    }

    /// 发送请求并接收响应。
    pub fn send_request(
        &mut self,
        request: McpJsonRpcWireRequest,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        if self.state != HybridTransportState::Connected {
            return Err(McpError::NotConnected);
        }

        let target_id = request.id.clone();

        // 通过 HTTP POST 发送请求
        let message = serde_json::to_value(&McpJsonRpcMessage::Request(request)).map_err(|e| {
            McpError::Parse {
                reason: t_with_params(
                    "mcp.hybridTransport.serializeRequestFailed",
                    &[("error", &e.to_string())],
                ),
            }
        })?;

        // 先刷新 stream_event 缓冲区
        self.flush_stream_events()?;

        // 入队并发送消息
        let runtime = self.runtime.as_ref().ok_or(McpError::NotConnected)?;
        let uploader = self.uploader.as_mut().ok_or(McpError::NotConnected)?;
        runtime.block_on(async {
            uploader.enqueue(vec![message]).await?;
            uploader.flush().await?;
            Ok::<(), McpError>(())
        })?;

        // 从 WebSocket reader channel 等待响应
        self.wait_for_response(&target_id.as_stable_string())
    }

    /// 写入消息（通过 HTTP POST）。
    pub fn write(&mut self, message: HybridMessage) -> Result<(), McpError> {
        if self.state != HybridTransportState::Connected {
            return Err(McpError::NotConnected);
        }

        match message {
            HybridMessage::StreamEvent(event) => {
                // Stream event 延迟缓冲
                self.stream_event_buffer.push(event);
                if self.stream_event_timer.is_none() {
                    self.stream_event_timer = Some(Instant::now());
                }

                // 如果缓冲超过 100ms，刷新
                if let Some(timer) = self.stream_event_timer {
                    if timer.elapsed().as_millis() >= BATCH_FLUSH_INTERVAL_MS as u128 {
                        self.flush_stream_events()?;
                    }
                }
            }
            HybridMessage::JsonRpc(msg) => {
                // 刷新 stream_event 缓冲区保持顺序
                self.flush_stream_events()?;

                let value = serde_json::to_value(&msg).map_err(|e| McpError::Parse {
                    reason: t_with_params(
                        "mcp.hybridTransport.serializeMessageFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;

                let runtime = self.runtime.as_ref().ok_or(McpError::NotConnected)?;
                let uploader = self.uploader.as_mut().ok_or(McpError::NotConnected)?;
                runtime.block_on(async {
                    uploader.enqueue(vec![value]).await?;
                    uploader.flush().await?;
                    Ok::<(), McpError>(())
                })?;
            }
            HybridMessage::KeepAlive => {
                // Keep-alive 通过 WebSocket 发送（不走 HTTP POST）
                let sink = self.ws_sink.as_mut().ok_or(McpError::NotConnected)?;
                let runtime = self.runtime.as_ref().ok_or(McpError::NotConnected)?;
                runtime.block_on(async {
                    sink.send(WsMessage::Text("{\"type\":\"keep_alive\"}\n".to_string()))
                        .await
                        .map_err(|e| McpError::Io {
                            context: t("mcp.sendWebSocketKeepAliveFailed").to_string(),
                            description: e.to_string(),
                        })
                })?;
            }
        }
        Ok(())
    }

    /// 刷新 stream_event 缓冲区。
    fn flush_stream_events(&mut self) -> Result<(), McpError> {
        if self.stream_event_buffer.is_empty() {
            return Ok(());
        }

        let events = self.stream_event_buffer.clone();
        let runtime = self.runtime.as_ref().ok_or(McpError::NotConnected)?;
        let uploader = self.uploader.as_mut().ok_or(McpError::NotConnected)?;
        runtime.block_on(async {
            uploader.enqueue(events).await?;
            Ok::<(), McpError>(())
        })?;
        self.stream_event_buffer.clear();
        self.stream_event_timer = None;
        Ok(())
    }

    /// 等待目标响应。
    fn wait_for_response(&mut self, target_id: &str) -> Result<McpJsonRpcWireResponse, McpError> {
        let runtime = self.runtime.as_ref().ok_or(McpError::NotConnected)?;
        let rx = self.ws_reader_rx.clone();

        runtime.block_on(async {
            let rx = rx.ok_or_else(|| McpError::Io {
                context: t("mcp.webSocketReaderNotRunning").to_string(),
                description: t("mcp.cannotWaitForResponse").to_string(),
            })?;

            let deadline = tokio::time::Instant::now() + self.config.timeout;
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(McpError::TimedOut);
                }

                match tokio::time::timeout(remaining, rx.lock().await.recv()).await {
                    Ok(Some(McpJsonRpcMessage::Response(response))) => {
                        if response.id.as_stable_string() == target_id {
                            return Ok(response);
                        }
                    }
                    Ok(Some(_)) => {
                        // 其他消息忽略
                    }
                    Ok(None) => {
                        return Err(McpError::Io {
                            context: t("mcp.webSocketReaderClosed").to_string(),
                            description: t("mcp.readerTaskExited").to_string(),
                        });
                    }
                    Err(_) => {
                        return Err(McpError::TimedOut);
                    }
                }
            }
        })
    }

    /// 关闭连接。
    pub fn close(&mut self) -> Result<(), McpError> {
        let mut close_error = if self.state == HybridTransportState::Connected {
            self.flush_stream_events().err()
        } else {
            None
        };
        // 停止 WebSocket reader
        if let Some(stop) = self.ws_reader_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }

        // 关闭 WebSocket
        if let Some(mut sink) = self.ws_sink.take() {
            if let Some(runtime) = self.runtime.as_ref() {
                runtime.block_on(async {
                    use futures::SinkExt;
                    let _ = sink.send(WsMessage::Close(None)).await;
                });
            }
        }

        // 等待 POST 队列耗尽（宽限期）
        if let Some(uploader) = self.uploader.as_mut() {
            if let Some(runtime) = self.runtime.as_ref() {
                let flush_result = runtime.block_on(async {
                    tokio::time::timeout(Duration::from_millis(CLOSE_GRACE_MS), uploader.flush())
                        .await
                });
                let flush_error = match flush_result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error),
                    Err(_) => Some(McpError::TimedOut),
                };
                if close_error.is_none() {
                    close_error = flush_error;
                }
            }
            uploader.close();
        }

        self.ws_stream = None;
        self.ws_reader_rx = None;
        self.http_client = None;
        self.uploader = None;
        self.stream_event_buffer.clear();
        self.stream_event_timer = None;
        self.state = HybridTransportState::Closed;

        match close_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 获取当前状态。
    pub fn state(&self) -> &HybridTransportState {
        &self.state
    }

    /// 是否已连接。
    pub fn is_connected(&self) -> bool {
        self.state == HybridTransportState::Connected
    }

    /// 获取已丢弃批次计数。
    pub fn dropped_batch_count(&self) -> usize {
        self.uploader
            .as_ref()
            .map(|u| u.dropped_batch_count())
            .unwrap_or(0)
    }
}

/// WebSocket reader task。
async fn hybrid_ws_reader(
    mut stream: futures::stream::SplitStream<WebSocketStream<MaybeTlsStream<TcpStream>>>,
    tx: Sender<McpJsonRpcMessage>,
    stop: Arc<AtomicBool>,
) {
    while !stop.load(Ordering::Relaxed) {
        match stream.next().await {
            Some(Ok(WsMessage::Text(text))) => {
                if let Ok(message) = serde_json::from_str::<McpJsonRpcMessage>(&text) {
                    if tx.send(message).await.is_err() {
                        break;
                    }
                }
            }
            Some(Ok(WsMessage::Ping(_))) => {
                // 自动 pong 由 tungstenite 处理
                continue;
            }
            Some(Ok(WsMessage::Pong(_))) => {
                continue;
            }
            Some(Ok(WsMessage::Close(_))) => {
                break;
            }
            Some(Ok(WsMessage::Binary(_))) => {
                continue;
            }
            Some(Ok(WsMessage::Frame(_))) => {
                continue;
            }
            Some(Err(_)) => {
                break;
            }
            None => {
                break;
            }
        }
    }
}

/// 将 WebSocket URL 转换为 HTTP POST URL。
///
/// 从: `wss://api.example.com/v2/session_ingress/ws/<session_id>`
/// 到: `https://api.example.com/v2/session_ingress/session/<session_id>/events`
fn convert_ws_url_to_post_url(ws_url: &str) -> String {
    let Ok(parsed) = url::Url::parse(ws_url) else {
        // Fallback: 手动替换 scheme
        if ws_url.starts_with("wss://") {
            return ws_url.replacen("wss://", "https://", 1);
        } else if ws_url.starts_with("ws://") {
            return ws_url.replacen("ws://", "http://", 1);
        } else {
            return ws_url.to_string();
        }
    };

    let protocol = if parsed.scheme() == "wss" {
        "https"
    } else {
        "http"
    };
    let host = parsed.host_str().unwrap_or("localhost");
    let port = parsed.port();
    let path = parsed.path();

    // 替换 /ws/ 为 /session/
    let new_path = path.replace("/ws/", "/session/");
    let final_path = if new_path.ends_with("/events") {
        new_path
    } else if new_path.ends_with('/') {
        format!("{}events", new_path)
    } else {
        format!("{}/events", new_path)
    };

    if let Some(port) = port {
        format!("{}://{}:{}{}", protocol, host, port, final_path)
    } else {
        format!("{}://{}{}", protocol, host, final_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex as StdMutex;
    use std::thread;

    fn deny_all_guard() -> NetworkGuard {
        NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll).with_enforcement(true)
    }

    #[test]
    fn config_creates_post_url_from_ws_url() {
        let config = HybridTransportConfig::from_ws_url(
            "wss://api.example.com/v2/session_ingress/ws/session-123",
        );
        assert_eq!(
            config.post_url,
            "https://api.example.com/v2/session_ingress/session/session-123/events",
        );
    }

    #[test]
    fn config_preserves_port_in_post_url() {
        let config = HybridTransportConfig::from_ws_url(
            "wss://api.example.com:8443/v2/session_ingress/ws/session-123",
        );
        assert_eq!(
            config.post_url,
            "https://api.example.com:8443/v2/session_ingress/session/session-123/events",
        );
    }

    #[test]
    fn convert_ws_url_handles_ws_scheme() {
        let post_url = convert_ws_url_to_post_url("ws://localhost:8080/ws/test");
        assert_eq!(post_url, "http://localhost:8080/session/test/events");
    }

    #[test]
    fn hybrid_transport_denies_websocket_before_runtime_creation() {
        let config = HybridTransportConfig::from_ws_url(
            "wss://blocked.example/v2/session_ingress/ws/session-123",
        )
        .with_network_guard(deny_all_guard());
        let mut transport = HybridTransport::new(config);
        let error = transport.connect().unwrap_err();
        assert!(matches!(error, McpError::Io { .. }));
        assert_eq!(error.error_code(), "0xP000F008");
        assert!(transport.runtime.is_none());
        assert!(transport.http_client.is_none());
        assert_eq!(transport.state(), &HybridTransportState::Disconnected);
    }

    #[test]
    fn hybrid_transport_checks_websocket_and_post_domains() {
        let guard = NetworkGuard::new(poem_sandbox::NetworkPermission::AllowDomains(vec![
            "ws.example.com".to_string(),
        ]))
        .with_enforcement(true);
        assert!(
            check_hybrid_network_url(Some(&guard), "wss://ws.example.com/socket", "ws").is_ok()
        );
        assert!(
            check_hybrid_network_url(Some(&guard), "https://post.example.net/events", "post")
                .is_err()
        );
    }

    #[test]
    fn hybrid_uploader_splits_batches_and_checks_projected_queue_size() {
        let mut uploader = SerialBatchEventUploader::new(
            Client::new(),
            "http://127.0.0.1:1/events".to_string(),
            None,
            2,
            5,
            None,
            None,
            None,
        );
        let runtime = Runtime::new().unwrap();
        runtime
            .block_on(uploader.enqueue(vec![json!(1), json!(2), json!(3)]))
            .unwrap();
        assert_eq!(uploader.queue.len(), 2);
        assert_eq!(uploader.queue[0].messages.len(), 2);
        assert_eq!(uploader.queue[1].messages.len(), 1);
        let error = runtime
            .block_on(uploader.enqueue(vec![json!(4), json!(5), json!(6)]))
            .unwrap_err();
        assert!(matches!(error, McpError::Io { .. }));
        assert_eq!(uploader.queue_size, 3);
    }

    #[test]
    fn hybrid_uploader_reports_and_counts_dropped_failed_batch() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 2048];
            let _ = stream.read(&mut request);
            stream
                .write_all(
                    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });
        let dropped = Arc::new(StdMutex::new(Vec::new()));
        let dropped_for_callback = Arc::clone(&dropped);
        let mut uploader = SerialBatchEventUploader::new(
            Client::new(),
            format!("http://{address}/events"),
            None,
            10,
            10,
            Some(1),
            Some(Arc::new(move |batch_count, message_count| {
                dropped_for_callback
                    .lock()
                    .unwrap()
                    .push((batch_count, message_count));
            })),
            None,
        );
        let runtime = Runtime::new().unwrap();
        runtime
            .block_on(uploader.enqueue(vec![json!({"event": 1})]))
            .unwrap();

        let error = runtime.block_on(uploader.flush()).unwrap_err();

        assert!(matches!(error, McpError::Io { .. }));
        assert!(uploader.queue.is_empty());
        assert_eq!(uploader.queue_size, 0);
        assert_eq!(uploader.dropped_batch_count(), 1);
        assert_eq!(*dropped.lock().unwrap(), vec![(1, 1)]);
        server.join().unwrap();
    }
}
