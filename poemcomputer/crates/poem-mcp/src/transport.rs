//! MCP 传输层。
//!
//! 本模块提供 MCP 协议的传输层实现，支持 stdio、SSE 和流式 HTTP 三种传输模式。
//! 对应旧实现中的 MCP 服务器连接和通信逻辑。
//!
//! # 传输模式
//!
//! - **Stdio**: 通过子进程的 stdin/stdout 进行 JSON-RPC 通信
//! - **SSE**: 通过 HTTP Server-Sent Events 进行 JSON-RPC 通信（支持持久读线程）
//! - **StreamableHttp**: 通过 HTTP 流式请求进行 JSON-RPC 通信
//!
//! # SSE 持久读线程
//!
//! SSE transport 在连接后启动后台 tokio task 持续读取 SSE stream，
//! 通过 mpsc channel 缓冲接收到的 JSON-RPC 消息。这样可以接收服务端
//! 主动推送的 notifications 和 requests，而不会丢失请求间隙的消息。
//!
//! # 示例
//!
//! ```rust,no_run
//! use poem_mcp::transport::{TransportConfig, TransportConnection};
//!
//! // 创建 stdio 传输
//! let config = TransportConfig::stdio("mcp-server")
//!     .with_args(vec!["--verbose".to_string()]);
//! let mut conn = TransportConnection::new(config);
//! conn.connect().unwrap();
//!
//! // 创建 SSE 传输（自动启动持久读线程）
//! let config = TransportConfig::sse("http://localhost:8080/sse");
//! let mut conn = TransportConnection::new(config);
//! ```

use crate::server::RedactedMap;
use crate::sse_router::{SseMessageRouter, SseResponseWaiter};
use crate::{
    McpElicitationHandler, McpElicitationHookRuntime, McpElicitationResponder, McpError,
    McpJsonRpcMessage, McpJsonRpcRequest, McpJsonRpcResponse, McpJsonRpcWireNotification,
    McpJsonRpcWireRequest, McpJsonRpcWireResponse, McpServerToClientDispatch,
    dispatch_server_to_client_elicitation,
};
use poem_i18n::{t, t_with_params};
use poem_sandbox::NetworkGuard;
use reqwest::Client;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::pin::Pin;

/// 在同步 API 中安全地驱动 async future。
///
/// - 当前线程不在 tokio runtime 内：直接 `handle.block_on`。
/// - 当前线程位于多线程 runtime 的 worker 内：用 `block_in_place` 让出 worker 后再 block_on，
///   避免 tokio 对 "在 runtime 内阻塞" 的 panic。
/// - 当前线程位于 current_thread runtime 内：无法安全阻塞，返回清晰的 `McpError`，不 panic。
trait BlockOnChecked {
    fn block_on_checked<F: std::future::Future>(&self, future: F) -> Result<F::Output, McpError>;
}

fn block_on_in_handle<F: std::future::Future>(
    handle: &tokio::runtime::Handle,
    future: F,
) -> Result<F::Output, McpError> {
    match tokio::runtime::Handle::try_current() {
        Err(_) => Ok(handle.block_on(future)),
        Ok(current) => match current.runtime_flavor() {
            tokio::runtime::RuntimeFlavor::MultiThread => {
                Ok(tokio::task::block_in_place(|| handle.block_on(future)))
            }
            _ => Err(McpError::InvalidInput {
                reason: "MCP 同步接口不能在 current_thread tokio runtime 内调用；请改用异步接口或多线程 runtime".into(),
            }),
        },
    }
}

impl BlockOnChecked for tokio::runtime::Handle {
    fn block_on_checked<F: std::future::Future>(&self, future: F) -> Result<F::Output, McpError> {
        block_on_in_handle(self, future)
    }
}

impl BlockOnChecked for tokio::runtime::Runtime {
    fn block_on_checked<F: std::future::Future>(&self, future: F) -> Result<F::Output, McpError> {
        block_on_in_handle(self.handle(), future)
    }
}

use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver as StdReceiver, SyncSender, sync_channel};
use std::thread::JoinHandle as StdJoinHandle;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{Sender, channel};
use tokio::task::JoinHandle;

/// MCP Streamable HTTP POST 必须声明同时接受 JSON 和 SSE。
const STREAMABLE_HTTP_ACCEPT: &str = "application/json, text/event-stream";
pub(crate) const MCP_SESSION_ID_HEADER: &str = "Mcp-Session-Id";
static SSE_CONNECTION_GENERATION: AtomicU64 = AtomicU64::new(1);

// ── WebSocket 增强常量 ──────────────────────────────────────────────

/// WebSocket 自动重连基础延迟（毫秒）。
const WS_BASE_RECONNECT_DELAY_MS: u64 = 1000;
/// WebSocket 自动重连最大延迟（毫秒）。
const WS_MAX_RECONNECT_DELAY_MS: u64 = 30000;
/// WebSocket 自动重连放弃预算（毫秒，10 分钟）。
const WS_RECONNECT_GIVE_UP_MS: u64 = 600_000;
/// WebSocket ping 间隔（毫秒）。
const WS_PING_INTERVAL_MS: u64 = 10000;
/// WebSocket keep-alive 数据帧间隔（毫秒，5 分钟）。
const WS_KEEPALIVE_INTERVAL_MS: u64 = 300_000;
/// WebSocket 进程挂起检测阈值（毫秒，2 倍最大重连延迟）。
const WS_SLEEP_DETECTION_THRESHOLD_MS: u64 = 60000;

/// WebSocket 永久关闭码——收到这些码时不再重连。
const WS_PERMANENT_CLOSE_CODES: &[u16] = &[1002, 4001, 4003];

/// 传输类型。
///
/// 该枚举覆盖 MCP 协议支持的传输模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportType {
    /// 标准输入输出传输。
    ///
    /// 通过子进程的 stdin/stdout 进行 JSON-RPC 通信。
    Stdio,
    /// Server-Sent Events 传输。
    ///
    /// 通过 HTTP SSE 进行 JSON-RPC 通信。
    Sse,
    /// 可流式 HTTP 传输。
    ///
    /// 通过 HTTP 流式请求进行 JSON-RPC 通信。
    StreamableHttp,
    /// WebSocket 传输。
    ///
    /// 通过 WebSocket 文本帧进行 JSON-RPC 通信。
    WebSocket,
}

/// 传输配置。
///
/// 该结构保存传输层的配置参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpMetadataChangeKind {
    Tools,
    Resources,
    Prompts,
}

#[derive(Clone)]
pub struct McpMetadataChangeObserver {
    callback: Arc<dyn Fn(McpMetadataChangeKind) + Send + Sync + 'static>,
}

impl McpMetadataChangeObserver {
    pub fn new(callback: impl Fn(McpMetadataChangeKind) + Send + Sync + 'static) -> Self {
        Self {
            callback: Arc::new(callback),
        }
    }

    fn notify(&self, kind: McpMetadataChangeKind) {
        (self.callback)(kind);
    }
}

impl std::fmt::Debug for McpMetadataChangeObserver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpMetadataChangeObserver")
            .finish_non_exhaustive()
    }
}

/// 非阻塞观察器，用于接收服务端发起的任意 MCP 通知。
///
/// 传输层在将通知路由到请求等待者之前调用此观察器，以确保长期存在的 SSE 通知
/// 不会在工具调用之间丢失。消费者必须将工作入队并快速返回。
#[derive(Clone)]
pub struct McpNotificationObserver {
    callback: Arc<dyn Fn(String, Option<serde_json::Value>) + Send + Sync + 'static>,
}

impl McpNotificationObserver {
    pub fn new(
        callback: impl Fn(String, Option<serde_json::Value>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            callback: Arc::new(callback),
        }
    }

    fn notify(&self, method: String, params: Option<serde_json::Value>) {
        (self.callback)(method, params);
    }
}

impl std::fmt::Debug for McpNotificationObserver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpNotificationObserver")
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct TransportConfig {
    /// 传输类型。
    pub transport_type: TransportType,
    /// 命令（stdio 模式）。
    pub command: Option<String>,
    /// 参数（stdio 模式）。
    pub args: Vec<String>,
    /// URL（SSE/HTTP/WebSocket 模式）。
    pub url: Option<String>,
    /// 环境变量。
    pub env: HashMap<String, String>,
    /// stdio 子进程工作目录。
    pub working_directory: Option<String>,
    /// 超时时间。
    pub timeout: Duration,
    /// WebSocket 自动重连（默认 true）。
    pub auto_reconnect: bool,
    /// WebSocket 自定义请求头。
    pub headers: HashMap<String, String>,
    /// WebSocket 消息缓冲最大容量（用于重连后回放）。
    pub max_buffer_size: usize,
    /// 远程传输使用的网络沙箱门控；stdio 不使用该字段。
    pub network_guard: Option<NetworkGuard>,
    /// MCP 列表变更通知的观察器。回调必须是
    /// 非阻塞的；控制器实现通常通过 Weak 管理器引用
    /// 使内存中的元数据缓存失效。
    pub metadata_change_callback: Option<McpMetadataChangeObserver>,
    /// 所有服务端发起的 JSON-RPC 通知的观察器。
    pub notification_callback: Option<McpNotificationObserver>,
}

impl std::fmt::Debug for TransportConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TransportConfig")
            .field("transport_type", &self.transport_type)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("url", &self.url)
            .field("env", &RedactedMap(&self.env))
            .field("timeout", &self.timeout)
            .field("auto_reconnect", &self.auto_reconnect)
            .field("headers", &RedactedMap(&self.headers))
            .field("max_buffer_size", &self.max_buffer_size)
            .field("network_guard", &self.network_guard)
            .field(
                "metadata_change_callback",
                &self.metadata_change_callback.is_some(),
            )
            .field(
                "notification_callback",
                &self.notification_callback.is_some(),
            )
            .finish()
    }
}

impl TransportConfig {
    /// 创建 stdio 传输配置。
    pub fn stdio(command: impl Into<String>) -> Self {
        Self {
            transport_type: TransportType::Stdio,
            command: Some(command.into()),
            args: Vec::new(),
            url: None,
            env: HashMap::new(),
            working_directory: None,
            timeout: Duration::from_secs(30),
            auto_reconnect: true,
            headers: HashMap::new(),
            max_buffer_size: 1000,
            network_guard: None,
            metadata_change_callback: None,
            notification_callback: None,
        }
    }

    /// 创建 SSE 传输配置。
    pub fn sse(url: impl Into<String>) -> Self {
        Self {
            transport_type: TransportType::Sse,
            command: None,
            args: Vec::new(),
            url: Some(url.into()),
            env: HashMap::new(),
            working_directory: None,
            timeout: Duration::from_secs(30),
            auto_reconnect: true,
            headers: HashMap::new(),
            max_buffer_size: 1000,
            network_guard: None,
            metadata_change_callback: None,
            notification_callback: None,
        }
    }

    /// 创建流式 HTTP 传输配置。
    pub fn streamable_http(url: impl Into<String>) -> Self {
        Self {
            transport_type: TransportType::StreamableHttp,
            command: None,
            args: Vec::new(),
            url: Some(url.into()),
            env: HashMap::new(),
            working_directory: None,
            timeout: Duration::from_secs(30),
            auto_reconnect: true,
            headers: HashMap::new(),
            max_buffer_size: 1000,
            network_guard: None,
            metadata_change_callback: None,
            notification_callback: None,
        }
    }

    /// 创建 WebSocket 传输配置。
    pub fn websocket(url: impl Into<String>) -> Self {
        Self {
            transport_type: TransportType::WebSocket,
            command: None,
            args: Vec::new(),
            url: Some(url.into()),
            env: HashMap::new(),
            working_directory: None,
            timeout: Duration::from_secs(30),
            auto_reconnect: true,
            headers: HashMap::new(),
            max_buffer_size: 1000,
            network_guard: None,
            metadata_change_callback: None,
            notification_callback: None,
        }
    }

    /// 设置参数。
    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.args = args;
        self
    }

    /// 设置 stdio 子进程工作目录。
    pub fn with_working_directory(mut self, directory: impl Into<String>) -> Self {
        self.working_directory = Some(directory.into());
        self
    }

    /// 设置环境变量。
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// 设置超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 设置 WebSocket 自动重连。
    pub fn with_auto_reconnect(mut self, auto_reconnect: bool) -> Self {
        self.auto_reconnect = auto_reconnect;
        self
    }

    /// 添加 WebSocket 自定义请求头。
    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(key.into(), value.into());
        self
    }

    /// 设置 WebSocket 消息缓冲最大容量。
    pub fn with_max_buffer_size(mut self, max_buffer_size: usize) -> Self {
        self.max_buffer_size = max_buffer_size;
        self
    }

    /// 设置远程传输使用的网络沙箱门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    pub fn with_metadata_change_callback(mut self, callback: McpMetadataChangeObserver) -> Self {
        self.metadata_change_callback = Some(callback);
        self
    }

    pub fn with_notification_callback(mut self, callback: McpNotificationObserver) -> Self {
        self.notification_callback = Some(callback);
        self
    }
}

/// 传输连接状态。
///
/// 该枚举表示传输连接的当前状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportState {
    /// 未连接。
    Disconnected,
    /// 连接中。
    Connecting,
    /// 已连接。
    Connected,
    /// 正在关闭。
    Closing,
    /// 错误。
    Error(String),
    /// 已关闭。
    Closed,
}

/// SSE 持久读线程接收到的消息。
///
/// 后台 SSE reader task 通过此类型将解析后的 JSON-RPC 消息发送到 channel。
#[derive(Debug, Clone)]
enum SseReaderEvent {
    /// 解析到一条 JSON-RPC 消息。
    Message(McpJsonRpcMessage),
    /// SSE stream 断开（EOF 或网络错误）。
    Disconnected {
        /// 错误描述。
        reason: String,
    },
}

#[derive(Debug, Default)]
struct StdioRouterState {
    waiters: HashMap<String, SyncSender<Result<McpJsonRpcWireResponse, McpError>>>,
    disconnected: Option<String>,
}

/// 将单个持久 stdio stdout 读取器多路复用到请求等待者。
#[derive(Debug)]
struct StdioMessageRouter {
    state: StdMutex<StdioRouterState>,
    unsolicited_tx: SyncSender<McpJsonRpcMessage>,
    unsolicited_rx: StdMutex<StdReceiver<McpJsonRpcMessage>>,
}

impl StdioMessageRouter {
    fn new(capacity: usize) -> Arc<Self> {
        let (unsolicited_tx, unsolicited_rx) = sync_channel(capacity.max(1));
        Arc::new(Self {
            state: StdMutex::new(StdioRouterState::default()),
            unsolicited_tx,
            unsolicited_rx: StdMutex::new(unsolicited_rx),
        })
    }

    fn register(self: &Arc<Self>, request_id: String) -> Result<StdioResponseWaiter, McpError> {
        let mut state = self.state.lock().map_err(|_| McpError::Io {
            context: "register MCP stdio response waiter".to_string(),
            description: "stdio router lock poisoned".to_string(),
        })?;
        if let Some(reason) = &state.disconnected {
            return Err(McpError::Io {
                context: "MCP stdio disconnected".to_string(),
                description: reason.clone(),
            });
        }
        if state.waiters.contains_key(&request_id) {
            return Err(McpError::InvalidInput {
                reason: format!("duplicate MCP stdio request id: {request_id}"),
            });
        }
        let (sender, receiver) = sync_channel(1);
        state.waiters.insert(request_id.clone(), sender);
        Ok(StdioResponseWaiter {
            request_id,
            router: Arc::clone(self),
            receiver,
        })
    }

    fn route_message(&self, message: McpJsonRpcMessage) -> Result<(), McpError> {
        match message {
            McpJsonRpcMessage::Response(response) => {
                let request_id = response.id.as_stable_string();
                let sender = self
                    .state
                    .lock()
                    .map_err(|_| McpError::Io {
                        context: "route MCP stdio response".to_string(),
                        description: "stdio router lock poisoned".to_string(),
                    })?
                    .waiters
                    .remove(&request_id);
                if let Some(sender) = sender {
                    let _ = sender.send(Ok(response));
                } else {
                    tracing::warn!(request_id = %request_id, "discarded MCP stdio response without an active waiter");
                }
                Ok(())
            }
            unsolicited => self.unsolicited_tx.try_send(unsolicited).map_err(|error| {
                let reason = format!("MCP stdio unsolicited queue unavailable: {error}");
                self.disconnect(reason.clone());
                McpError::Io {
                    context: "route MCP stdio server message".to_string(),
                    description: reason,
                }
            }),
        }
    }

    fn recv_unsolicited_timeout(
        &self,
        timeout: Duration,
    ) -> Result<Option<McpJsonRpcMessage>, McpError> {
        let receiver = self.unsolicited_rx.lock().map_err(|_| McpError::Io {
            context: "receive MCP stdio server message".to_string(),
            description: "stdio unsolicited receiver lock poisoned".to_string(),
        })?;
        match receiver.recv_timeout(timeout) {
            Ok(message) => Ok(Some(message)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(McpError::Io {
                context: "receive MCP stdio server message".to_string(),
                description: "stdio unsolicited channel disconnected".to_string(),
            }),
        }
    }

    fn disconnect(&self, reason: impl Into<String>) {
        let reason = reason.into();
        let waiters = self
            .state
            .lock()
            .map(|mut state| {
                let stable_reason = state.disconnected.get_or_insert(reason).clone();
                state
                    .waiters
                    .drain()
                    .map(|(_, sender)| (sender, stable_reason.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for (sender, reason) in waiters {
            let _ = sender.send(Err(McpError::Io {
                context: "MCP stdio disconnected".to_string(),
                description: reason,
            }));
        }
    }

    fn unregister(&self, request_id: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.waiters.remove(request_id);
        }
    }
}

struct StdioResponseWaiter {
    request_id: String,
    router: Arc<StdioMessageRouter>,
    receiver: StdReceiver<Result<McpJsonRpcWireResponse, McpError>>,
}

impl StdioResponseWaiter {
    fn recv_timeout(&self, timeout: Duration) -> Result<McpJsonRpcWireResponse, McpError> {
        self.receiver
            .recv_timeout(timeout)
            .map_err(|error| match error {
                std::sync::mpsc::RecvTimeoutError::Timeout => McpError::TimedOut,
                std::sync::mpsc::RecvTimeoutError::Disconnected => McpError::Io {
                    context: "receive MCP stdio response".to_string(),
                    description: "stdio response channel disconnected".to_string(),
                },
            })?
    }

    fn try_recv(&self) -> Result<Option<McpJsonRpcWireResponse>, McpError> {
        match self.receiver.try_recv() {
            Ok(result) => result.map(Some),
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(McpError::Io {
                context: "receive MCP stdio response".to_string(),
                description: "stdio response channel disconnected".to_string(),
            }),
        }
    }
}

impl Drop for StdioResponseWaiter {
    fn drop(&mut self) {
        self.router.unregister(&self.request_id);
    }
}

fn merge_stdio_path(configured: &str, inherited: &str) -> String {
    let separator = if cfg!(windows) { ';' } else { ':' };
    let mut values: Vec<String> = Vec::new();

    for value in configured
        .split(separator)
        .chain(inherited.split(separator))
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let duplicate = values.iter().any(|existing| {
            if cfg!(windows) {
                existing.eq_ignore_ascii_case(value)
            } else {
                existing == value
            }
        });
        if !duplicate {
            values.push(value.to_string());
        }
    }

    values.join(&separator.to_string())
}

const MAX_STDIO_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_STDERR_LINE_BYTES: usize = 16 * 1024;
/// Upper bound on a streamable HTTP / HTTP-POST response body, so a hostile or broken server
/// cannot make the client buffer an unbounded body.
const MAX_HTTP_RESPONSE_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Reads a response body as text while enforcing `limit` on the streamed byte count.
/// Returns an `InvalidData` error as soon as the limit is exceeded instead of buffering more.
async fn read_response_text_limited(
    mut response: reqwest::Response,
    limit: usize,
) -> std::io::Result<String> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(std::io::Error::other)? {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("HTTP response body exceeds {limit} bytes"),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn read_bounded_line(
    reader: &mut impl BufRead,
    output: &mut String,
    limit: usize,
) -> std::io::Result<usize> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        let count = available
            .iter()
            .position(|b| *b == b'\n')
            .map_or(available.len(), |i| i + 1);
        if bytes.len().saturating_add(count) > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "MCP stdio frame exceeds resource limit",
            ));
        }
        let complete = available[count - 1] == b'\n';
        bytes.extend_from_slice(&available[..count]);
        reader.consume(count);
        if complete {
            break;
        }
    }
    let count = bytes.len();
    *output = String::from_utf8(bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(count)
}

fn truncate_stdio_diagnostic(value: &str) -> String {
    const MAX_LENGTH: usize = 512;
    let value = value.trim();
    if value.chars().count() <= MAX_LENGTH {
        return value.to_string();
    }
    format!("{}...", value.chars().take(MAX_LENGTH).collect::<String>())
}

/// 传输连接。
///
/// 该结构管理 MCP 协议的传输连接，支持发送和接收 JSON-RPC 消息。
///
/// # 传输模式
///
/// - **Stdio**: 通过子进程的 stdin/stdout 进行通信
/// - **SSE**: 通过 HTTP Server-Sent Events 进行通信（含持久读线程）
/// - **StreamableHttp**: 通过 HTTP 流式请求进行通信
pub struct TransportConnection {
    /// 传输配置。
    config: TransportConfig,
    /// 连接状态。
    state: TransportState,
    /// 子进程（stdio 模式）。
    child: Option<Child>,
    /// Windows stdio lifetime ownership, attached before the child executes.
    #[cfg(windows)]
    stdio_job: Option<poem_sandbox::windows_stdio_job::WindowsStdioJob>,
    /// 持久 stdio 响应/请求路由器。
    stdio_message_router: Option<Arc<StdioMessageRouter>>,
    /// 连接生命周期内子进程 stdout 的唯一所有者。
    stdio_reader_thread: Option<StdJoinHandle<()>>,
    /// 请求 ID 计数器。
    request_id: u64,
    /// HTTP 客户端（SSE/HTTP 模式）。
    http_client: Option<Client>,
    /// Streamable HTTP 会话凭证，由同步和原生异步路径共享。
    http_session_id: Arc<StdMutex<Option<String>>>,
    /// Tokio 运行时（异步操作）。
    runtime: Option<Runtime>,
    /// 调用者拥有的异步传输的运行时权限。
    runtime_handle: Option<tokio::runtime::Handle>,
    /// SSE 会话端点（SSE 模式）。
    sse_endpoint: Option<String>,
    /// SSE message POST 端点（SSE 模式）。
    sse_message_endpoint: Option<String>,
    /// SSE 持久读线程消息接收端。
    ///
    /// 后台 SSE reader task 持续读取 SSE stream，将解析后的 JSON-RPC 消息
    /// 通过此 channel 发送给主线程。使用 Arc<Mutex> 包装以支持在 async block 中使用。
    sse_message_router: Option<Arc<SseMessageRouter>>,
    /// SSE 持久读线程停止标志。
    ///
    /// 设置为 true 时后台 reader task 会退出读取循环。
    sse_reader_stop: Option<Arc<AtomicBool>>,
    /// SSE 持久读取器任务，由建立连接的运行时拥有。
    sse_reader_task: Option<JoinHandle<()>>,
    /// SSE 路由器分发任务，由建立连接的运行时拥有。
    sse_dispatcher_task: Option<JoinHandle<()>>,
    /// WebSocket TCP stream。
    /// WebSocket 连接（tungstenite）。
    ///
    /// 使用 tokio-tungstenite 统一处理 ws:// 和 wss:// 连接。
    /// 存储 (sink, stream) 分离的读写端，sink 用于发送，stream 用于接收。
    websocket_sink: Option<
        futures::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
            tokio_tungstenite::tungstenite::Message,
        >,
    >,
    /// WebSocket 读流（tungstenite）。
    websocket_read: Option<
        futures::stream::SplitStream<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
        >,
    >,

    // ── WebSocket 增强状态 ──────────────────────────────────────
    /// WebSocket 重连尝试次数。
    ws_reconnect_attempts: u32,
    /// WebSocket 重连开始时间（首次断连时刻）。
    ws_reconnect_start_time: Option<Instant>,
    /// WebSocket 上次重连尝试时间。
    ws_last_reconnect_attempt: Option<Instant>,
    /// WebSocket 消息缓冲（重连后回放，VecDeque 实现简易环形缓冲）。
    ws_message_buffer: VecDeque<String>,
    /// WebSocket 最近发送的消息 ID（用于重连后回放定位）。
    ws_last_sent_id: Option<String>,
    /// WebSocket 上次收到 pong 的时间。
    ws_last_pong_time: Option<Instant>,
    /// WebSocket 上次 keep-alive 数据帧发送时间。
    ws_last_keepalive_time: Option<Instant>,
    /// WebSocket 上次 tick 时间（用于检测进程挂起）。
    ws_last_tick_time: Option<Instant>,
    /// WebSocket 是否因永久关闭码而关闭（不再重连）。
    ws_permanently_closed: bool,
}

/// SSE 持久读线程异步函数。
///
/// 持续读取 SSE stream，将解析后的 JSON-RPC 消息通过 channel 发送给主线程。
/// 当 stop 标志被设置或 stream 断开时退出。
fn sse_client_builder(address: &str, guard: Option<&NetworkGuard>) -> reqwest::ClientBuilder {
    let loopback = url::Url::parse(address)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
    let builder = crate::transport_network::checked_http_builder(Client::builder(), guard);
    if loopback {
        builder.no_proxy()
    } else {
        builder
    }
}

fn next_sse_frame(buffer: &[u8]) -> Option<(usize, usize)> {
    let lf = buffer
        .windows(2)
        .position(|pair| pair == b"\n\n")
        .map(|position| (position, 2));
    let crlf = buffer
        .windows(4)
        .position(|frame| frame == b"\r\n\r\n")
        .map(|position| (position, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 < b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

async fn read_sse_handshake(
    mut response: reqwest::Response,
    timeout: Duration,
) -> Result<(reqwest::Response, Vec<u8>), McpError> {
    if !response.status().is_success() {
        return Ok((response, Vec::new()));
    }
    let bytes = tokio::time::timeout(timeout, async {
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| McpError::Io {
            context: "SSE handshake body".into(),
            description: error.to_string(),
        })? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > 1024 * 1024 {
                return Err(McpError::InvalidInput {
                    reason: "SSE handshake exceeds 1 MiB".into(),
                });
            }
            let mut pending = bytes.as_slice();
            let mut initialized = false;
            while let Some((end, separator)) = next_sse_frame(pending) {
                let event = String::from_utf8_lossy(&pending[..end]).replace("\r\n", "\n");
                if event.lines().any(|line| line.trim() == "event: endpoint")
                    || sse_event_data_chunks(&event)
                        .iter()
                        .any(|data| serde_json::from_str::<McpJsonRpcMessage>(data).is_ok())
                {
                    initialized = true;
                    break;
                }
                pending = &pending[end + separator..];
            }
            if initialized {
                break;
            }
        }
        Ok::<_, McpError>(bytes)
    })
    .await
    .map_err(|_| McpError::TimedOut)??;
    Ok((response, bytes))
}

async fn sse_persistent_reader(
    client: Client,
    sse_url: &str,
    headers: HashMap<String, String>,
    tx: Sender<SseReaderEvent>,
    stop: Arc<AtomicBool>,
    metadata_change_callback: Option<McpMetadataChangeObserver>,
    notification_callback: Option<McpNotificationObserver>,
    initial_stream: Option<(reqwest::Response, Vec<u8>)>,
) {
    // 连接 SSE stream 并读取，直到 stream 断开或出错后返回。
    // 注意：当前实现为单次连接，不自动重连。如需重连逻辑，应在外部调用点循环。
    {
        // 检查停止标志
        if stop.load(Ordering::Relaxed) {
            return;
        }

        // 发起 SSE GET 请求
        let mut request = client.get(sse_url).header("Accept", "text/event-stream");
        for (key, value) in &headers {
            request = request.header(key, value);
        }
        let (result, initial_buffer) = match initial_stream {
            // Finite handshake-only endpoints predate persistent SSE support.
            // Keep their reconnect behavior, while normal indefinite streams retain
            // the original response and its session-specific message endpoint.
            Some((response, buffer)) if response.content_length().is_some() => {
                drop(response);
                (request.send().await, buffer)
            }
            Some((response, buffer)) => (Ok(response), buffer),
            None => (request.send().await, Vec::new()),
        };

        let response = match result {
            Ok(r) => r,
            Err(e) => {
                let _ = tx
                    .send(SseReaderEvent::Disconnected {
                        reason: format!("{}: {e}", t("mcp.transport.sseConnectFailed")),
                    })
                    .await;
                return;
            }
        };

        if !response.status().is_success() {
            let _ = tx
                .send(SseReaderEvent::Disconnected {
                    reason: t_with_params(
                        "mcp.transport.sseEndpointHttpError",
                        &[("status", &response.status().to_string())],
                    ),
                })
                .await;
            return;
        }

        // 使用 bytes_stream 读取 SSE events
        let first =
            futures::stream::once(async move { Ok::<_, reqwest::Error>(initial_buffer.into()) });
        let mut stream = Box::pin(futures::StreamExt::chain(first, response.bytes_stream()));
        let mut buffer = Vec::new();

        while let Some(chunk_result) = tokio_stream::StreamExt::next(&mut stream).await {
            // 检查停止标志
            if stop.load(Ordering::Relaxed) {
                return;
            }

            let chunk = match chunk_result {
                Ok(bytes) => bytes,
                Err(e) => {
                    let _ = tx
                        .send(SseReaderEvent::Disconnected {
                            reason: format!("{}: {e}", t("mcp.transport.sseStreamReadError")),
                        })
                        .await;
                    return;
                }
            };

            buffer.extend_from_slice(&chunk);
            if buffer.len() > 1024 * 1024 {
                let _ = tx
                    .send(SseReaderEvent::Disconnected {
                        reason: "SSE event exceeds 1 MiB".into(),
                    })
                    .await;
                return;
            }
            while let Some((event_end, separator_len)) = next_sse_frame(&buffer) {
                let event_text =
                    String::from_utf8_lossy(&buffer[..event_end]).replace("\r\n", "\n");
                buffer.drain(..event_end + separator_len);

                // 解析 SSE event data
                for data in sse_event_data_chunks(&event_text) {
                    if data.is_empty() || data == "[DONE]" {
                        continue;
                    }
                    // 解析 JSON-RPC 消息
                    if let Ok(message) = serde_json::from_str::<McpJsonRpcMessage>(&data) {
                        notify_inbound_message(
                            metadata_change_callback.as_ref(),
                            notification_callback.as_ref(),
                            &message,
                        );
                        if tx.send(SseReaderEvent::Message(message)).await.is_err() {
                            // channel 关闭，退出
                            return;
                        }
                    }
                }
            }
        }

        // Stream 结束（EOF）
        let _ = tx
            .send(SseReaderEvent::Disconnected {
                reason: "SSE stream EOF".to_string(),
            })
            .await;
        return;
    }
}

fn notify_metadata_change(
    callback: Option<&McpMetadataChangeObserver>,
    message: &McpJsonRpcMessage,
) {
    let McpJsonRpcMessage::Notification(notification) = message else {
        return;
    };
    let kind = match notification.method.as_str() {
        "notifications/tools/list_changed" => McpMetadataChangeKind::Tools,
        "notifications/resources/list_changed" => McpMetadataChangeKind::Resources,
        "notifications/prompts/list_changed" => McpMetadataChangeKind::Prompts,
        _ => return,
    };
    if let Some(callback) = callback {
        callback.notify(kind);
    }
}

fn notify_inbound_message(
    metadata_callback: Option<&McpMetadataChangeObserver>,
    notification_callback: Option<&McpNotificationObserver>,
    message: &McpJsonRpcMessage,
) {
    notify_metadata_change(metadata_callback, message);
    let McpJsonRpcMessage::Notification(notification) = message else {
        return;
    };
    if let Some(callback) = notification_callback {
        callback.notify(notification.method.clone(), notification.params.clone());
    }
}

/// 从 SSE event stream body 中解析目标 JSON-RPC response（可选）。
///
/// 如果目标响应不存在，返回 None。
fn parse_sse_jsonrpc_response_body_optional(
    body: &str,
    target_id: &str,
) -> Option<McpJsonRpcWireResponse> {
    for event_data in sse_event_data_chunks(body) {
        let data = event_data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        if let Ok(McpJsonRpcMessage::Response(response)) =
            serde_json::from_str::<McpJsonRpcMessage>(data)
        {
            if response.id.as_stable_string() == target_id {
                return Some(response);
            }
        }
    }
    None
}

fn terminate_stdio_child(child: &mut std::process::Child) {
    // Unix：子进程是独立进程组组长，先终止整组（含孙进程），再回收直接子进程。
    #[cfg(unix)]
    {
        let process_group_id = child.id() as i32;
        if process_group_id > 0 {
            unsafe {
                let _ = libc::kill(-process_group_id, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
}

/// Describes local stdio process ownership, not filesystem/network isolation.
pub fn stdio_process_lifetime() -> &'static str {
    if cfg!(windows) {
        "windows_job_before_resume"
    } else if cfg!(unix) {
        "unix_process_group"
    } else {
        "direct_child"
    }
}

impl TransportConnection {
    pub fn set_protocol_version(&mut self, version: &str) {
        self.config
            .headers
            .retain(|key, _| !key.eq_ignore_ascii_case("MCP-Protocol-Version"));
        self.config
            .headers
            .insert("MCP-Protocol-Version".into(), version.into());
    }

    fn check_network_url(&self, url: &str, context: &str) -> Result<(), McpError> {
        let Some(network_guard) = self.config.network_guard.as_ref() else {
            return Ok(());
        };
        network_guard.check_url(url).map_err(|error| McpError::Io {
            context: format!("{}{}", context, t("mcp.transport.blockedByNetworkSandbox")),
            description: error.to_string(),
        })
    }
    /// 创建传输连接。
    ///
    /// `config` 是传输配置；返回值是未连接的传输连接实例。
    pub fn new(config: TransportConfig) -> Self {
        let max_buffer_size = config.max_buffer_size;
        Self {
            config,
            state: TransportState::Disconnected,
            child: None,
            #[cfg(windows)]
            stdio_job: None,
            stdio_message_router: None,
            stdio_reader_thread: None,
            request_id: 0,
            http_client: None,
            http_session_id: Arc::new(StdMutex::new(None)),
            runtime: None,
            runtime_handle: None,
            sse_endpoint: None,
            sse_message_endpoint: None,
            sse_message_router: None,
            sse_reader_stop: None,
            sse_reader_task: None,
            sse_dispatcher_task: None,
            websocket_sink: None,
            websocket_read: None,
            ws_reconnect_attempts: 0,
            ws_reconnect_start_time: None,
            ws_last_reconnect_attempt: None,
            ws_message_buffer: VecDeque::with_capacity(max_buffer_size),
            ws_last_sent_id: None,
            ws_last_pong_time: None,
            ws_last_keepalive_time: None,
            ws_last_tick_time: None,
            ws_permanently_closed: false,
        }
    }

    /// 获取当前状态。
    pub fn state(&self) -> &TransportState {
        &self.state
    }

    /// 是否已连接。
    pub fn is_connected(&self) -> bool {
        self.state == TransportState::Connected
    }

    pub(crate) fn http_session_state(&self) -> Arc<StdMutex<Option<String>>> {
        Arc::clone(&self.http_session_id)
    }

    #[cfg(test)]
    pub(crate) fn sse_is_caller_runtime_owned(&self) -> bool {
        self.config.transport_type == TransportType::Sse
            && self.runtime.is_none()
            && self.sse_reader_task.is_some()
            && self.sse_dispatcher_task.is_some()
    }

    fn current_http_session_id(&self) -> Result<Option<String>, McpError> {
        self.http_session_id
            .lock()
            .map(|session_id| session_id.clone())
            .map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP session lock poisoned".to_string(),
            })
    }

    fn update_http_session_id(&self, session_id: String) -> Result<(), McpError> {
        *self
            .http_session_id
            .lock()
            .map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP session lock poisoned".to_string(),
            })? = Some(session_id);
        Ok(())
    }

    fn clear_http_session_id(&self) -> Result<(), McpError> {
        *self
            .http_session_id
            .lock()
            .map_err(|_| McpError::InvalidInput {
                reason: "MCP HTTP session lock poisoned".to_string(),
            })? = None;
        Ok(())
    }

    fn runtime_handle(&self) -> Result<tokio::runtime::Handle, McpError> {
        self.runtime
            .as_ref()
            .map(|runtime| runtime.handle().clone())
            .or_else(|| self.runtime_handle.clone())
            .ok_or(McpError::NotConnected)
    }

    /// 建立连接。
    ///
    /// 根据传输类型建立连接：
    /// - Stdio: 启动子进程
    /// - Sse: 建立 HTTP SSE 连接
    /// - StreamableHttp: 建立 HTTP 流式连接
    pub fn connect(&mut self) -> Result<(), McpError> {
        self.state = TransportState::Connecting;

        let result = match self.config.transport_type {
            TransportType::Stdio => self.connect_stdio(),
            TransportType::Sse => self.connect_sse(),
            TransportType::StreamableHttp => self.connect_streamable_http(),
            TransportType::WebSocket => self.connect_websocket(),
        };
        if let Err(error) = &result {
            self.state = TransportState::Error(error.to_string());
        }
        result
    }

    pub(crate) async fn connect_sse_on_current_runtime(
        config: TransportConfig,
    ) -> Result<Self, McpError> {
        let mut connection = Self::new(config);
        connection.connect_sse_async().await?;
        Ok(connection)
    }

    /// 建立 stdio 连接。
    fn connect_stdio(&mut self) -> Result<(), McpError> {
        let command = self
            .config
            .command
            .as_ref()
            .ok_or_else(|| McpError::InvalidInput {
                reason: t("mcp.transport.stdioRequiresCommand"),
            })?;

        let mut cmd = Command::new(command);
        cmd.args(&self.config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(directory) = self.config.working_directory.as_deref() {
            if !directory.trim().is_empty() {
                cmd.current_dir(directory);
            }
        }

        let inherited_path = std::env::var_os("PATH")
            .or_else(|| std::env::var_os("Path"))
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let configured_path = self
            .config
            .env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value.as_str())
            .unwrap_or_default();
        let merged_path = merge_stdio_path(configured_path, &inherited_path);

        cmd.env_clear();
        for (key, value) in std::env::vars_os() {
            if Self::is_safe_inherited_stdio_env_key(&key) {
                cmd.env(&key, &value);
            }
        }
        // Bundled runtimes need their own DLL/module roots even when the
        // parent application deliberately keeps the global environment clean.
        if !merged_path.is_empty() {
            cmd.env("PATH", &merged_path);
        }

        // Only safe parent variables are inherited above. Explicit server env
        // is user configuration: auth tokens/passwords are required by many
        // MCP servers and must not be rejected merely because of their names.
        for (key, value) in &self.config.env {
            if !key.eq_ignore_ascii_case("PATH") {
                cmd.env(key, value);
            }
        }

        // Installed packages are content-bound authorization identities. Python's
        // implicit bytecode cache must not mutate that identity on first import.
        // Scope this to plugin processes; ordinary user-configured MCP env stays intact.
        if self
            .config
            .env
            .keys()
            .any(|key| key.eq_ignore_ascii_case("PLUGIN_ROOT"))
        {
            cmd.env("PYTHONDONTWRITEBYTECODE", "1");
        }

        if let Some(directory) = self.config.working_directory.as_deref()
            && !directory.trim().is_empty()
        {
            cmd.env("POEMAI_WORKSPACE_ROOT", directory);
        }
        let command_description = format!(
            "{} [arguments redacted]",
            std::path::Path::new(command)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );
        #[cfg(windows)]
        let (mut child, stdio_job) = poem_sandbox::windows_stdio_job::spawn_stdio_in_job(&mut cmd)
            .map_err(|e| McpError::Io {
                context: t("mcp.transport.startServerFailed"),
                description: format!("{command_description}: {e}"),
            })?;
        // Unix 上没有 Job Object，用独立进程组保证清理时能终止整棵进程树。
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(not(windows))]
        let mut child = cmd.spawn().map_err(|e| McpError::Io {
            context: t("mcp.transport.startServerFailed"),
            description: format!("{command_description}: {e}"),
        })?;
        if let Some(stderr) = child.stderr.take() {
            let stderr_thread = std::thread::Builder::new()
                .name("poem-mcp-stdio-stderr".to_string())
                .spawn(move || {
                    let mut reader = BufReader::new(stderr);
                    let mut line = String::new();
                    let mut window = Instant::now();
                    let mut lines = 0usize;
                    loop {
                        match read_bounded_line(&mut reader, &mut line, MAX_STDERR_LINE_BYTES) {
                            Ok(0) => break,
                            Ok(_) => {
                                if window.elapsed() >= Duration::from_secs(1) {
                                    window = Instant::now();
                                    lines = 0;
                                }
                                if lines < 100 {
                                    eprintln!(
                                        "[mcp-stdio] {}",
                                        crate::redact_diagnostic(line.trim_end())
                                    );
                                }
                                lines = lines.saturating_add(1);
                            }
                            Err(_) => {
                                eprintln!(
                                    "[mcp-stdio] stderr closed after read error or resource limit"
                                );
                                break;
                            }
                        }
                    }
                });
            if let Err(error) = stderr_thread {
                #[cfg(windows)]
                stdio_job.terminate();
                terminate_stdio_child(&mut child);
                let _ = child.wait();
                return Err(McpError::Io {
                    context: "start MCP stdio stderr reader".into(),
                    description: error.to_string(),
                });
            }
        }
        let stdout = child.stdout.take().ok_or_else(|| McpError::Io {
            context: t("mcp.transport.getStdoutFailed"),
            description: t("mcp.transport.stdoutUnavailable"),
        })?;

        let router = StdioMessageRouter::new(self.config.max_buffer_size);
        let reader_router = Arc::clone(&router);
        let metadata_callback = self.config.metadata_change_callback.clone();
        let notification_callback = self.config.notification_callback.clone();
        let reader_command = command_description.clone();
        let reader_thread = std::thread::Builder::new()
            .name("poem-mcp-stdio-reader".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = String::new();
                    match read_bounded_line(&mut reader, &mut line, MAX_STDIO_FRAME_BYTES) {
                        Ok(0) => {
                            reader_router.disconnect(format!("MCP stdio stdout closed: {reader_command}"));
                            break;
                        }
                        Ok(_) => match TransportConnection::parse_jsonrpc_message_line(&line) {
                            Ok(message) => {
                                notify_inbound_message(
                                    metadata_callback.as_ref(),
                                    notification_callback.as_ref(),
                                    &message,
                                );
                                let should_route = match &message {
                                    McpJsonRpcMessage::Response(_)
                                    | McpJsonRpcMessage::Request(_) => true,
                                    McpJsonRpcMessage::Notification(notification) => matches!(
                                        notification.method.as_str(),
                                        "notifications/elicitationComplete"
                                            | "notifications/elicitation/complete"
                                    ),
                                };
                                if should_route
                                    && let Err(error) = reader_router.route_message(message)
                                {
                                    tracing::error!(%error, "MCP stdio reader router failed");
                                    break;
                                }
                            }
                            Err(error) => {
                                reader_router.disconnect(format!(
                                    "invalid MCP stdio JSON-RPC message from {reader_command}: {error}; output={}",
                                    crate::redact_diagnostic(&truncate_stdio_diagnostic(&line))
                                ));
                                break;
                            }
                        },
                        Err(error) => {
                            reader_router
                                .disconnect(format!("failed to read MCP stdio stdout: {error}"));
                            break;
                        }
                    }
                }
            });
        let reader_thread = match reader_thread {
            Ok(reader_thread) => reader_thread,
            Err(error) => {
                #[cfg(windows)]
                stdio_job.terminate();
                terminate_stdio_child(&mut child);
                let _ = child.wait();
                return Err(McpError::Io {
                    context: "start MCP stdio reader".to_string(),
                    description: error.to_string(),
                });
            }
        };

        self.child = Some(child);
        #[cfg(windows)]
        {
            self.stdio_job = Some(stdio_job);
        }
        self.stdio_message_router = Some(router);
        self.stdio_reader_thread = Some(reader_thread);
        self.state = TransportState::Connected;
        Ok(())
    }

    fn is_safe_inherited_stdio_env_key(key: &std::ffi::OsStr) -> bool {
        let Some(key) = key.to_str() else {
            return false;
        };
        [
            "PATH",
            "PATHEXT",
            "SYSTEMROOT",
            "WINDIR",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "COMMONPROGRAMFILES",
            "COMMONPROGRAMFILES(X86)",
            "PROGRAMDATA",
            "PROCESSOR_ARCHITECTURE",
            "PROCESSOR_ARCHITEW6432",
            "COMPLUS_VERSION",
            "COMPLUS_INSTALLROOT",
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "PUBLIC",
            "HOMEDRIVE",
            "HOMEPATH",
            "USERNAME",
            "USERDOMAIN",
            "TEMP",
            "TMP",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
        ]
        .iter()
        .any(|allowed| key.eq_ignore_ascii_case(allowed))
    }

    ///
    /// 使用 tokio-tungstenite 统一处理 ws:// 和 wss:// 连接。
    /// 支持 TLS (wss://) 和明文 (ws://) 两种模式。
    /// 支持通过 `TransportConfig::headers` 设置自定义 HTTP 请求头。
    fn connect_websocket(&mut self) -> Result<(), McpError> {
        let url = self
            .config
            .url
            .as_ref()
            .ok_or_else(|| McpError::InvalidInput {
                reason: t("mcp.transport.websocketRequiresUrl"),
            })?;
        let parsed = url::Url::parse(url).map_err(|error| McpError::InvalidInput {
            reason: t_with_params(
                "mcp.transport.websocketUrlInvalid",
                &[("error", &error.to_string())],
            ),
        })?;
        self.check_network_url(url, &t("mcp.transport.connectWebsocket"))?;
        let scheme = parsed.scheme();
        if scheme != "ws" && scheme != "wss" {
            return Err(McpError::InvalidInput {
                reason: t_with_params(
                    "mcp.transport.websocketUnsupportedScheme",
                    &[("scheme", scheme)],
                ),
            });
        }

        // 创建 Tokio 运行时（如果还没有）
        if self.runtime.is_none() {
            self.runtime = Some(Runtime::new().map_err(|e| McpError::Io {
                context: t("mcp.transport.createRuntimeFailed"),
                description: crate::error::redact_url_query(&e.to_string()),
            })?);
        }
        let runtime = self.runtime_handle()?;

        // 构建自定义请求头
        let mut request =
            tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(url)
                .map_err(|e| McpError::InvalidInput {
                    reason: t_with_params(
                        "mcp.transport.buildWebsocketRequestFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;
        for (key, value) in &self.config.headers {
            use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
            if let Ok(header_name) = HeaderName::from_bytes(key.as_bytes()) {
                if let Ok(header_value) = HeaderValue::from_str(value) {
                    request.headers_mut().insert(header_name, header_value);
                }
            }
        }

        // 使用 tokio-tungstenite 连接 WebSocket（自动处理 ws/wss）
        let ws_stream =
            runtime.block_on_checked(crate::transport_network::connect_websocket(
                request,
                self.config.network_guard.as_ref(),
                self.config.timeout,
            ))??;

        // 分离读写流
        let (sink, read_stream) = futures::StreamExt::split(ws_stream);
        self.websocket_sink = Some(sink);
        self.websocket_read = Some(read_stream);
        self.state = TransportState::Connected;

        // 初始化 WebSocket 增强状态
        let now = Instant::now();
        self.ws_last_pong_time = Some(now);
        self.ws_last_keepalive_time = Some(now);
        self.ws_last_tick_time = Some(now);
        self.ws_reconnect_attempts = 0;
        self.ws_reconnect_start_time = None;
        self.ws_last_reconnect_attempt = None;
        self.ws_permanently_closed = false;

        Ok(())
    }

    /// 建立 SSE 连接。
    ///
    /// 创建 HTTP 客户端，验证 SSE 端点可用性，并启动后台持久读线程。
    /// 后台 task 持续读取 SSE stream，将解析后的 JSON-RPC 消息通过 mpsc channel
    /// 发送给主线程，确保不会丢失服务端主动推送的 notifications/requests。
    fn connect_sse(&mut self) -> Result<(), McpError> {
        let url = self
            .config
            .url
            .as_ref()
            .ok_or_else(|| McpError::InvalidInput {
                reason: t("mcp.transport.sseRequiresUrl"),
            })?;
        self.check_network_url(url, &t("mcp.transport.connectMcpSse"))?;

        // 创建 HTTP 客户端（不设全局超时，SSE stream 是长连接）
        let client = sse_client_builder(&url, self.config.network_guard.as_ref())
            .connect_timeout(self.config.timeout)
            .build()
            .map_err(|e| McpError::Io {
                context: t("mcp.transport.createHttpClientFailed"),
                description: crate::error::redact_url_query(&e.to_string()),
            })?;

        // 创建 Tokio 运行时
        let runtime = Runtime::new().map_err(|e| McpError::Io {
            context: t("mcp.transport.createRuntimeFailed"),
            description: crate::error::redact_url_query(&e.to_string()),
        })?;

        // 第一步：发送初始 GET 请求，读取 SSE stream 直到获取 endpoint 事件。
        // 这一步是同步的，因为我们需要 endpoint URL 才能继续。
        let url_clone = url.clone();
        let client_clone = client.clone();
        let (status, content_type, initial_bytes, sse_response) =
            runtime.block_on_checked(async {
                let mut request = client_clone
                    .get(&url_clone)
                    .header("Accept", "text/event-stream");
                for (key, value) in &self.config.headers {
                    request = request.header(key, value);
                }
                let response = tokio::time::timeout(self.config.timeout, request.send())
                    .await
                    .map_err(|_| McpError::TimedOut)?
                    .map_err(|error| McpError::Io {
                        context: "SSE handshake".into(),
                        description: error.to_string(),
                    })?;
                let status = response.status();
                let content_type = response
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                let (response, initial_body) =
                    read_sse_handshake(response, self.config.timeout).await?;
                Ok::<_, McpError>((status, content_type, initial_body, response))
            })??;

        let initial_body = String::from_utf8_lossy(&initial_bytes).replace("\r\n", "\n");
        if !status.is_success() {
            return Err(McpError::Io {
                context: t("mcp.transport.sseEndpointReturnedError"),
                description: format!("HTTP {status}: {initial_body}"),
            });
        }
        if !content_type
            .split(';')
            .any(|part| part.trim().eq_ignore_ascii_case("text/event-stream"))
            && !looks_like_sse_event_stream(&initial_body)
        {
            return Err(McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.sseNotEventStream",
                    &[("contentType", &content_type)],
                ),
            });
        }
        let message_endpoint = sse_endpoint_event_message_url(&initial_body, url)
            .map_err(|reason| McpError::Parse { reason })?
            .unwrap_or_else(|| format!("{}/message", url.trim_end_matches('/')));

        // 第二步：启动后台持久 SSE 读线程。
        // 后台 task 继续读取握手所使用的同一 SSE stream，
        // 将解析后的 JSON-RPC 消息通过 channel 发送给主线程。
        // 使用 Arc<Mutex<>> 包装 receiver 以支持在 async block 中使用。
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = channel::<SseReaderEvent>(256);
        let message_router = SseMessageRouter::new(
            SSE_CONNECTION_GENERATION.fetch_add(1, Ordering::SeqCst),
            256,
        );
        let sse_url = url.clone();
        let reader_client = client.clone();
        let reader_headers = self.config.headers.clone();
        let reader_stop = stop_flag.clone();

        let metadata_change_callback = self.config.metadata_change_callback.clone();
        let notification_callback = self.config.notification_callback.clone();
        let reader_task = runtime.spawn(async move {
            sse_persistent_reader(
                reader_client,
                &sse_url,
                reader_headers,
                tx,
                reader_stop,
                metadata_change_callback,
                notification_callback,
                Some((sse_response, initial_bytes)),
            )
            .await;
        });
        let dispatcher_router = Arc::clone(&message_router);
        let dispatcher_task = runtime.spawn(async move {
            while let Some(event) = rx.recv().await {
                match event {
                    SseReaderEvent::Message(message) => {
                        let _ = dispatcher_router.route_message(message);
                    }
                    SseReaderEvent::Disconnected { reason } => {
                        dispatcher_router.disconnect(reason);
                        return;
                    }
                }
            }
            dispatcher_router.disconnect("SSE reader channel closed");
        });

        self.http_client = Some(client);
        self.runtime = Some(runtime);
        self.sse_endpoint = Some(url.clone());
        self.sse_message_endpoint = Some(message_endpoint);
        self.sse_message_router = Some(message_router);
        self.sse_reader_stop = Some(stop_flag);
        self.sse_reader_task = Some(reader_task);
        self.sse_dispatcher_task = Some(dispatcher_task);
        self.state = TransportState::Connected;
        Ok(())
    }

    async fn connect_sse_async(&mut self) -> Result<(), McpError> {
        let url = self
            .config
            .url
            .clone()
            .ok_or_else(|| McpError::InvalidInput {
                reason: t("mcp.transport.sseRequiresUrl"),
            })?;
        self.check_network_url(&url, &t("mcp.transport.connectMcpSseAction"))?;
        let client = sse_client_builder(&url, self.config.network_guard.as_ref())
            .connect_timeout(self.config.timeout)
            .build()
            .map_err(|error| McpError::Io {
                context: t("mcp.transport.createHttpClientFailed"),
                description: error.to_string(),
            })?;
        let mut request = client.get(&url).header("Accept", "text/event-stream");
        for (key, value) in &self.config.headers {
            request = request.header(key, value);
        }
        let response = tokio::time::timeout(self.config.timeout, request.send())
            .await
            .map_err(|_| McpError::TimedOut)?
            .map_err(|error| McpError::Io {
                context: "SSE handshake".into(),
                description: error.to_string(),
            })?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let (sse_response, initial_bytes) =
            read_sse_handshake(response, self.config.timeout).await?;
        let initial_body = String::from_utf8_lossy(&initial_bytes).replace("\r\n", "\n");
        if !status.is_success() {
            return Err(McpError::Io {
                context: t("mcp.transport.sseEndpointReturnedError"),
                description: format!("HTTP {status}: {initial_body}"),
            });
        }
        if !content_type
            .split(';')
            .any(|part| part.trim().eq_ignore_ascii_case("text/event-stream"))
            && !looks_like_sse_event_stream(&initial_body)
        {
            return Err(McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.sseNotEventStream",
                    &[("contentType", &content_type)],
                ),
            });
        }
        let message_endpoint = sse_endpoint_event_message_url(&initial_body, &url)
            .map_err(|reason| McpError::Parse { reason })?
            .unwrap_or_else(|| format!("{}/message", url.trim_end_matches('/')));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = channel::<SseReaderEvent>(256);
        let message_router = SseMessageRouter::new(
            SSE_CONNECTION_GENERATION.fetch_add(1, Ordering::SeqCst),
            256,
        );
        let reader_client = client.clone();
        let reader_headers = self.config.headers.clone();
        let reader_stop = stop_flag.clone();
        let reader_url = url.clone();
        let metadata_change_callback = self.config.metadata_change_callback.clone();
        let notification_callback = self.config.notification_callback.clone();
        let reader_task = tokio::spawn(async move {
            sse_persistent_reader(
                reader_client,
                &reader_url,
                reader_headers,
                tx,
                reader_stop,
                metadata_change_callback,
                notification_callback,
                Some((sse_response, initial_bytes)),
            )
            .await;
        });
        let dispatcher_router = Arc::clone(&message_router);
        let dispatcher_task = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                match event {
                    SseReaderEvent::Message(message) => {
                        let _ = dispatcher_router.route_message(message);
                    }
                    SseReaderEvent::Disconnected { reason } => {
                        dispatcher_router.disconnect(reason);
                        return;
                    }
                }
            }
            dispatcher_router.disconnect("SSE reader channel closed");
        });
        self.http_client = Some(client);
        self.runtime_handle = Some(tokio::runtime::Handle::current());
        self.sse_endpoint = Some(url);
        self.sse_message_endpoint = Some(message_endpoint);
        self.sse_message_router = Some(message_router);
        self.sse_reader_stop = Some(stop_flag);
        self.sse_reader_task = Some(reader_task);
        self.sse_dispatcher_task = Some(dispatcher_task);
        self.state = TransportState::Connected;
        Ok(())
    }

    /// 建立流式 HTTP 连接。
    ///
    /// 创建 HTTP 客户端。
    fn connect_streamable_http(&mut self) -> Result<(), McpError> {
        let url = self
            .config
            .url
            .as_ref()
            .ok_or_else(|| McpError::InvalidInput {
                reason: t("mcp.transport.streamableHttpRequiresUrl"),
            })?;
        self.check_network_url(url, &t("mcp.transport.connectMcpStreamableHttp"))?;

        // 创建 HTTP 客户端
        let client = crate::transport_network::checked_http_builder(
            Client::builder(),
            self.config.network_guard.as_ref(),
        )
        .timeout(self.config.timeout)
        // Local Streamable HTTP MCP bridges must not be routed through
        // inherited corporate/system proxies. Remote endpoints remain
        // governed by NetworkGuard and explicit headers.
        .no_proxy()
        .build()
        .map_err(|e| McpError::Io {
            context: t("mcp.transport.createHttpClientFailed"),
            description: crate::error::redact_url_query(&e.to_string()),
        })?;

        // 创建 Tokio 运行时
        let runtime = Runtime::new().map_err(|e| McpError::Io {
            context: t("mcp.transport.createRuntimeFailed"),
            description: crate::error::redact_url_query(&e.to_string()),
        })?;

        self.http_client = Some(client);
        self.runtime = Some(runtime);
        self.state = TransportState::Connected;
        Ok(())
    }

    /// 发送请求并接收响应。
    ///
    /// `request` 是 JSON-RPC 请求；返回值是 JSON-RPC 响应。
    pub fn send_request(
        &mut self,
        request: McpJsonRpcRequest,
    ) -> Result<McpJsonRpcResponse, McpError> {
        if !self.is_connected() {
            return Err(McpError::NotConnected);
        }

        match self.config.transport_type {
            TransportType::Stdio => self.send_request_stdio(request),
            TransportType::Sse => self.send_request_sse(request),
            TransportType::StreamableHttp => self.send_request_streamable_http(request),
            TransportType::WebSocket => self.send_request_websocket(request),
        }
    }

    /// 发送标准 JSON-RPC wire 请求并接收标准响应。
    ///
    /// 该方法用于真实 MCP provider，避免把内部简化结构 `params_json` 误发到 wire。
    pub fn send_wire_request(
        &mut self,
        request: McpJsonRpcWireRequest,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        if !self.is_connected() {
            return Err(McpError::NotConnected);
        }

        let is_initialize = request.method == "initialize";
        let response = match self.config.transport_type {
            TransportType::Stdio => self.send_wire_request_stdio(request),
            TransportType::Sse => self.send_wire_request_sse(request),
            TransportType::StreamableHttp => self.send_wire_request_streamable_http(request),
            TransportType::WebSocket => self.send_wire_request_websocket(request),
        }?;
        self.apply_negotiated_protocol_version(is_initialize, &response);
        Ok(response)
    }

    pub fn send_wire_request_with_control(
        &mut self,
        request: McpJsonRpcWireRequest,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        control.check()?;
        let is_initialize = request.method == "initialize";
        let result = match self.config.transport_type {
            TransportType::StreamableHttp => {
                self.send_wire_request_streamable_http_with_control(request, control)
            }
            TransportType::Stdio => self.send_wire_request_stdio_with_control(request, control),
            TransportType::Sse => self.send_wire_request_sse_with_control(request, control),
            TransportType::WebSocket => self.send_wire_request_websocket(request),
        };
        control.check()?;
        let response = result?;
        self.apply_negotiated_protocol_version(is_initialize, &response);
        Ok(response)
    }

    fn apply_negotiated_protocol_version(
        &mut self,
        is_initialize: bool,
        response: &McpJsonRpcWireResponse,
    ) {
        if !is_initialize || response.error.is_some() {
            return;
        }
        let Some(version) = response
            .result
            .as_ref()
            .and_then(|result| result.get("protocolVersion"))
            .and_then(serde_json::Value::as_str)
        else {
            return;
        };
        self.set_protocol_version(version);
    }
    /// 从一行文本解析标准 JSON-RPC 消息。
    ///
    /// `line` 是传输层读到的一行 JSON；返回值可能是 request、notification 或 response。
    /// 该 helper 为后续 stdio/SSE 持续读循环提供统一解析入口。
    pub fn parse_jsonrpc_message_line(line: &str) -> Result<McpJsonRpcMessage, McpError> {
        // Windows-launched Python processes may emit/echo an UTF-8 BOM on the
        // first stdio line. JSON-RPC is UTF-8 JSON and the BOM is not part of
        // the JSON value, so remove it at the transport boundary. This keeps
        // all MCP servers interoperable without weakening JSON validation.
        let normalized = line.trim_start_matches('\u{feff}').trim();
        serde_json::from_str(normalized).map_err(|e| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.parseJsonRpcLineFailed",
                &[("error", &e.to_string())],
            ),
        })
    }

    /// 将标准 JSON-RPC 消息序列化为一行文本。
    ///
    /// 返回值不包含行尾换行；调用方根据具体 transport 决定是否追加 `\n`。
    pub fn serialize_jsonrpc_message_line(message: &McpJsonRpcMessage) -> Result<String, McpError> {
        serde_json::to_string(message).map_err(|e| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.serializeJsonRpcLineFailed",
                &[("error", &e.to_string())],
            ),
        })
    }

    /// 发送标准 JSON-RPC 请求，并在等待响应期间处理 server-to-client elicitation。
    ///
    /// 当前完整分发支持 stdio 和 WebSocket；SSE/streamable HTTP 还缺持续事件流 reader。
    /// `server_name` 是当前 MCP 连接名称；`elicitation_handler` 用于响应服务端主动发起的
    /// elicitation request/notification。
    pub fn send_jsonrpc_request_with_elicitation_dispatch<R, H>(
        &mut self,
        server_name: &str,
        request: McpJsonRpcWireRequest,
        elicitation_handler: &mut McpElicitationHandler<R, H>,
    ) -> Result<McpJsonRpcWireResponse, McpError>
    where
        R: McpElicitationResponder,
        H: McpElicitationHookRuntime,
    {
        if !self.is_connected() {
            return Err(McpError::NotConnected);
        }

        match self.config.transport_type {
            TransportType::Stdio => self.send_jsonrpc_request_stdio_with_elicitation_dispatch(
                server_name,
                request,
                elicitation_handler,
            ),
            TransportType::Sse => {
                let message_url = self
                    .sse_message_endpoint
                    .clone()
                    .ok_or(McpError::NotConnected)?;
                self.send_jsonrpc_request_sse_with_elicitation_dispatch(
                    server_name,
                    &message_url,
                    request,
                    elicitation_handler,
                )
            }
            TransportType::StreamableHttp => {
                let url = self.config.url.clone().ok_or(McpError::NotConnected)?;
                self.send_jsonrpc_request_remote_with_elicitation_dispatch(
                    server_name,
                    &url,
                    request,
                    "HTTP",
                    elicitation_handler,
                )
            }
            TransportType::WebSocket => self
                .send_jsonrpc_request_websocket_with_elicitation_dispatch(
                    server_name,
                    request,
                    elicitation_handler,
                ),
        }
    }

    /// 发送请求，同时处理服务端发起的 elicitation 并响应取消信号。
    pub fn send_jsonrpc_request_with_elicitation_runtime_and_control(
        &mut self,
        server_name: &str,
        request: McpJsonRpcWireRequest,
        elicitation_runtime: &dyn crate::McpElicitationRuntime,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        if !self.is_connected() {
            return Err(McpError::NotConnected);
        }
        control.check()?;
        let result = match self.config.transport_type {
            TransportType::Stdio => self
                .send_jsonrpc_request_stdio_with_elicitation_runtime_and_control(
                    server_name,
                    request,
                    elicitation_runtime,
                    control,
                ),
            TransportType::Sse => {
                let message_url = self
                    .sse_message_endpoint
                    .clone()
                    .ok_or(McpError::NotConnected)?;
                self.send_jsonrpc_request_sse_with_elicitation_runtime_and_control(
                    server_name,
                    &message_url,
                    request,
                    elicitation_runtime,
                    control,
                )
            }
            TransportType::StreamableHttp => {
                let url = self.config.url.clone().ok_or(McpError::NotConnected)?;
                self.send_jsonrpc_request_remote_with_elicitation_runtime_and_control(
                    server_name,
                    &url,
                    request,
                    "HTTP",
                    elicitation_runtime,
                    control,
                )
            }
            TransportType::WebSocket => self
                .send_jsonrpc_request_websocket_with_elicitation_runtime_and_control(
                    server_name,
                    request,
                    elicitation_runtime,
                    control,
                ),
        };
        control.check()?;
        result
    }

    fn send_jsonrpc_request_stdio_with_elicitation_runtime_and_control(
        &mut self,
        server_name: &str,
        request: McpJsonRpcWireRequest,
        elicitation_runtime: &dyn crate::McpElicitationRuntime,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let router = self
            .stdio_message_router
            .as_ref()
            .cloned()
            .ok_or(McpError::NotConnected)?;
        let waiter = router.register(target_id)?;
        self.write_jsonrpc_message_line(&McpJsonRpcMessage::Request(request))?;
        let started = Instant::now();
        loop {
            control.check()?;
            if control.remaining().is_none() && started.elapsed() >= self.config.timeout {
                return Err(McpError::TimedOut);
            }
            if let Some(response) = waiter.try_recv()? {
                return Ok(response);
            }
            if let Some(message) = router.recv_unsolicited_timeout(Duration::from_millis(10))? {
                match elicitation_runtime.dispatch(server_name, message)? {
                    McpServerToClientDispatch::Response(response) => {
                        self.write_jsonrpc_message_line(&McpJsonRpcMessage::Response(response))?;
                    }
                    McpServerToClientDispatch::NotificationHandled
                    | McpServerToClientDispatch::Unhandled => {}
                }
            }
        }
    }

    fn send_jsonrpc_request_websocket_with_elicitation_runtime_and_control(
        &mut self,
        server_name: &str,
        request: McpJsonRpcWireRequest,
        elicitation_runtime: &dyn crate::McpElicitationRuntime,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        self.write_websocket_jsonrpc_message(&McpJsonRpcMessage::Request(request))?;
        loop {
            control.check()?;
            let message = self.read_websocket_jsonrpc_message()?;
            match message {
                McpJsonRpcMessage::Response(response)
                    if response.id.as_stable_string() == target_id =>
                {
                    return Ok(response);
                }
                McpJsonRpcMessage::Response(_) => {}
                other => match elicitation_runtime.dispatch(server_name, other)? {
                    McpServerToClientDispatch::Response(response) => self
                        .write_websocket_jsonrpc_message(&McpJsonRpcMessage::Response(response))?,
                    McpServerToClientDispatch::NotificationHandled
                    | McpServerToClientDispatch::Unhandled => {}
                },
            }
        }
    }

    fn send_jsonrpc_request_sse_with_elicitation_runtime_and_control(
        &mut self,
        server_name: &str,
        url: &str,
        request: McpJsonRpcWireRequest,
        elicitation_runtime: &dyn crate::McpElicitationRuntime,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let waiter = self.register_sse_response_waiter(target_id.clone())?;
        let (status, content_type, body) = self.post_jsonrpc_message_with_control(
            url,
            &McpJsonRpcMessage::Request(request),
            "SSE",
            control,
        )?;
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t("mcp.transport.sseJsonRpcRequestError"),
                description: format!("HTTP {status}: {body}"),
            });
        }
        if !is_sse_event_stream_response(&content_type, &body) {
            return serde_json::from_str(&body).map_err(|error| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.parseSseJsonRpcResponseFailed",
                    &[("error", &error.to_string())],
                ),
            });
        }
        if let Some(response) = parse_sse_jsonrpc_response_body_optional(&body, &target_id) {
            return Ok(response);
        }
        self.wait_for_sse_response_with_elicitation_runtime_and_control(
            server_name,
            waiter,
            url,
            elicitation_runtime,
            control,
        )
    }

    fn wait_for_sse_response_with_elicitation_runtime_and_control(
        &mut self,
        server_name: &str,
        mut waiter: SseResponseWaiter,
        url: &str,
        elicitation_runtime: &dyn crate::McpElicitationRuntime,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        enum WaitOutcome {
            Response(Result<McpJsonRpcWireResponse, McpError>),
            Unsolicited(Option<McpJsonRpcMessage>),
            Tick,
        }

        let runtime = self.runtime_handle()?;
        let unsolicited_rx = self
            .sse_message_router
            .as_ref()
            .ok_or(McpError::NotConnected)?
            .unsolicited_receiver();
        let started = Instant::now();
        loop {
            control.check()?;
            if control.remaining().is_none() && started.elapsed() >= self.config.timeout {
                return Err(McpError::TimedOut);
            }
            let outcome = runtime.block_on_checked(async {
                let mut unsolicited = unsolicited_rx.lock().await;
                tokio::select! {
                    response = waiter.receive() => WaitOutcome::Response(response),
                    message = unsolicited.recv() => WaitOutcome::Unsolicited(message),
                    _ = tokio::time::sleep(Duration::from_millis(10)) => WaitOutcome::Tick,
                }
            })?;
            match outcome {
                WaitOutcome::Response(response) => return response,
                WaitOutcome::Unsolicited(Some(message)) => {
                    match elicitation_runtime.dispatch(server_name, message)? {
                        McpServerToClientDispatch::Response(response) => {
                            let (status, _, body) = self.post_jsonrpc_message_with_control(
                                url,
                                &McpJsonRpcMessage::Response(response),
                                "SSE",
                                control,
                            )?;
                            if !status.is_success() {
                                return Err(McpError::Io {
                                    context: t("mcp.transport.sseElicitationPostError"),
                                    description: format!("HTTP {status}: {body}"),
                                });
                            }
                        }
                        McpServerToClientDispatch::NotificationHandled
                        | McpServerToClientDispatch::Unhandled => {}
                    }
                }
                WaitOutcome::Unsolicited(None) => {
                    return Err(McpError::Io {
                        context: "SSE unsolicited channel closed".to_string(),
                        description: t("mcp.transport.messageRouterExited"),
                    });
                }
                WaitOutcome::Tick => {}
            }
        }
    }

    fn send_jsonrpc_request_remote_with_elicitation_runtime_and_control(
        &mut self,
        server_name: &str,
        url: &str,
        request: McpJsonRpcWireRequest,
        context: &str,
        elicitation_runtime: &dyn crate::McpElicitationRuntime,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let (status, content_type, body) = self.post_jsonrpc_message_with_control(
            url,
            &McpJsonRpcMessage::Request(request),
            context,
            control,
        )?;
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                self.clear_http_session_id()?;
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t_with_params(
                    "mcp.transport.contextJsonRpcRequestError",
                    &[("context", context)],
                ),
                description: format!("HTTP {status}: {body}"),
            });
        }
        if is_sse_event_stream_response(&content_type, &body) {
            let metadata_change_callback = self.config.metadata_change_callback.clone();
            let notification_callback = self.config.notification_callback.clone();
            return parse_sse_jsonrpc_response_body_with_dispatch(
                &body,
                &target_id,
                context,
                |message| {
                    control.check()?;
                    notify_inbound_message(
                        metadata_change_callback.as_ref(),
                        notification_callback.as_ref(),
                        &message,
                    );
                    if let McpServerToClientDispatch::Response(response) =
                        elicitation_runtime.dispatch(server_name, message)?
                    {
                        let (status, _, response_body) = self.post_jsonrpc_message_with_control(
                            url,
                            &McpJsonRpcMessage::Response(response),
                            context,
                            control,
                        )?;
                        if !status.is_success() {
                            return Err(McpError::Io {
                                context: t_with_params(
                                    "mcp.elicitationPostError",
                                    &[("context", context)],
                                ),
                                description: format!("HTTP {status}: {response_body}"),
                            });
                        }
                    }
                    Ok(())
                },
            );
        }
        serde_json::from_str(&body).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.parseContextJsonRpcResponseFailed",
                &[("context", context), ("error", &error.to_string())],
            ),
        })
    }

    /// 通过 stdio 发送标准 JSON-RPC 请求并处理插队的 server-to-client 消息。
    fn send_jsonrpc_request_stdio_with_elicitation_dispatch<R, H>(
        &mut self,
        server_name: &str,
        request: McpJsonRpcWireRequest,
        elicitation_handler: &mut McpElicitationHandler<R, H>,
    ) -> Result<McpJsonRpcWireResponse, McpError>
    where
        R: McpElicitationResponder,
        H: McpElicitationHookRuntime,
    {
        let target_id = request.id.as_stable_string();
        let router = self
            .stdio_message_router
            .as_ref()
            .cloned()
            .ok_or(McpError::NotConnected)?;
        let waiter = router.register(target_id)?;
        self.write_jsonrpc_message_line(&McpJsonRpcMessage::Request(request))?;
        let deadline = Instant::now() + self.config.timeout;
        loop {
            if let Some(response) = waiter.try_recv()? {
                return Ok(response);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(McpError::TimedOut);
            }
            if let Some(message) =
                router.recv_unsolicited_timeout(remaining.min(Duration::from_millis(10)))?
            {
                match dispatch_server_to_client_elicitation(
                    server_name,
                    message,
                    elicitation_handler,
                )? {
                    McpServerToClientDispatch::Response(response) => {
                        self.write_jsonrpc_message_line(&McpJsonRpcMessage::Response(response))?;
                    }
                    McpServerToClientDispatch::NotificationHandled
                    | McpServerToClientDispatch::Unhandled => {}
                }
            }
        }
    }

    /// 通过 WebSocket 发送标准 JSON-RPC 请求并处理插队的 server-to-client 消息。
    fn send_jsonrpc_request_websocket_with_elicitation_dispatch<R, H>(
        &mut self,
        server_name: &str,
        request: McpJsonRpcWireRequest,
        elicitation_handler: &mut McpElicitationHandler<R, H>,
    ) -> Result<McpJsonRpcWireResponse, McpError>
    where
        R: McpElicitationResponder,
        H: McpElicitationHookRuntime,
    {
        let target_id = request.id.clone();
        self.write_websocket_jsonrpc_message(&McpJsonRpcMessage::Request(request))?;

        loop {
            let message = self.read_websocket_jsonrpc_message()?;
            match message {
                McpJsonRpcMessage::Response(response)
                    if response.id.as_stable_string() == target_id.as_stable_string() =>
                {
                    return Ok(response);
                }
                McpJsonRpcMessage::Response(_) => {}
                other => {
                    match dispatch_server_to_client_elicitation(
                        server_name,
                        other,
                        elicitation_handler,
                    )? {
                        McpServerToClientDispatch::Response(response) => {
                            self.write_websocket_jsonrpc_message(&McpJsonRpcMessage::Response(
                                response,
                            ))?;
                        }
                        McpServerToClientDispatch::NotificationHandled
                        | McpServerToClientDispatch::Unhandled => {}
                    }
                }
            }
        }
    }

    /// 通过 SSE 发送标准 JSON-RPC 请求并处理插队的 server-to-client 消息。
    ///
    /// 请求通过 POST 发送到 message 端点，响应和插队消息从持久读线程 channel 等待。
    fn send_jsonrpc_request_sse_with_elicitation_dispatch<R, H>(
        &mut self,
        server_name: &str,
        url: &str,
        request: McpJsonRpcWireRequest,
        elicitation_handler: &mut McpElicitationHandler<R, H>,
    ) -> Result<McpJsonRpcWireResponse, McpError>
    where
        R: McpElicitationResponder,
        H: McpElicitationHookRuntime,
    {
        let target_id = request.id.as_stable_string();
        let waiter = self.register_sse_response_waiter(target_id.clone())?;

        // 先通过 POST 发送请求
        let (status, content_type, body) =
            self.post_jsonrpc_message(url, &McpJsonRpcMessage::Request(request), "SSE")?;

        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                self.clear_http_session_id()?;
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t("mcp.transport.sseJsonRpcRequestError"),
                description: format!("HTTP {status}: {body}"),
            });
        }

        // 如果 POST 直接返回了 JSON 响应（非 SSE），直接解析
        if !is_sse_event_stream_response(&content_type, &body) {
            return serde_json::from_str(&body).map_err(|e| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.parseSseJsonRpcResponseFailed",
                    &[("error", &e.to_string())],
                ),
            });
        }

        // POST 返回了 SSE event-stream，从中解析响应并处理插队消息
        if let Some(response) = parse_sse_jsonrpc_response_body_optional(&body, &target_id) {
            return Ok(response);
        }

        // 从持久读线程 channel 等待响应，同时处理插队的 elicitation 消息
        self.wait_for_sse_response_with_elicitation_dispatch(
            server_name,
            waiter,
            url,
            elicitation_handler,
        )
    }

    /// 从 SSE 持久读线程 channel 等待响应，同时处理插队的 elicitation 消息。
    fn wait_for_sse_response_with_elicitation_dispatch<R, H>(
        &mut self,
        server_name: &str,
        mut waiter: SseResponseWaiter,
        url: &str,
        elicitation_handler: &mut McpElicitationHandler<R, H>,
    ) -> Result<McpJsonRpcWireResponse, McpError>
    where
        R: McpElicitationResponder,
        H: McpElicitationHookRuntime,
    {
        let timeout = self.config.timeout;
        let runtime = self.runtime_handle()?;
        let http_client = self.http_client.clone().ok_or(McpError::NotConnected)?;
        let unsolicited_rx = self
            .sse_message_router
            .as_ref()
            .ok_or(McpError::NotConnected)?
            .unsolicited_receiver();

        runtime.block_on_checked(async {
            let deadline = tokio::time::Instant::now() + timeout;
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(McpError::TimedOut);
                }
                let mut unsolicited = unsolicited_rx.lock().await;
                tokio::select! {
                    response = waiter.receive() => return response,
                    message = tokio::time::timeout(remaining, unsolicited.recv()) => match message {
                    Ok(Some(other)) => {
                        // 处理 server-to-client request/notification
                        match dispatch_server_to_client_elicitation(
                            server_name,
                            other,
                            elicitation_handler,
                        )? {
                            McpServerToClientDispatch::Response(response) => {
                                // 通过 POST 发送 elicitation response 回服务端
                                // 使用克隆的 http_client，避免再次借用 self
                                let message_json =
                                    serde_json::to_string(&McpJsonRpcMessage::Response(response))
                                        .map_err(|e| McpError::Parse {
                                        reason: t_with_params("mcp.transport.serializeElicitationResponseFailed", &[("error", &e.to_string())]),
                                    })?;
                                let resp = http_client
                                    .post(url)
                                    .header("Content-Type", "application/json")
                                    .body(message_json)
                                    .send()
                                    .await
                                    .map_err(|e| McpError::Io {
                                        context: t("mcp.transport.sseElicitationPostFailed"),
                                        description: crate::error::redact_url_query(&e.to_string()),
                                    })?;
                                if !resp.status().is_success() {
                                    let resp_status = resp.status();
                                    let resp_body = resp.text().await.unwrap_or_default();
                                    return Err(McpError::Io {
                                        context: t("mcp.transport.sseElicitationPostError")
                                            .to_string(),
                                        description: format!("HTTP {resp_status}: {resp_body}"),
                                    });
                                }
                            }
                            McpServerToClientDispatch::NotificationHandled
                            | McpServerToClientDispatch::Unhandled => {}
                        }
                    }
                    Ok(None) => {
                        return Err(McpError::Io {
                            context: "SSE unsolicited channel closed".to_string(),
                            description: t("mcp.transport.messageRouterExited"),
                        });
                    }
                    Err(_) => {
                        return Err(McpError::TimedOut);
                    }
                    }
                }
            }
        })?
    }

    /// 通过远程 HTTP/SSE POST 发送标准 JSON-RPC 请求，并处理有限的 event-stream 插队消息。
    ///
    /// 这覆盖 Streamable HTTP POST 返回 `text/event-stream` 的同步请求窗口：如果目标
    /// response 之前出现 server-to-client elicitation request/notification，会先分发；
    /// request 的 response 会通过同一远程 POST 端点写回服务端。
    fn send_jsonrpc_request_remote_with_elicitation_dispatch<R, H>(
        &mut self,
        server_name: &str,
        url: &str,
        request: McpJsonRpcWireRequest,
        context: &str,
        elicitation_handler: &mut McpElicitationHandler<R, H>,
    ) -> Result<McpJsonRpcWireResponse, McpError>
    where
        R: McpElicitationResponder,
        H: McpElicitationHookRuntime,
    {
        let target_id = request.id.as_stable_string();
        let (status, content_type, body) =
            self.post_jsonrpc_message(url, &McpJsonRpcMessage::Request(request), context)?;
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                self.clear_http_session_id()?;
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t_with_params(
                    "mcp.transport.contextJsonRpcRequestError",
                    &[("context", context)],
                ),
                description: format!("HTTP {status}: {body}"),
            });
        }

        if is_sse_event_stream_response(&content_type, &body) {
            let metadata_change_callback = self.config.metadata_change_callback.clone();
            let notification_callback = self.config.notification_callback.clone();
            return parse_sse_jsonrpc_response_body_with_dispatch(
                &body,
                &target_id,
                context,
                |message| {
                    notify_inbound_message(
                        metadata_change_callback.as_ref(),
                        notification_callback.as_ref(),
                        &message,
                    );
                    match dispatch_server_to_client_elicitation(
                        server_name,
                        message,
                        elicitation_handler,
                    )? {
                        McpServerToClientDispatch::Response(response) => {
                            let (response_status, _response_content_type, response_body) = self
                                .post_jsonrpc_message(
                                    url,
                                    &McpJsonRpcMessage::Response(response),
                                    context,
                                )?;
                            if !response_status.is_success() {
                                return Err(McpError::Io {
                                    context: t_with_params(
                                        "mcp.elicitationPostError",
                                        &[("context", context)],
                                    ),
                                    description: format!("HTTP {response_status}: {response_body}"),
                                });
                            }
                        }
                        McpServerToClientDispatch::NotificationHandled
                        | McpServerToClientDispatch::Unhandled => {}
                    }
                    Ok(())
                },
            );
        }

        serde_json::from_str(&body).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.parseContextJsonRpcResponseFailed",
                &[("context", context), ("error", &error.to_string())],
            ),
        })
    }

    /// 写出一行标准 JSON-RPC 消息。
    fn write_jsonrpc_message_line(&mut self, message: &McpJsonRpcMessage) -> Result<(), McpError> {
        let child = self.child.as_mut().ok_or(McpError::NotConnected)?;
        let stdin = child.stdin.as_mut().ok_or_else(|| McpError::Io {
            context: t("mcp.transport.cannotGetStdin"),
            description: t("mcp.transport.stdinUnavailable"),
        })?;
        let line = Self::serialize_jsonrpc_message_line(message)?;
        writeln!(stdin, "{line}").map_err(|e| McpError::Io {
            context: t("mcp.transport.writeJsonRpcFailed"),
            description: crate::error::redact_url_query(&e.to_string()),
        })?;
        stdin.flush().map_err(|e| McpError::Io {
            context: t("mcp.transport.flushJsonRpcFailed"),
            description: crate::error::redact_url_query(&e.to_string()),
        })
    }

    /// 写出 WebSocket 文本 JSON-RPC 消息。
    fn write_websocket_jsonrpc_message(
        &mut self,
        message: &McpJsonRpcMessage,
    ) -> Result<(), McpError> {
        let line = Self::serialize_jsonrpc_message_line(message)?;
        self.write_websocket_text(&line)
    }

    /// 读取 WebSocket 文本 JSON-RPC 消息。
    fn read_websocket_jsonrpc_message(&mut self) -> Result<McpJsonRpcMessage, McpError> {
        let text = self.read_websocket_text()?;
        Self::parse_jsonrpc_message_line(&text)
    }

    /// 写出 WebSocket text 消息。
    ///
    /// 使用 tungstenite sink 发送 text 消息，支持 ws:// 和 wss://。
    /// 消息会被缓冲到 `ws_message_buffer` 用于重连后回放。
    fn write_websocket_text(&mut self, text: &str) -> Result<(), McpError> {
        let runtime = self.runtime_handle()?;
        let sink = self.websocket_sink.as_mut().ok_or(McpError::NotConnected)?;

        // 缓冲消息用于重连后回放
        if self.ws_message_buffer.len() >= self.config.max_buffer_size {
            self.ws_message_buffer.pop_front();
        }
        self.ws_message_buffer.push_back(text.to_string());

        runtime.block_on_checked(async {
            use futures::SinkExt;
            sink.send(tokio_tungstenite::tungstenite::Message::Text(text.into()))
                .await
                .map_err(|e| McpError::Io {
                    context: t("mcp.transport.writeWebsocketFailed"),
                    description: crate::error::redact_url_query(&e.to_string()),
                })
        })?
    }

    /// 读取 WebSocket text 消息。
    ///
    /// 使用 tungstenite stream 接收消息，支持 ws:// 和 wss://。
    /// 自动处理 ping/pong 心跳，遇到 close frame 返回错误。
    /// 检测永久关闭码（1002/4001/4003），标记为不可重连。
    /// 在读取前执行健康检查（ping/keep-alive/挂起检测）。
    fn read_websocket_text(&mut self) -> Result<String, McpError> {
        // 在阻塞读取前执行健康检查
        self.ws_health_check()?;

        let runtime = self.runtime_handle()?;
        // 整次读取共享一个截止时间（含中间的 ping/pong 帧），避免对端持续发控制帧而无限延长等待。
        let deadline = Instant::now() + self.config.timeout;
        let stream = self.websocket_read.as_mut().ok_or(McpError::NotConnected)?;
        let mut pong_time_update = None::<Instant>;
        let result = runtime.block_on_checked(async {
            use futures::StreamExt;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let next = match tokio::time::timeout(remaining, stream.next()).await {
                    Ok(next) => next,
                    Err(_) => return Err(McpError::TimedOut),
                };
                match next {
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text))) => {
                        return Ok(text.into());
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Ping(_))) => {
                        // tungstenite 自动回复 pong，继续读取
                        continue;
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Pong(_))) => {
                        // 记录 pong 接收时间，离开 async 后更新 self
                        pong_time_update = Some(Instant::now());
                        continue;
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Close(close_frame))) => {
                        // 检测永久关闭码
                        if let Some(close_data) = &close_frame {
                            let code: u16 = close_data.code.into();
                            if WS_PERMANENT_CLOSE_CODES.contains(&code) {
                                return Err(McpError::Io {
                                    context: t("mcp.transport.websocketPermanentlyClosed"),
                                    description: t_with_params(
                                        "mcp.transport.serverClosedWithCode",
                                        &[
                                            ("code", &code.to_string()),
                                            ("reason", &close_data.reason.to_string()),
                                        ],
                                    ),
                                });
                            }
                        }
                        return Err(McpError::Io {
                            context: t("mcp.transport.readWebsocketFailed"),
                            description: t("mcp.transport.serverClosedConnection"),
                        });
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(_))) => {
                        // MCP 协议使用 text frame，忽略 binary
                        continue;
                    }
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Frame(_))) => {
                        continue;
                    }
                    Some(Err(e)) => {
                        return Err(McpError::Io {
                            context: t("mcp.transport.readWebsocketFailed"),
                            description: crate::error::redact_url_query(&e.to_string()),
                        });
                    }
                    None => {
                        return Err(McpError::Io {
                            context: t("mcp.transport.readWebsocketFailed"),
                            description: t("mcp.transport.websocketStreamClosed"),
                        });
                    }
                }
            }
        })?;

        // 更新 pong 接收时间
        if let Some(pong_time) = pong_time_update {
            self.ws_last_pong_time = Some(pong_time);
        }

        result
    }

    // ── WebSocket 增强方法 ──────────────────────────────────────────────

    /// WebSocket 健康检查。
    ///
    /// 在每次读取前检查:
    /// 1. ping/pong: 若距离上次 pong 超过 ping 间隔，发送 ping
    /// 2. keepalive: 若距离上次 keepalive 超过间隔，发送 keepalive 数据帧
    /// 3. 进程挂起: 若距离上次 tick 超过阈值，视为进程挂起，重置 pong 时间
    fn ws_health_check(&mut self) -> Result<(), McpError> {
        let now = Instant::now();

        // 进程挂起检测：如果距离上次 tick 超过阈值，视为进程挂起
        if let Some(last_tick) = self.ws_last_tick_time {
            let elapsed_ms = now.duration_since(last_tick).as_millis() as u64;
            if elapsed_ms > WS_SLEEP_DETECTION_THRESHOLD_MS {
                // 进程刚从挂起恢复，重置 pong 时间避免误判连接死亡
                self.ws_last_pong_time = Some(now);
            }
        }
        self.ws_last_tick_time = Some(now);

        // ping/pong 检查
        if let Some(last_pong) = self.ws_last_pong_time {
            let elapsed_ms = now.duration_since(last_pong).as_millis() as u64;
            if elapsed_ms >= WS_PING_INTERVAL_MS {
                // 发送 ping，若失败则触发重连逻辑
                self.ws_ping()?;
            }
        }

        // keepalive 检查
        if let Some(last_keepalive) = self.ws_last_keepalive_time {
            let elapsed_ms = now.duration_since(last_keepalive).as_millis() as u64;
            if elapsed_ms >= WS_KEEPALIVE_INTERVAL_MS {
                self.ws_send_keepalive()?;
                self.ws_last_keepalive_time = Some(now);
            }
        }

        Ok(())
    }

    /// 发送 WebSocket ping 帧。
    fn ws_ping(&mut self) -> Result<(), McpError> {
        let runtime = self.runtime_handle()?;
        let sink = self.websocket_sink.as_mut().ok_or(McpError::NotConnected)?;
        runtime.block_on_checked(async {
            use futures::SinkExt;
            sink.send(tokio_tungstenite::tungstenite::Message::Ping(vec![]))
                .await
                .map_err(|e| McpError::Io {
                    context: t("mcp.transport.sendWebsocketPingFailed"),
                    description: crate::error::redact_url_query(&e.to_string()),
                })
        })?
    }

    /// 发送 WebSocket keepalive 数据帧。
    ///
    /// 发送 `{"type":"keep_alive"}\n` 以重置代理空闲计时器（如 Cloudflare 5 分钟超时）。
    fn ws_send_keepalive(&mut self) -> Result<(), McpError> {
        let runtime = self.runtime_handle()?;
        let sink = self.websocket_sink.as_mut().ok_or(McpError::NotConnected)?;
        let keepalive_msg = "{\"type\":\"keep_alive\"}\n";
        runtime.block_on_checked(async {
            use futures::SinkExt;
            sink.send(tokio_tungstenite::tungstenite::Message::Text(
                keepalive_msg.into(),
            ))
            .await
            .map_err(|e| McpError::Io {
                context: t("mcp.transport.sendWebsocketKeepaliveFailed"),
                description: crate::error::redact_url_query(&e.to_string()),
            })
        })?
    }

    /// 检查 WebSocket 是否需要重连。
    ///
    /// 条件:
    /// - `auto_reconnect` 开启
    /// - 未永久关闭（ws_permanently_closed 为 false）
    /// - 未超出重连预算（10 分钟）
    pub fn ws_needs_reconnect(&self) -> bool {
        if !self.config.auto_reconnect {
            return false;
        }
        if self.ws_permanently_closed {
            return false;
        }
        if let Some(start_time) = self.ws_reconnect_start_time {
            let elapsed_ms = Instant::now().duration_since(start_time).as_millis() as u64;
            if elapsed_ms >= WS_RECONNECT_GIVE_UP_MS {
                return false;
            }
        }
        true
    }

    /// 计算指数退避延迟。
    fn ws_reconnect_delay_ms(&self) -> u64 {
        let delay = WS_BASE_RECONNECT_DELAY_MS * (2_u64.pow(self.ws_reconnect_attempts.min(10)));
        delay.min(WS_MAX_RECONNECT_DELAY_MS)
    }

    /// 尝试 WebSocket 重连（指数退避）。
    ///
    /// 若重连成功，回放缓冲消息；否则返回错误。
    pub fn ws_attempt_reconnect(&mut self) -> Result<(), McpError> {
        if !self.ws_needs_reconnect() {
            return Err(McpError::Io {
                context: t("mcp.transport.websocketReconnectUnavailable"),
                description: t("mcp.transport.websocketPermanentlyClosedOrBudgetExceeded"),
            });
        }

        // 初始化重连计时
        if self.ws_reconnect_start_time.is_none() {
            self.ws_reconnect_start_time = Some(Instant::now());
        }

        let delay_ms = self.ws_reconnect_delay_ms();
        let runtime = self.runtime_handle()?;

        // 等待指数退避延迟
        runtime.block_on_checked(async {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        })?;

        self.ws_reconnect_attempts += 1;
        self.ws_last_reconnect_attempt = Some(Instant::now());

        // 尝试重新连接
        let result = self.ws_reconnect_internal();
        if result.is_ok() {
            // 重连成功，回放缓冲消息
            self.ws_replay_buffered_messages()?;
            // 重置重连计数
            self.ws_reconnect_attempts = 0;
            self.ws_reconnect_start_time = None;
        }
        result
    }

    /// WebSocket 内部重连逻辑。
    fn ws_reconnect_internal(&mut self) -> Result<(), McpError> {
        let url = self
            .config
            .url
            .as_ref()
            .ok_or_else(|| McpError::InvalidInput {
                reason: t("mcp.transport.websocketRequiresUrl"),
            })?;
        self.check_network_url(url, &t("mcp.transport.reconnectMcpWebsocket"))?;

        let runtime = self.runtime_handle()?;

        // 构建自定义请求头
        let mut request =
            tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(url)
                .map_err(|e| McpError::InvalidInput {
                    reason: t_with_params(
                        "mcp.transport.buildWebsocketRequestFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;
        for (key, value) in &self.config.headers {
            use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
            if let Ok(header_name) = HeaderName::from_bytes(key.as_bytes()) {
                if let Ok(header_value) = HeaderValue::from_str(value) {
                    request.headers_mut().insert(header_name, header_value);
                }
            }
        }

        let ws_stream =
            runtime.block_on_checked(crate::transport_network::connect_websocket(
                request,
                self.config.network_guard.as_ref(),
                self.config.timeout,
            ))??;

        let (sink, read_stream) = futures::StreamExt::split(ws_stream);
        self.websocket_sink = Some(sink);
        self.websocket_read = Some(read_stream);

        let now = Instant::now();
        self.ws_last_pong_time = Some(now);
        self.ws_last_keepalive_time = Some(now);
        self.ws_last_tick_time = Some(now);
        self.state = TransportState::Connected;

        Ok(())
    }

    /// 回放缓冲的 WebSocket 消息。
    fn ws_replay_buffered_messages(&mut self) -> Result<(), McpError> {
        let runtime = self.runtime_handle()?;
        let sink = self.websocket_sink.as_mut().ok_or(McpError::NotConnected)?;

        let messages: Vec<String> = self.ws_message_buffer.iter().cloned().collect();
        if messages.is_empty() {
            return Ok(());
        }

        runtime.block_on_checked(async {
            use futures::SinkExt;
            for msg in messages {
                sink.send(tokio_tungstenite::tungstenite::Message::Text(msg.into()))
                    .await
                    .map_err(|e| McpError::Io {
                        context: t("mcp.transport.replayBufferedMessagesFailed"),
                        description: crate::error::redact_url_query(&e.to_string()),
                    })?;
            }
            Ok(())
        })?
    }

    /// 更新 pong 接收时间（供异步回调使用）。
    pub fn ws_record_pong(&mut self) {
        self.ws_last_pong_time = Some(Instant::now());
    }

    /// 清空 WebSocket 消息缓冲。
    pub fn ws_clear_buffer(&mut self) {
        self.ws_message_buffer.clear();
    }

    /// 获取 WebSocket 重连尝试次数。
    pub fn ws_reconnect_attempts(&self) -> u32 {
        self.ws_reconnect_attempts
    }

    /// 获取 WebSocket 消息缓冲大小。
    pub fn ws_buffer_size(&self) -> usize {
        self.ws_message_buffer.len()
    }

    /// 通过 stdio 发送请求。
    fn send_request_stdio(
        &mut self,
        request: McpJsonRpcRequest,
    ) -> Result<McpJsonRpcResponse, McpError> {
        let params =
            serde_json::from_str::<serde_json::Value>(&request.params_json).map_err(|error| {
                McpError::Parse {
                    reason: t_with_params(
                        "mcp.transport.parseJsonRpcLineFailed",
                        &[("error", &error.to_string())],
                    ),
                }
            })?;
        let request_id = request.id.clone();
        let response = self.send_wire_request_stdio(McpJsonRpcWireRequest::new(
            request.id,
            request.method,
            Some(params),
        ))?;
        Ok(McpJsonRpcResponse {
            id: request_id,
            result_json: response
                .result
                .map(|value| serde_json::to_string(&value).unwrap_or_else(|_| "null".to_string())),
            error: response.error.map(|error| error.message),
        })
    }

    /// 通过 stdio 发送标准 JSON-RPC wire 请求。
    fn send_wire_request_stdio(
        &mut self,
        request: McpJsonRpcWireRequest,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let waiter = self
            .stdio_message_router
            .as_ref()
            .ok_or(McpError::NotConnected)?
            .register(target_id)?;
        self.write_jsonrpc_message_line(&McpJsonRpcMessage::Request(request))?;
        waiter.recv_timeout(self.config.timeout)
    }

    fn send_wire_request_stdio_with_control(
        &mut self,
        request: McpJsonRpcWireRequest,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        control.check()?;
        let started = Instant::now();
        let target_id = request.id.as_stable_string();
        let waiter = self
            .stdio_message_router
            .as_ref()
            .ok_or(McpError::NotConnected)?
            .register(target_id)?;
        self.write_jsonrpc_message_line(&McpJsonRpcMessage::Request(request))?;
        loop {
            let interruption = control.check().err().or_else(|| {
                (control.remaining().is_none() && started.elapsed() >= self.config.timeout)
                    .then_some(McpError::TimedOut)
            });
            if let Some(error) = interruption {
                #[cfg(windows)]
                if let Some(job) = self.stdio_job.take() {
                    job.terminate();
                }
                if let Some(child) = self.child.as_mut() {
                    terminate_stdio_child(child);
                    let _ = child.wait();
                }
                self.state = TransportState::Closed;
                return Err(error);
            }
            if let Some(response) = waiter.try_recv()? {
                return Ok(response);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    /// 通过 SSE 消息端点发送标准 JSON-RPC wire 请求。
    ///
    /// 请求通过 HTTP POST 发送到 message 端点，响应从后台 SSE 持久读线程的 channel 中
    /// 等待。如果 channel 中没有活跃 reader（旧连接模式），fallback 到同步 POST 读取。
    fn send_wire_request_sse(
        &mut self,
        request: McpJsonRpcWireRequest,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let waiter = self.register_sse_response_waiter(target_id.clone())?;

        // 先通过 POST 发送请求
        let message_url = self
            .sse_message_endpoint
            .clone()
            .ok_or(McpError::NotConnected)?;
        let (status, content_type, body) =
            self.post_jsonrpc_message(&message_url, &McpJsonRpcMessage::Request(request), "SSE")?;

        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t("mcp.transport.sseJsonRpcRequestError"),
                description: format!("HTTP {status}: {body}"),
            });
        }

        // 如果 POST 直接返回了 JSON-RPC 响应（非 SSE），直接解析
        if !is_sse_event_stream_response(&content_type, &body) {
            return serde_json::from_str(&body).map_err(|e| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.parseSseJsonRpcResponseFailed",
                    &[("error", &e.to_string())],
                ),
            });
        }

        // POST 返回了 SSE event-stream，从中解析响应
        if let Some(response) = parse_sse_jsonrpc_response_body_optional(&body, &target_id) {
            return Ok(response);
        }

        // POST 响应中没找到目标 ID 的响应，从持久读线程的 channel 等待
        self.wait_for_sse_response(waiter)
    }

    fn send_wire_request_sse_with_control(
        &mut self,
        request: McpJsonRpcWireRequest,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let waiter = self.register_sse_response_waiter(target_id.clone())?;
        let message_url = self
            .sse_message_endpoint
            .clone()
            .ok_or(McpError::NotConnected)?;
        let (status, content_type, body) = self.post_jsonrpc_message_with_control(
            &message_url,
            &McpJsonRpcMessage::Request(request),
            "SSE",
            control,
        )?;
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t("mcp.transport.sseJsonRpcRequestError"),
                description: format!("HTTP {status}: {body}"),
            });
        }
        if !is_sse_event_stream_response(&content_type, &body) {
            return serde_json::from_str(&body).map_err(|error| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.parseSseJsonRpcResponseFailed",
                    &[("error", &error.to_string())],
                ),
            });
        }
        if let Some(response) = parse_sse_jsonrpc_response_body_optional(&body, &target_id) {
            return Ok(response);
        }
        self.wait_for_sse_response_with_control(waiter, control)
    }

    pub(crate) fn prepare_async_sse_wire_request(
        &self,
        request: McpJsonRpcWireRequest,
        control: crate::McpRequestControl,
    ) -> Result<
        Pin<Box<dyn Future<Output = Result<McpJsonRpcWireResponse, McpError>> + Send + 'static>>,
        McpError,
    > {
        if !self.is_connected() {
            return Err(McpError::NotConnected);
        }
        let message_url = self
            .sse_message_endpoint
            .clone()
            .ok_or(McpError::NotConnected)?;
        self.check_network_url(&message_url, &t("mcp.transport.sendMcpSseRequest"))?;
        let client = self.http_client.clone().ok_or(McpError::NotConnected)?;
        let headers = self.config.headers.clone();
        let target_id = request.id.as_stable_string();
        let mut waiter = self.register_sse_response_waiter(target_id.clone())?;
        let message_json =
            serde_json::to_string(&McpJsonRpcMessage::Request(request)).map_err(|error| {
                McpError::Parse {
                    reason: t_with_params(
                        "mcp.transport.serializeSseJsonRpcRequestFailed",
                        &[("error", &error.to_string())],
                    ),
                }
            })?;
        Ok(Box::pin(async move {
            control.check()?;
            let cancellation = control.cancellation_token();
            let send = async {
                let mut request = client
                    .post(&message_url)
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json");
                for (key, value) in &headers {
                    request = request.header(key, value);
                }
                request
                    .body(message_json)
                    .send()
                    .await
                    .map_err(|error| McpError::Io {
                        context: t("mcp.transport.sendSseJsonRpcFailed"),
                        description: error.to_string(),
                    })
            };
            let response = match control.remaining() {
                Some(remaining) => tokio::select! {
                    _ = cancellation.cancelled() => return Err(McpError::Cancelled),
                    result = tokio::time::timeout(remaining, send) => {
                        result.map_err(|_| McpError::TimedOut)??
                    }
                },
                None => tokio::select! {
                    _ = cancellation.cancelled() => return Err(McpError::Cancelled),
                    result = send => result?,
                },
            };
            let status = response.status();
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string();
            let read = async {
                response.text().await.map_err(|error| McpError::Io {
                    context: t("mcp.transport.readSseJsonRpcResponseFailed"),
                    description: error.to_string(),
                })
            };
            let body = match control.remaining() {
                Some(remaining) => tokio::select! {
                    _ = cancellation.cancelled() => return Err(McpError::Cancelled),
                    result = tokio::time::timeout(remaining, read) => {
                        result.map_err(|_| McpError::TimedOut)??
                    }
                },
                None => tokio::select! {
                    _ = cancellation.cancelled() => return Err(McpError::Cancelled),
                    result = read => result?,
                },
            };
            if !status.is_success() {
                if status == reqwest::StatusCode::NOT_FOUND
                    && let Some(message) = session_expired_message(&body)
                {
                    return Err(McpError::SessionExpired { message });
                }
                return Err(McpError::Io {
                    context: t("mcp.transport.sseJsonRpcRequestError"),
                    description: format!("HTTP {status}: {body}"),
                });
            }
            if !is_sse_event_stream_response(&content_type, &body) {
                return serde_json::from_str(&body).map_err(|error| McpError::Parse {
                    reason: t_with_params(
                        "mcp.transport.parseSseJsonRpcResponseFailed",
                        &[("error", &error.to_string())],
                    ),
                });
            }
            if let Some(response) = parse_sse_jsonrpc_response_body_optional(&body, &target_id) {
                return Ok(response);
            }

            match control.remaining() {
                Some(remaining) => tokio::select! {
                    _ = cancellation.cancelled() => Err(McpError::Cancelled),
                    result = tokio::time::timeout(remaining, waiter.receive()) => {
                        result.map_err(|_| McpError::TimedOut)?
                    }
                },
                None => tokio::select! {
                    _ = cancellation.cancelled() => Err(McpError::Cancelled),
                    result = waiter.receive() => result,
                },
            }
        }))
    }

    pub(crate) fn prepare_async_sse_notification(
        &self,
        notification: McpJsonRpcWireNotification,
        control: crate::McpRequestControl,
    ) -> Result<Pin<Box<dyn Future<Output = Result<(), McpError>> + Send + 'static>>, McpError>
    {
        if !self.is_connected() {
            return Err(McpError::NotConnected);
        }
        let message_url = self
            .sse_message_endpoint
            .clone()
            .ok_or(McpError::NotConnected)?;
        self.check_network_url(&message_url, &t("mcp.transport.sendMcpSseNotification"))?;
        let client = self.http_client.clone().ok_or(McpError::NotConnected)?;
        let headers = self.config.headers.clone();
        let message_json =
            serde_json::to_string(&notification).map_err(|error| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.serializeSseJsonRpcNotificationFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        Ok(Box::pin(async move {
            control.check()?;
            let cancellation = control.cancellation_token();
            let send = async {
                let mut request = client
                    .post(&message_url)
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json");
                for (key, value) in &headers {
                    request = request.header(key, value);
                }
                request
                    .body(message_json)
                    .send()
                    .await
                    .map_err(|error| McpError::Io {
                        context: t("mcp.transport.sendSseNotificationFailed"),
                        description: error.to_string(),
                    })
            };
            let response = match control.remaining() {
                Some(remaining) => tokio::select! {
                    _ = cancellation.cancelled() => return Err(McpError::Cancelled),
                    result = tokio::time::timeout(remaining, send) => {
                        result.map_err(|_| McpError::TimedOut)??
                    }
                },
                None => tokio::select! {
                    _ = cancellation.cancelled() => return Err(McpError::Cancelled),
                    result = send => result?,
                },
            };
            if response.status().is_success() {
                Ok(())
            } else {
                Err(McpError::Io {
                    context: t("mcp.transport.sseJsonRpcNotificationError"),
                    description: format!("HTTP {}", response.status()),
                })
            }
        }))
    }

    fn register_sse_response_waiter(
        &self,
        request_id: String,
    ) -> Result<SseResponseWaiter, McpError> {
        self.sse_message_router
            .as_ref()
            .ok_or(McpError::NotConnected)?
            .register(request_id)
    }

    fn wait_for_sse_response_with_control(
        &mut self,
        mut waiter: SseResponseWaiter,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let runtime = self.runtime_handle()?;
        let cancellation = control.cancellation_token();
        let remaining = control.remaining().unwrap_or(self.config.timeout);
        runtime.block_on_checked(async {
            tokio::select! {
                _ = cancellation.cancelled() => Err(McpError::Cancelled),
                result = tokio::time::timeout(remaining, waiter.receive()) => {
                    result.map_err(|_| McpError::TimedOut)?
                }
            }
        })?
    }
    /// 从 SSE 持久读线程 channel 中等待目标 JSON-RPC 响应。
    ///
    /// 如果没有活跃的 channel（旧连接模式），返回 NotConnected 错误。
    fn wait_for_sse_response(
        &mut self,
        mut waiter: SseResponseWaiter,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let timeout = self.config.timeout;
        let runtime = self.runtime_handle()?;
        runtime.block_on_checked(async {
            tokio::time::timeout(timeout, waiter.receive())
                .await
                .map_err(|_| McpError::TimedOut)?
        })?
    }

    /// 通过 streamable HTTP 发送标准 JSON-RPC wire 请求。
    fn send_wire_request_streamable_http(
        &mut self,
        request: McpJsonRpcWireRequest,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let url = self.config.url.clone().ok_or(McpError::NotConnected)?;
        self.post_wire_request_json(&url, request, "HTTP")
    }

    fn send_wire_request_streamable_http_with_control(
        &mut self,
        request: McpJsonRpcWireRequest,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let url = self.config.url.clone().ok_or(McpError::NotConnected)?;
        self.post_wire_request_json_with_control(&url, request, "HTTP", control)
    }
    /// 通过 WebSocket 发送标准 JSON-RPC wire 请求。
    fn send_wire_request_websocket(
        &mut self,
        request: McpJsonRpcWireRequest,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        self.write_websocket_jsonrpc_message(&McpJsonRpcMessage::Request(request))?;
        loop {
            match self.read_websocket_jsonrpc_message()? {
                McpJsonRpcMessage::Response(response) => return Ok(response),
                message @ (McpJsonRpcMessage::Request(_) | McpJsonRpcMessage::Notification(_)) => {
                    notify_inbound_message(
                        self.config.metadata_change_callback.as_ref(),
                        self.config.notification_callback.as_ref(),
                        &message,
                    );
                }
            }
        }
    }

    /// 向远程 MCP HTTP 端点 POST 标准 JSON-RPC 请求并解析响应。
    fn post_wire_request_json(
        &mut self,
        url: &str,
        request: McpJsonRpcWireRequest,
        context: &str,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let (status, content_type, body) =
            self.post_jsonrpc_message(url, &McpJsonRpcMessage::Request(request), context)?;

        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t_with_params(
                    "mcp.transport.contextJsonRpcRequestError",
                    &[("context", context)],
                ),
                description: format!("HTTP {status}: {body}"),
            });
        }

        if is_sse_event_stream_response(&content_type, &body) {
            return parse_sse_jsonrpc_response_body(&body, &target_id, context);
        }

        serde_json::from_str(&body).map_err(|e| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.parseContextJsonRpcResponseFailed",
                &[("context", context), ("error", &e.to_string())],
            ),
        })
    }

    fn post_wire_request_json_with_control(
        &mut self,
        url: &str,
        request: McpJsonRpcWireRequest,
        context: &str,
        control: &crate::McpRequestControl,
    ) -> Result<McpJsonRpcWireResponse, McpError> {
        let target_id = request.id.as_stable_string();
        let (status, content_type, body) = self.post_jsonrpc_message_with_control(
            url,
            &McpJsonRpcMessage::Request(request),
            context,
            control,
        )?;
        if !status.is_success() {
            if status == reqwest::StatusCode::NOT_FOUND
                && let Some(message) = session_expired_message(&body)
            {
                return Err(McpError::SessionExpired { message });
            }
            return Err(McpError::Io {
                context: t_with_params(
                    "mcp.transport.contextJsonRpcRequestError",
                    &[("context", context)],
                ),
                description: format!("HTTP {status}: {body}"),
            });
        }
        if is_sse_event_stream_response(&content_type, &body) {
            return parse_sse_jsonrpc_response_body(&body, &target_id, context);
        }
        serde_json::from_str(&body).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.parseContextJsonRpcResponseFailed",
                &[("context", context), ("error", &error.to_string())],
            ),
        })
    }

    fn post_jsonrpc_message_with_control(
        &mut self,
        url: &str,
        message: &McpJsonRpcMessage,
        context: &str,
        control: &crate::McpRequestControl,
    ) -> Result<(reqwest::StatusCode, String, String), McpError> {
        self.check_network_url(
            url,
            &t_with_params(
                "mcp.transport.sendMcpContextRequest",
                &[("context", context)],
            ),
        )?;
        control.check()?;
        let client = self
            .http_client
            .as_ref()
            .ok_or(McpError::NotConnected)?
            .clone();
        let runtime = self.runtime_handle()?;
        let message_json = serde_json::to_string(message).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.serializeContextJsonRpcMessageFailed",
                &[("context", context), ("error", &error.to_string())],
            ),
        })?;
        let url = url.to_string();
        let headers = self.config.headers.clone();
        let session_id = if context == "HTTP" {
            self.current_http_session_id()?
        } else {
            None
        };
        let cancellation = control.cancellation_token();
        let remaining = control.remaining();
        let response = runtime.block_on_checked(async {
            let request = async {
                let mut request = client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .header("Accept", STREAMABLE_HTTP_ACCEPT);
                for (key, value) in &headers {
                    request = request.header(key, value);
                }
                if let Some(session_id) = &session_id {
                    request = request.header(MCP_SESSION_ID_HEADER, session_id);
                }
                request.body(message_json).send().await.map_err(|error| McpError::Io {
                    context: t_with_params("mcp.transport.sendContextJsonRpcRequestFailed", &[("context", context)]),
                    description: error.to_string(),
                })
            };
            match remaining {
                Some(remaining) => tokio::select! {
                    _ = cancellation.cancelled() => Err(McpError::Cancelled),
                    result = tokio::time::timeout(remaining, request) => result.map_err(|_| McpError::TimedOut)?,
                },
                None => tokio::select! {
                    _ = cancellation.cancelled() => Err(McpError::Cancelled),
                    result = request => result,
                },
            }
        })??;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let response_session_id = response
            .headers()
            .get(MCP_SESSION_ID_HEADER)
            .map(|value| {
                value
                    .to_str()
                    .map(str::to_owned)
                    .map_err(|error| McpError::Parse {
                        reason: t_with_params(
                            "mcp.transport.parseMcpHttpSessionIdFailed",
                            &[("error", &error.to_string())],
                        ),
                    })
            })
            .transpose()?;
        if status.is_success()
            && let Some(session_id) = response_session_id
        {
            self.update_http_session_id(session_id)?;
        }
        let cancellation = control.cancellation_token();
        let remaining = control.remaining();
        let body = runtime.block_on_checked(async {
            let read = async {
                read_response_text_limited(response, MAX_HTTP_RESPONSE_BODY_BYTES)
                    .await
                    .map_err(|error| McpError::Io {
                        context: t_with_params(
                            "mcp.transport.readContextJsonRpcResponseFailed",
                            &[("context", context)],
                        ),
                        description: error.to_string(),
                    })
            };
            match remaining {
                Some(remaining) => tokio::select! {
                    _ = cancellation.cancelled() => Err(McpError::Cancelled),
                    result = tokio::time::timeout(remaining, read) => result.map_err(|_| McpError::TimedOut)?,
                },
                None => tokio::select! {
                    _ = cancellation.cancelled() => Err(McpError::Cancelled),
                    result = read => result,
                },
            }
        })??;
        Ok((status, content_type, body))
    }
    /// 向远程 MCP HTTP 端点 POST 一个标准 JSON-RPC message。
    fn post_jsonrpc_message(
        &mut self,
        url: &str,
        message: &McpJsonRpcMessage,
        context: &str,
    ) -> Result<(reqwest::StatusCode, String, String), McpError> {
        self.check_network_url(
            url,
            &t_with_params(
                "mcp.transport.sendMcpContextRequest",
                &[("context", context)],
            ),
        )?;
        let client = self.http_client.as_ref().ok_or(McpError::NotConnected)?;
        let runtime = self.runtime_handle()?;
        let message_json = serde_json::to_string(message).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.serializeContextJsonRpcMessageFailed",
                &[("context", context), ("error", &error.to_string())],
            ),
        })?;
        let client_clone = client.clone();
        let url = url.to_string();
        let headers = self.config.headers.clone();
        let session_id = if context == "HTTP" {
            self.current_http_session_id()?
        } else {
            None
        };
        let request_timeout = self.config.timeout;
        let response = runtime
            .block_on_checked(async {
                let mut request = client_clone
                    .post(&url)
                    .timeout(request_timeout)
                    .header("Content-Type", "application/json")
                    .header(
                        "Accept",
                        if context == "HTTP" {
                            STREAMABLE_HTTP_ACCEPT
                        } else {
                            "application/json"
                        },
                    );
                for (key, value) in &headers {
                    request = request.header(key, value);
                }
                if let Some(session_id) = &session_id {
                    request = request.header(MCP_SESSION_ID_HEADER, session_id);
                }
                request.body(message_json).send().await
            })?
            .map_err(|error| McpError::Io {
                context: t_with_params(
                    "mcp.transport.sendContextJsonRpcRequestFailed",
                    &[("context", context)],
                ),
                description: error.to_string(),
            })?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let response_session_id = response
            .headers()
            .get(MCP_SESSION_ID_HEADER)
            .map(|value| {
                value
                    .to_str()
                    .map(str::to_owned)
                    .map_err(|error| McpError::Parse {
                        reason: t_with_params(
                            "mcp.transport.parseMcpHttpSessionIdFailed",
                            &[("error", &error.to_string())],
                        ),
                    })
            })
            .transpose()?;
        if status.is_success()
            && let Some(session_id) = response_session_id
        {
            self.update_http_session_id(session_id)?;
        }
        let body = runtime
            .block_on_checked(read_response_text_limited(
                response,
                MAX_HTTP_RESPONSE_BODY_BYTES,
            ))?
            .map_err(|error| McpError::Io {
                context: t_with_params(
                    "mcp.transport.readContextJsonRpcResponseFailed",
                    &[("context", context)],
                ),
                description: error.to_string(),
            })?;
        Ok((status, content_type, body))
    }

    /// 通过 SSE 发送请求。
    ///
    /// SSE 模式下，请求通过 HTTP POST 发送到消息端点，
    /// 响应通过 SSE 事件流接收。
    fn send_request_sse(
        &mut self,
        request: McpJsonRpcRequest,
    ) -> Result<McpJsonRpcResponse, McpError> {
        let request_id = request.id.clone();
        let params = if request.params_json.trim().is_empty() {
            None
        } else {
            Some(
                serde_json::from_str(&request.params_json).map_err(|e| McpError::Parse {
                    reason: t_with_params(
                        "mcp.transport.parseSseRequestParamsFailed",
                        &[("error", &e.to_string())],
                    ),
                })?,
            )
        };
        let wire_request = McpJsonRpcWireRequest::new(request.id, request.method, params);
        let response = self.send_wire_request_sse(wire_request)?;
        if let Some(error) = response.error {
            Ok(McpJsonRpcResponse::err(
                response.id.as_stable_string(),
                error.message,
            ))
        } else {
            let result = response.result.unwrap_or(serde_json::Value::Null);
            let result_json = serde_json::to_string(&result).map_err(|e| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.serializeSseResponseResultFailed",
                    &[("error", &e.to_string())],
                ),
            })?;
            Ok(McpJsonRpcResponse::ok(
                if response.id.as_stable_string().is_empty() {
                    request_id
                } else {
                    response.id.as_stable_string()
                },
                result_json,
            ))
        }
    }

    /// 通过流式 HTTP 发送请求。
    ///
    /// 流式 HTTP 模式下，请求和响应都通过 HTTP POST 进行。
    fn send_request_streamable_http(
        &mut self,
        request: McpJsonRpcRequest,
    ) -> Result<McpJsonRpcResponse, McpError> {
        let request_id = request.id.clone();
        let params = if request.params_json.trim().is_empty() {
            None
        } else {
            Some(
                serde_json::from_str(&request.params_json).map_err(|e| McpError::Parse {
                    reason: t_with_params(
                        "mcp.transport.parseHttpRequestParamsFailed",
                        &[("error", &e.to_string())],
                    ),
                })?,
            )
        };
        let wire_request = McpJsonRpcWireRequest::new(request.id, request.method, params);
        let response = self.send_wire_request_streamable_http(wire_request)?;
        if let Some(error) = response.error {
            Ok(McpJsonRpcResponse::err(
                response.id.as_stable_string(),
                error.message,
            ))
        } else {
            let result = response.result.unwrap_or(serde_json::Value::Null);
            let result_json = serde_json::to_string(&result).map_err(|e| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.serializeHttpResponseResultFailed",
                    &[("error", &e.to_string())],
                ),
            })?;
            Ok(McpJsonRpcResponse::ok(
                if response.id.as_stable_string().is_empty() {
                    request_id
                } else {
                    response.id.as_stable_string()
                },
                result_json,
            ))
        }
    }

    /// 通过 WebSocket 发送旧简化 JSON-RPC 请求。
    fn send_request_websocket(
        &mut self,
        request: McpJsonRpcRequest,
    ) -> Result<McpJsonRpcResponse, McpError> {
        let request_json = serde_json::to_string(&request).map_err(|e| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.serializeWebsocketRequestFailed",
                &[("error", &e.to_string())],
            ),
        })?;
        self.write_websocket_text(&request_json)?;
        let response_text = self.read_websocket_text()?;
        serde_json::from_str(&response_text).map_err(|e| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.parseWebsocketResponseFailed",
                &[("error", &e.to_string())],
            ),
        })
    }

    /// 关闭连接。
    ///
    /// 清理所有资源，包括停止 SSE 读线程、清理子进程、HTTP 客户端和运行时。
    /// WebSocket 关闭时会先设置 Closing 状态，清除重连/ping/keepalive 计时器，
    /// 发送 Close 帧后断开连接。
    pub fn close(&mut self) -> Result<(), McpError> {
        // 设置 Closing 状态，阻止重连
        self.state = TransportState::Closing;

        let http_session_close_result = self.close_streamable_http_session();

        if let Some(router) = self.stdio_message_router.take() {
            router.disconnect("MCP stdio transport closed");
        }

        // 停止 SSE 持久读线程
        if let Some(stop) = self.sse_reader_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(router) = self.sse_message_router.take() {
            router.disconnect("SSE transport closed");
        }
        if let Some(task) = self.sse_reader_task.take() {
            task.abort();
        }
        if let Some(task) = self.sse_dispatcher_task.take() {
            task.abort();
        }

        // 清理子进程
        #[cfg(windows)]
        if let Some(job) = self.stdio_job.take() {
            job.terminate();
        }
        if let Some(mut child) = self.child.take() {
            terminate_stdio_child(&mut child);
            let _ = child.wait();
        }
        if let Some(reader_thread) = self.stdio_reader_thread.take() {
            let _ = reader_thread.join();
        }

        // 清理 HTTP 客户端
        self.http_client = None;
        self.sse_endpoint = None;
        self.sse_message_endpoint = None;

        // 关闭 WebSocket 连接——先发送 Close 帧，再清理
        if let Some(mut sink) = self.websocket_sink.take() {
            let runtime = self.runtime.as_ref();
            if let Some(runtime) = runtime {
                let _ = runtime.block_on_checked(async {
                    use futures::SinkExt;
                    let _ = sink
                        .send(tokio_tungstenite::tungstenite::Message::Close(None))
                        .await;
                })?;
            }
        }
        self.websocket_read = None;

        // 清除 WebSocket 增强状态
        self.ws_reconnect_attempts = 0;
        self.ws_reconnect_start_time = None;
        self.ws_last_reconnect_attempt = None;
        self.ws_message_buffer.clear();
        self.ws_last_sent_id = None;
        self.ws_last_pong_time = None;
        self.ws_last_keepalive_time = None;
        self.ws_last_tick_time = None;
        self.ws_permanently_closed = false;

        // 最后再清理运行时（确保 Close 帧已发送）。使用 background shutdown，
        // 避免取消中的 HTTP future 让 Runtime::drop 阻塞等待远端响应。
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }

        self.state = TransportState::Closed;
        http_session_close_result
    }

    fn close_streamable_http_session(&self) -> Result<(), McpError> {
        if self.config.transport_type != TransportType::StreamableHttp {
            return Ok(());
        }
        let session_id = self.current_http_session_id()?;
        let Some(session_id) = session_id else {
            return Ok(());
        };
        self.clear_http_session_id()?;
        let url = self.config.url.as_deref().ok_or(McpError::NotConnected)?;
        self.check_network_url(url, &t("mcp.transport.closeMcpStreamableHttpSession"))?;
        let client = self
            .http_client
            .as_ref()
            .ok_or(McpError::NotConnected)?
            .clone();
        let runtime = self.runtime_handle()?;
        let url = url.to_string();
        let headers = self.config.headers.clone();
        let status = runtime
            .block_on_checked(async move {
                let mut request = client.delete(url).header(MCP_SESSION_ID_HEADER, session_id);
                for (key, value) in &headers {
                    request = request.header(key, value);
                }
                request.send().await.map(|response| response.status())
            })?
            .map_err(|error| McpError::Io {
                context: t("mcp.transport.closeHttpSessionFailed"),
                description: error.to_string(),
            })?;
        if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(McpError::Io {
                context: t("mcp.transport.closeHttpSessionError"),
                description: format!("HTTP {status}"),
            })
        }
    }

    /// 生成下一个请求 ID。
    pub fn next_request_id(&mut self) -> u64 {
        self.request_id += 1;
        self.request_id
    }

    /// 发送 JSON-RPC 通知（不需要响应）。
    ///
    /// 用于发送 `notifications/initialized` 等单向通知。
    /// 通知不包含 ID，服务端不会回复。
    pub fn send_notification(
        &mut self,
        notification: crate::McpJsonRpcWireNotification,
    ) -> Result<(), McpError> {
        let json = serde_json::to_string(&notification).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.transport.serializeJsonRpcNotificationFailed",
                &[("error", &error.to_string())],
            ),
        })?;
        match self.config.transport_type {
            TransportType::Stdio => {
                let child = self.child.as_mut().ok_or(McpError::NotConnected)?;
                let stdin = child.stdin.as_mut().ok_or_else(|| McpError::Io {
                    context: t("mcp.transport.cannotGetStdin"),
                    description: t("mcp.transport.stdinUnavailable"),
                })?;
                writeln!(stdin, "{json}").map_err(|error| McpError::Io {
                    context: t("mcp.transport.writeStdinFailed"),
                    description: error.to_string(),
                })?;
                stdin.flush().map_err(|error| McpError::Io {
                    context: t("mcp.transport.flushStdinFailed"),
                    description: error.to_string(),
                })
            }
            TransportType::Sse => {
                // SSE 模式：通过 HTTP POST 发送通知到消息端点
                let endpoint = self
                    .sse_message_endpoint
                    .as_deref()
                    .ok_or(McpError::NotConnected)?;
                self.check_network_url(endpoint, &t("mcp.sendSseNotification"))?;
                if let (Some(client), Some(runtime), Some(endpoint)) =
                    (&self.http_client, &self.runtime, &self.sse_message_endpoint)
                {
                    let client_clone = client.clone();
                    let endpoint_clone = endpoint.clone();
                    let headers = self.config.headers.clone();
                    runtime.block_on_checked(async {
                        let mut request = client_clone
                            .post(&endpoint_clone)
                            .header("Content-Type", "application/json");
                        for (key, value) in &headers {
                            request = request.header(key, value);
                        }
                        let response =
                            request.body(json).send().await.map_err(|e| McpError::Io {
                                context: t("mcp.transport.sendSseNotificationFailed2"),
                                description: crate::error::redact_url_query(&e.to_string()),
                            })?;
                        if response.status().is_success() {
                            Ok(())
                        } else {
                            Err(McpError::Io {
                                context: t("mcp.transport.sendSseNotificationFailed2"),
                                description: format!("HTTP {}", response.status()),
                            })
                        }
                    })?
                } else {
                    Err(McpError::NotConnected)
                }
            }
            TransportType::StreamableHttp => {
                // Streamable HTTP 模式：通过 HTTP POST 发送通知
                let url = self.config.url.as_deref().ok_or(McpError::NotConnected)?;
                self.check_network_url(url, &t("mcp.transport.sendMcpHttpNotification"))?;
                if let (Some(client), Some(runtime)) = (&self.http_client, &self.runtime) {
                    let client_clone = client.clone();
                    let url_clone = url.to_string();
                    let headers = self.config.headers.clone();
                    let session_id = self.current_http_session_id()?;
                    runtime.block_on_checked(async {
                        let mut request = client_clone
                            .post(&url_clone)
                            .header("Content-Type", "application/json")
                            .header("Accept", STREAMABLE_HTTP_ACCEPT);
                        for (key, value) in &headers {
                            request = request.header(key, value);
                        }
                        if let Some(session_id) = &session_id {
                            request = request.header(MCP_SESSION_ID_HEADER, session_id);
                        }
                        let response =
                            request.body(json).send().await.map_err(|e| McpError::Io {
                                context: t("mcp.transport.sendHttpNotificationFailed"),
                                description: crate::error::redact_url_query(&e.to_string()),
                            })?;
                        if response.status().is_success() {
                            Ok(())
                        } else {
                            Err(McpError::Io {
                                context: t("mcp.transport.sendHttpNotificationFailed"),
                                description: format!("HTTP {}", response.status()),
                            })
                        }
                    })?
                } else {
                    Err(McpError::NotConnected)
                }
            }
            TransportType::WebSocket => {
                // WebSocket 模式：直接写入 WebSocket 消息
                self.write_websocket_text(&json)
            }
        }
    }
}

impl std::fmt::Debug for TransportConnection {
    /// 调试输出。
    ///
    /// 由于 Child、Client、Runtime 和 WebSocket stream 不实现 Debug，使用布尔标记代替。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransportConnection")
            .field("config", &self.config)
            .field("state", &self.state)
            .field("has_child", &self.child.is_some())
            .field("has_stdio_reader", &self.stdio_reader_thread.is_some())
            .field("request_id", &self.request_id)
            .field("has_http_client", &self.http_client.is_some())
            .field("has_runtime", &self.runtime.is_some())
            .field("sse_endpoint", &self.sse_endpoint)
            .field("sse_message_endpoint", &self.sse_message_endpoint)
            .field("has_sse_reader", &self.sse_message_router.is_some())
            .field("has_websocket", &self.websocket_sink.is_some())
            .field("ws_reconnect_attempts", &self.ws_reconnect_attempts)
            .field("ws_buffer_size", &self.ws_message_buffer.len())
            .field("ws_permanently_closed", &self.ws_permanently_closed)
            .finish()
    }
}

impl Drop for TransportConnection {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// 从 HTTP 响应体识别 MCP session 过期错误。
///
/// 旧 TS `isMcpSessionExpiredError` 只在 HTTP 404 且 JSON-RPC error code 为 -32001 时
/// 认定 session 过期，避免把普通 404 或错误 URL 误当成可重连 session。
pub(crate) fn session_expired_message(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let error = value.get("error")?;
    let code = error.get("code")?.as_i64()?;
    if code != -32001 {
        return None;
    }
    Some(
        error
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Session not found")
            .to_string(),
    )
}

/// 粗略判断 body 是否是 SSE event stream。
fn looks_like_sse_event_stream(body: &str) -> bool {
    body.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with("data:") || trimmed.starts_with("event:") || trimmed.starts_with("id:")
    })
}

/// 判断 HTTP response 是否应该按 SSE event stream 解析。
pub(crate) fn is_sse_event_stream_response(content_type: &str, body: &str) -> bool {
    content_type
        .split(';')
        .any(|part| part.trim().eq_ignore_ascii_case("text/event-stream"))
        || looks_like_sse_event_stream(body)
}

/// 从 MCP SSE 握手流中解析 `event: endpoint` 对应的 message URL。
///
/// MCP SDK SSE transport 由服务端在 SSE stream 中下发 client-to-server endpoint。
/// `data` 可以是绝对 URL，也可以是相对路径。
///
/// 安全约束：解析出的 endpoint 必须与 `base_url` 同源（scheme + host + port），
/// 否则返回 `Err`，避免把携带 `config.headers`（如 Authorization）的 POST 发往第三方。
/// 返回 `Ok(None)` 表示 stream 中没有 endpoint 事件。
fn sse_endpoint_event_message_url(body: &str, base_url: &str) -> Result<Option<String>, String> {
    let mut current_event: Option<String> = None;
    let mut current_data: Vec<String> = Vec::new();

    fn finish_event(
        event: &Option<String>,
        data: &[String],
        base_url: &str,
    ) -> Result<Option<String>, String> {
        if event.as_deref() != Some("endpoint") || data.is_empty() {
            return Ok(None);
        }
        let raw = data.join("\n").trim().to_string();
        if raw.is_empty() {
            return Ok(None);
        }
        let base =
            reqwest::Url::parse(base_url).map_err(|e| format!("invalid SSE base URL: {e}"))?;
        // 绝对 URL 与相对路径统一经 join 解析，再做同源校验。
        let resolved = base
            .join(&raw)
            .map_err(|e| format!("invalid SSE endpoint `{raw}`: {e}"))?;
        if !is_same_origin(&base, &resolved) {
            return Err(format!(
                "SSE endpoint `{resolved}` is not same-origin with `{base_url}`; refusing to send credentials"
            ));
        }
        Ok(Some(resolved.to_string()))
    }

    for raw_line in body.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if let Some(url) = finish_event(&current_event, &current_data, base_url)? {
                return Ok(Some(url));
            }
            current_event = None;
            current_data.clear();
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        if let Some(event) = line.strip_prefix("event:") {
            current_event = Some(event.strip_prefix(' ').unwrap_or(event).trim().to_string());
        } else if let Some(data) = line.strip_prefix("data:") {
            current_data.push(data.strip_prefix(' ').unwrap_or(data).to_string());
        }
    }

    finish_event(&current_event, &current_data, base_url)
}

/// 判断两个 URL 是否同源（scheme、host、端口一致，端口按默认值归一）。
fn is_same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str().is_some()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

/// 从 SSE event stream body 中解析目标 JSON-RPC response。
///
/// MCP Streamable HTTP POST 允许返回 `text/event-stream`；同一个 stream 里可能在目标
/// response 之前穿插 notification/request，因此这里按 JSON-RPC id 选出目标响应。
pub(crate) fn parse_sse_jsonrpc_response_body(
    body: &str,
    target_id: &str,
    context: &str,
) -> Result<McpJsonRpcWireResponse, McpError> {
    parse_sse_jsonrpc_response_body_with_dispatch(body, target_id, context, |_| Ok(()))
}

/// 从 SSE event stream body 中解析目标 JSON-RPC response，并分发目标响应前的其它消息。
fn parse_sse_jsonrpc_response_body_with_dispatch<F>(
    body: &str,
    target_id: &str,
    context: &str,
    mut dispatch: F,
) -> Result<McpJsonRpcWireResponse, McpError>
where
    F: FnMut(McpJsonRpcMessage) -> Result<(), McpError>,
{
    for event_data in sse_event_data_chunks(body) {
        let data = event_data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let message: McpJsonRpcMessage =
            serde_json::from_str(data).map_err(|error| McpError::Parse {
                reason: t_with_params(
                    "mcp.transport.parseContextSseJsonRpcEventFailed",
                    &[("context", context), ("error", &error.to_string())],
                ),
            })?;
        if let McpJsonRpcMessage::Response(response) = message {
            if response.id.as_stable_string() == target_id {
                return Ok(response);
            }
        } else {
            dispatch(message)?;
        }
    }
    Err(McpError::Parse {
        reason: t_with_params(
            "mcp.transport.sseTargetResponseNotFound",
            &[("context", context), ("targetId", target_id)],
        ),
    })
}

/// 解析 SSE body 中每个 event 的 data payload。
///
/// 多个 `data:` 行按 SSE 规范用 `\n` 拼接；其它字段和 comment 行会被忽略。
fn sse_event_data_chunks(body: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current_data: Vec<String> = Vec::new();
    for raw_line in body.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if !current_data.is_empty() {
                chunks.push(current_data.join("\n"));
                current_data.clear();
            }
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        if let Some(data) = line.strip_prefix("data:") {
            current_data.push(data.strip_prefix(' ').unwrap_or(data).to_string());
        }
    }
    if !current_data.is_empty() {
        chunks.push(current_data.join("\n"));
    }
    chunks
}

#[cfg(test)]
mod tests {
    fn serve_fixed_body_once(body_len: usize) -> std::net::SocketAddr {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&vec![b'a'; body_len]);
        });
        address
    }

    #[test]
    fn http_response_body_is_capped_while_streaming() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let client = reqwest::Client::new();

        let address = serve_fixed_body_once(64);
        let response = runtime
            .block_on(client.get(format!("http://{address}/")).send())
            .unwrap();
        let error = runtime
            .block_on(super::read_response_text_limited(response, 16))
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{error}");

        let address = serve_fixed_body_once(8);
        let response = runtime
            .block_on(client.get(format!("http://{address}/")).send())
            .unwrap();
        let body = runtime
            .block_on(super::read_response_text_limited(response, 16))
            .unwrap();
        assert_eq!(body, "aaaaaaaa");
    }

    #[test]
    fn sse_notification_sends_configured_headers() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let count = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..count]).to_ascii_lowercase();
            stream
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            request
        });

        let config = super::TransportConfig::sse(format!("http://{address}/sse"))
            .with_header("Authorization", "Bearer test-token");
        let mut connection = super::TransportConnection::new(config);
        connection.http_client = Some(reqwest::Client::new());
        connection.runtime = Some(tokio::runtime::Runtime::new().unwrap());
        connection.sse_message_endpoint = Some(format!("http://{address}/message"));
        connection.state = super::TransportState::Connected;

        connection
            .send_notification(super::McpJsonRpcWireNotification::new(
                "notifications/initialized",
                None,
            ))
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.contains("authorization: bearer test-token"),
            "{request}"
        );
    }

    #[test]
    fn bounded_reader_limits_frames_and_preserves_split_utf8() {
        let mut text = String::new();
        let mut reader =
            std::io::BufReader::with_capacity(1, std::io::Cursor::new("插件\n".as_bytes()));
        assert_eq!(
            super::read_bounded_line(&mut reader, &mut text, 7).unwrap(),
            7
        );
        assert_eq!(text, "插件\n");
        let mut reader = std::io::Cursor::new(vec![b'x'; 4096]);
        assert_eq!(
            super::read_bounded_line(&mut reader, &mut text, 1024)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
        let mut reader = std::io::Cursor::new(vec![0xff, b'\n']);
        assert!(super::read_bounded_line(&mut reader, &mut text, 16).is_err());
    }

    use super::*;
    #[cfg(windows)]
    #[test]
    fn closing_stdio_transport_terminates_its_live_descendant() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows::Win32::{
            Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        let directory = std::env::temp_dir().join(format!(
            "poem-mcp-job-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let marker = directory.join("child.pid");
        let script = "$i=New-Object Diagnostics.ProcessStartInfo; $i.FileName=Join-Path $PSHOME 'powershell.exe'; $i.Arguments='-NoLogo -NoProfile -NonInteractive -Command Start-Sleep -Seconds 30'; $i.UseShellExecute=$false; $i.CreateNoWindow=$true; $p=[Diagnostics.Process]::Start($i); [IO.File]::WriteAllText($env:POEM_STDIO_JOB_PID,[string]$p.Id); Start-Sleep -Seconds 30";
        let mut config = TransportConfig::stdio("powershell.exe").with_args(vec![
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
            script.into(),
        ]);
        config
            .env
            .insert("POEM_STDIO_JOB_PID".into(), marker.display().to_string());
        let mut connection = TransportConnection::new(config);
        connection.connect().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            if let Ok(value) = std::fs::read_to_string(&marker) {
                if let Ok(pid) = value.parse::<u32>() {
                    break pid;
                }
            }
            assert!(
                Instant::now() < deadline,
                "stdio descendant did not become ready"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap();
        let pinned = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        assert_eq!(
            unsafe { WaitForSingleObject(HANDLE(pinned.as_raw_handle()), 0) },
            WAIT_TIMEOUT
        );
        connection.close().unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(HANDLE(pinned.as_raw_handle()), 5_000) },
            WAIT_OBJECT_0
        );
        std::fs::remove_file(marker).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn stdio_inherits_windows_profile_paths_but_not_ambient_credentials() {
        for key in ["APPDATA", "LOCALAPPDATA", "USERPROFILE", "SYSTEMROOT"] {
            assert!(TransportConnection::is_safe_inherited_stdio_env_key(
                std::ffi::OsStr::new(key)
            ));
        }
        for key in [
            "OPENAI_API_KEY",
            "MCP_ACCESS_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "PYTHONHOME",
            "PYTHONPATH",
        ] {
            assert!(!TransportConnection::is_safe_inherited_stdio_env_key(
                std::ffi::OsStr::new(key)
            ));
        }
    }

    use crate::{
        ElicitationResult, FnElicitationResponder, McpCancellationToken, McpJsonRpcId,
        McpJsonRpcMessage, McpJsonRpcWireNotification, McpJsonRpcWireRequest,
        McpJsonRpcWireResponse, McpRequestControl, NoopElicitationHookRuntime,
        SharedMcpElicitationRuntime,
    };
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn deny_all_network_guard() -> NetworkGuard {
        NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll).with_enforcement(true)
    }

    /// 校验传输配置创建。
    #[test]
    fn transport_config_creation() {
        let config = TransportConfig::stdio("mcp-server")
            .with_args(vec!["--verbose".to_string()])
            .with_env("DEBUG", "1")
            .with_timeout(Duration::from_secs(60));
        assert_eq!(config.transport_type, TransportType::Stdio);
        assert_eq!(config.command, Some("mcp-server".to_string()));
        assert_eq!(config.args, vec!["--verbose"]);
        assert_eq!(config.env.get("DEBUG"), Some(&"1".to_string()));
    }

    /// 校验 SSE 传输配置。
    #[test]
    fn transport_config_sse() {
        let config = TransportConfig::sse("http://localhost:8080/sse");
        assert_eq!(config.transport_type, TransportType::Sse);
        assert_eq!(config.url, Some("http://localhost:8080/sse".to_string()));
    }

    #[test]
    fn metadata_list_changed_notifications_reach_observer() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tools = Arc::new(AtomicUsize::new(0));
        let resources = Arc::new(AtomicUsize::new(0));
        let prompts = Arc::new(AtomicUsize::new(0));
        let observer = McpMetadataChangeObserver::new({
            let tools = Arc::clone(&tools);
            let resources = Arc::clone(&resources);
            let prompts = Arc::clone(&prompts);
            move |kind| match kind {
                McpMetadataChangeKind::Tools => {
                    tools.fetch_add(1, Ordering::SeqCst);
                }
                McpMetadataChangeKind::Resources => {
                    resources.fetch_add(1, Ordering::SeqCst);
                }
                McpMetadataChangeKind::Prompts => {
                    prompts.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        for method in [
            "notifications/tools/list_changed",
            "notifications/resources/list_changed",
            "notifications/prompts/list_changed",
            "notifications/progress",
        ] {
            notify_metadata_change(
                Some(&observer),
                &McpJsonRpcMessage::Notification(McpJsonRpcWireNotification::new(method, None)),
            );
        }
        assert_eq!(tools.load(Ordering::SeqCst), 1);
        assert_eq!(resources.load(Ordering::SeqCst), 1);
        assert_eq!(prompts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn transport_config_websocket() {
        let config = TransportConfig::websocket("ws://127.0.0.1:48123");
        assert_eq!(config.transport_type, TransportType::WebSocket);
        assert_eq!(config.url, Some("ws://127.0.0.1:48123".to_string()));
    }

    #[test]
    fn network_guard_denies_sse_before_connecting() {
        let config = TransportConfig::sse("http://127.0.0.1:9/sse")
            .with_network_guard(deny_all_network_guard());
        let mut connection = TransportConnection::new(config);
        let error = connection.connect().unwrap_err();
        assert!(matches!(error, McpError::Io { .. }));
        assert_eq!(error.error_code(), "0xP000F008");
        assert_eq!(
            connection.state(),
            &TransportState::Error(error.to_string())
        );
    }

    #[test]
    fn network_guard_denies_streamable_http_before_client_creation() {
        let config = TransportConfig::streamable_http("https://blocked.example/mcp")
            .with_network_guard(deny_all_network_guard());
        let mut connection = TransportConnection::new(config);
        let error = connection.connect().unwrap_err();
        assert!(matches!(error, McpError::Io { .. }));
        assert_eq!(error.error_code(), "0xP000F008");
        assert!(connection.http_client.is_none());
        assert!(connection.runtime.is_none());
    }

    #[test]
    fn network_guard_denies_websocket_before_runtime_creation() {
        let config = TransportConfig::websocket("wss://blocked.example/mcp")
            .with_network_guard(deny_all_network_guard());
        let mut connection = TransportConnection::new(config);
        let error = connection.connect().unwrap_err();
        assert!(matches!(error, McpError::Io { .. }));
        assert_eq!(error.error_code(), "0xP000F008");
        assert!(connection.runtime.is_none());
    }

    #[test]
    fn network_guard_allows_configured_subdomains() {
        let guard = NetworkGuard::new(poem_sandbox::NetworkPermission::AllowDomains(vec![
            "example.com".to_string(),
        ]))
        .with_enforcement(true);
        let connection = TransportConnection::new(
            TransportConfig::streamable_http("https://api.example.com/mcp")
                .with_network_guard(guard),
        );
        assert!(
            connection
                .check_network_url("https://api.example.com/mcp", "测试")
                .is_ok()
        );
        assert!(
            connection
                .check_network_url("https://example.net/mcp", "测试")
                .is_err()
        );
    }

    #[test]
    fn stdio_transport_does_not_require_network_permission() {
        let connection = TransportConnection::new(
            TransportConfig::stdio("unused").with_network_guard(deny_all_network_guard()),
        );
        assert!(connection.config.network_guard.is_some());
        assert_eq!(connection.config.transport_type, TransportType::Stdio);
    }

    /// 校验传输连接状态。
    #[test]
    fn transport_connection_state() {
        let config = TransportConfig::stdio("echo");
        let conn = TransportConnection::new(config);
        assert_eq!(conn.state(), &TransportState::Disconnected);
        assert!(!conn.is_connected());

        // 注意：实际连接测试需要真实的 MCP 服务器
        // 这里只测试状态管理
    }

    /// 校验请求 ID 递增。
    #[test]
    fn request_id_increment() {
        let config = TransportConfig::stdio("echo");
        let mut conn = TransportConnection::new(config);
        assert_eq!(conn.next_request_id(), 1);
        assert_eq!(conn.next_request_id(), 2);
        assert_eq!(conn.next_request_id(), 3);
    }

    /// 校验标准 JSON-RPC 消息行可以解析为 request/notification/response。
    #[test]
    fn transport_parses_standard_jsonrpc_message_lines() {
        let request = TransportConnection::parse_jsonrpc_message_line(
            r#"{"jsonrpc":"2.0","id":"req-1","method":"elicitation/create","params":{"message":"Need input"}}"#,
        )
        .unwrap();
        match request {
            McpJsonRpcMessage::Request(request) => {
                assert_eq!(request.id, McpJsonRpcId::String("req-1".to_string()));
                assert_eq!(request.method, "elicitation/create");
            }
            _ => panic!("expected request"),
        }

        let notification = TransportConnection::parse_jsonrpc_message_line(
            r#"{"jsonrpc":"2.0","method":"notifications/elicitationComplete","params":{"elicitationId":"elicit-1"}}"#,
        )
        .unwrap();
        match notification {
            McpJsonRpcMessage::Notification(notification) => {
                assert_eq!(notification.method, "notifications/elicitationComplete");
            }
            _ => panic!("expected notification"),
        }

        let response = TransportConnection::parse_jsonrpc_message_line(
            r#"{"jsonrpc":"2.0","id":7,"result":{"ok":true}}"#,
        )
        .unwrap();
        match response {
            McpJsonRpcMessage::Response(response) => {
                assert_eq!(response.id, McpJsonRpcId::Number(7));
                assert_eq!(response.result, Some(json!({"ok":true})));
            }
            _ => panic!("expected response"),
        }
    }

    /// 校验标准 JSON-RPC 消息能序列化为可写回 transport 的单行 JSON。
    #[test]
    fn transport_serializes_standard_jsonrpc_message_line() {
        let line =
            TransportConnection::serialize_jsonrpc_message_line(&McpJsonRpcMessage::Response(
                McpJsonRpcWireResponse::ok("req-1", json!({"action":"cancel"})),
            ))
            .unwrap();
        assert_eq!(
            line,
            r#"{"jsonrpc":"2.0","id":"req-1","result":{"action":"cancel"}}"#
        );

        let notification_line =
            TransportConnection::serialize_jsonrpc_message_line(&McpJsonRpcMessage::Notification(
                McpJsonRpcWireNotification::new("notifications/ready", None),
            ))
            .unwrap();
        assert_eq!(
            notification_line,
            r#"{"jsonrpc":"2.0","method":"notifications/ready"}"#
        );
    }

    /// 校验 Streamable HTTP/SSE body 可以解析出目标 JSON-RPC response。
    #[test]
    fn transport_parses_sse_jsonrpc_response_body() {
        let body = concat!(
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"p\":1}}\n",
            "\n",
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"id\":\"req-1\",\"result\":{\"ok\":true}}\n",
            "\n",
        );

        let response = parse_sse_jsonrpc_response_body(body, "req-1", "HTTP").unwrap();

        assert_eq!(response.id.as_stable_string(), "req-1");
        assert_eq!(response.result, Some(json!({"ok": true})));
    }

    /// 校验 SSE 目标 response 前的 server-to-client request 会交给 dispatch 回调。
    #[test]
    fn transport_dispatches_sse_messages_before_target_response() {
        let body = concat!(
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"id\":\"elicit-1\",\"method\":\"elicitation/create\",\"params\":{\"message\":\"Need input\"}}\n",
            "\n",
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"id\":\"req-1\",\"result\":{\"ok\":true}}\n",
            "\n",
        );
        let mut seen_methods = Vec::new();

        let response =
            parse_sse_jsonrpc_response_body_with_dispatch(body, "req-1", "HTTP", |message| {
                match message {
                    McpJsonRpcMessage::Request(request) => seen_methods.push(request.method),
                    McpJsonRpcMessage::Notification(notification) => {
                        seen_methods.push(notification.method)
                    }
                    McpJsonRpcMessage::Response(_) => {}
                }
                Ok(())
            })
            .unwrap();

        assert_eq!(seen_methods, vec!["elicitation/create".to_string()]);
        assert_eq!(response.id.as_stable_string(), "req-1");
        assert_eq!(response.result, Some(json!({"ok": true})));
    }

    /// 校验 SSE 多行 data 按规范用换行拼接。
    #[test]
    fn transport_parses_multiline_sse_data_chunks() {
        let body = concat!(
            "data: {\"jsonrpc\":\"2.0\",\n",
            "data: \"id\":\"req-2\",\n",
            "data: \"result\":{\"ok\":true}}\n",
            "\n",
        );

        let chunks = sse_event_data_chunks(body);

        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].contains('\n'));
        let response = parse_sse_jsonrpc_response_body(body, "req-2", "HTTP").unwrap();
        assert_eq!(response.result, Some(json!({"ok": true})));
    }

    /// 校验 MCP SSE 握手使用服务端下发的 endpoint，而不是硬编码 `<sse>/message`。
    #[test]
    fn transport_parses_sse_endpoint_event_message_url() {
        let body = concat!(
            ": comment\n",
            "event: endpoint\n",
            "data: /messages?sessionId=abc\n",
            "\n",
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "\n",
        );

        let url = sse_endpoint_event_message_url(body, "https://mcp.example.test/sse")
            .unwrap()
            .unwrap();

        assert_eq!(url, "https://mcp.example.test/messages?sessionId=abc");
    }

    #[test]
    fn transport_parses_absolute_sse_endpoint_event_message_url() {
        let body = concat!(
            "event: endpoint\n",
            "data: https://mcp.example.test/custom/message\n",
            "\n",
        );

        let url = sse_endpoint_event_message_url(body, "https://mcp.example.test/sse")
            .unwrap()
            .unwrap();

        assert_eq!(url, "https://mcp.example.test/custom/message");
    }

    #[test]
    fn transport_sse_endpoint_same_origin_is_accepted_and_relative_resolved() {
        let relative = concat!(
            "event: endpoint
",
            "data: messages?sessionId=1
",
            "
"
        );
        assert_eq!(
            sse_endpoint_event_message_url(relative, "https://mcp.example.test/sse/")
                .unwrap()
                .as_deref(),
            Some("https://mcp.example.test/sse/messages?sessionId=1"),
        );
        let same = concat!(
            "event: endpoint
",
            "data: https://mcp.example.test:443/msg
",
            "
"
        );
        assert_eq!(
            sse_endpoint_event_message_url(same, "https://mcp.example.test/sse")
                .unwrap()
                .as_deref(),
            Some("https://mcp.example.test/msg"),
        );
    }

    #[test]
    fn transport_sse_endpoint_cross_origin_is_rejected() {
        let cross = concat!(
            "event: endpoint
",
            "data: https://evil.example.test/steal
",
            "
"
        );
        assert!(sse_endpoint_event_message_url(cross, "https://mcp.example.test/sse").is_err());
        let downgrade = concat!(
            "event: endpoint
",
            "data: http://mcp.example.test/msg
",
            "
"
        );
        assert!(sse_endpoint_event_message_url(downgrade, "https://mcp.example.test/sse").is_err());
        let port = concat!(
            "event: endpoint
",
            "data: https://mcp.example.test:8443/msg
",
            "
"
        );
        assert!(sse_endpoint_event_message_url(port, "https://mcp.example.test/sse").is_err());
    }

    #[test]
    fn transport_sse_no_endpoint_event_returns_none() {
        let body = concat!(
            "event: message
",
            "data: {}
",
            "
"
        );
        assert_eq!(
            sse_endpoint_event_message_url(body, "https://mcp.example.test/sse").unwrap(),
            None
        );
    }

    /// 校验 SSE body 中没有目标 response 时返回解析错误。
    #[test]
    fn transport_sse_response_body_requires_target_response() {
        let body = concat!(
            "data: {\"jsonrpc\":\"2.0\",\"id\":\"other\",\"result\":{\"ok\":true}}\n",
            "\n",
        );

        let error = parse_sse_jsonrpc_response_body(body, "req-missing", "HTTP").unwrap_err();

        assert!(matches!(error, McpError::Parse { .. }));
        assert_eq!(error.error_code(), "0xP000F007");
    }

    /// 校验 stdio 在等待目标响应期间会处理 server 主动发起的 elicitation request。
    #[test]
    fn transport_stdio_dispatches_elicitation_before_target_response() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_stdio_elicitation_server();
        let mut conn = TransportConnection::new(
            TransportConfig::stdio(python)
                .with_args(vec![script_path.to_string_lossy().to_string()]),
        );
        conn.connect().unwrap();

        let mut handler = crate::McpElicitationHandler::new(
            FnElicitationResponder::new(|request| {
                assert_eq!(request.server_name, "mock-server");
                assert_eq!(request.request_id, "elicit-1");
                assert_eq!(request.params.message, "Need input");
                Ok(ElicitationResult::accept(Some(
                    json!({"value":"from-rust"}),
                )))
            }),
            NoopElicitationHookRuntime,
        );

        let response = conn
            .send_jsonrpc_request_with_elicitation_dispatch(
                "mock-server",
                McpJsonRpcWireRequest::new("client-1", "tools/list", Some(json!({}))),
                &mut handler,
            )
            .unwrap();

        assert_eq!(response.id.as_stable_string(), "client-1");
        assert_eq!(
            response.result,
            Some(json!({
                "sawElicitationAction": "accept",
                "sawElicitationContent": {"value":"from-rust"}
            }))
        );

        let _ = conn.close();
        let _ = fs::remove_file(script_path);
    }

    #[test]
    fn transport_controlled_stdio_dispatches_shared_elicitation_runtime() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_stdio_elicitation_server();
        let mut conn = TransportConnection::new(
            TransportConfig::stdio(python)
                .with_args(vec![script_path.to_string_lossy().to_string()]),
        );
        conn.connect().unwrap();
        let runtime = SharedMcpElicitationRuntime::new(
            FnElicitationResponder::new(|request| {
                assert_eq!(request.server_name, "controlled-server");
                Ok(ElicitationResult::accept(Some(
                    json!({"value":"from-rust"}),
                )))
            }),
            NoopElicitationHookRuntime,
        );
        let control =
            McpRequestControl::with_timeout(McpCancellationToken::new(), Duration::from_secs(2));

        let response = conn
            .send_jsonrpc_request_with_elicitation_runtime_and_control(
                "controlled-server",
                McpJsonRpcWireRequest::new("client-1", "tools/list", Some(json!({}))),
                &runtime,
                &control,
            )
            .unwrap();

        assert_eq!(response.id.as_stable_string(), "client-1");
        assert_eq!(response.result.unwrap()["sawElicitationAction"], "accept");
        let _ = conn.close();
        let _ = fs::remove_file(script_path);
    }

    #[test]
    fn transport_stdio_receives_notification_between_requests() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let script_path = write_temp_stdio_unsolicited_notification_server();
        let (notification_tx, notification_rx) = std::sync::mpsc::sync_channel(1);
        let observer = McpNotificationObserver::new(move |method, params| {
            let _ = notification_tx.send((method, params));
        });
        let mut conn = TransportConnection::new(
            TransportConfig::stdio(python)
                .with_args(vec![script_path.to_string_lossy().to_string()])
                .with_notification_callback(observer),
        );
        conn.connect().unwrap();

        let (method, params) = notification_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("persistent stdio reader must deliver an unsolicited notification");
        assert_eq!(method, "notifications/poem/channel");
        assert_eq!(params.unwrap()["content"], "hello between requests");

        let response = conn
            .send_wire_request(McpJsonRpcWireRequest::new(
                "after-notification",
                "tools/list",
                Some(json!({})),
            ))
            .unwrap();
        assert_eq!(response.id.as_stable_string(), "after-notification");
        assert_eq!(response.result, Some(json!({"ok": true})));

        let _ = conn.close();
        let _ = fs::remove_file(script_path);
    }

    /// 查找可用 Python 命令。
    fn find_python_command() -> Option<String> {
        ["python", "py"].into_iter().find_map(|command| {
            std::process::Command::new(command)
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
            "poem-mcp-stdio-elicit-{}-{}.py",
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

client_request = json.loads(sys.stdin.readline())
print(json.dumps({
    "jsonrpc": "2.0",
    "id": "elicit-1",
    "method": "elicitation/create",
    "params": {
        "message": "Need input",
        "requestedSchema": {"type": "object"}
    },
}), flush=True)
elicitation_response = json.loads(sys.stdin.readline())
print(json.dumps({
    "jsonrpc": "2.0",
    "id": client_request["id"],
    "result": {
        "sawElicitationAction": elicitation_response["result"]["action"],
        "sawElicitationContent": elicitation_response["result"].get("content"),
    },
}), flush=True)
"#,
        )
        .unwrap();
        path
    }

    fn write_temp_stdio_unsolicited_notification_server() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "poem-mcp-stdio-notification-{}-{}.py",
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

print(json.dumps({
    "jsonrpc": "2.0",
    "method": "notifications/poem/channel",
    "params": {"content": "hello between requests"},
}), flush=True)

for line in sys.stdin:
    request = json.loads(line)
    print(json.dumps({
        "jsonrpc": "2.0",
        "id": request["id"],
        "result": {"ok": True},
    }), flush=True)
"#,
        )
        .unwrap();
        path
    }

    // ── WebSocket 增强测试 ──────────────────────────────────────

    /// 校验 WebSocket 配置新字段。
    #[test]
    fn websocket_config_enhancements() {
        let config = TransportConfig::websocket("ws://localhost:8080/ws")
            .with_auto_reconnect(false)
            .with_header("Authorization", "Bearer token123")
            .with_header("X-Custom-Header", "custom-value")
            .with_max_buffer_size(500);

        assert_eq!(config.transport_type, TransportType::WebSocket);
        assert_eq!(config.auto_reconnect, false);
        assert_eq!(
            config.headers.get("Authorization"),
            Some(&"Bearer token123".to_string())
        );
        assert_eq!(
            config.headers.get("X-Custom-Header"),
            Some(&"custom-value".to_string())
        );
        assert_eq!(config.max_buffer_size, 500);
    }

    /// 校验 WebSocket 默认配置。
    #[test]
    fn websocket_default_config() {
        let config = TransportConfig::websocket("ws://localhost:8080/ws");
        assert_eq!(config.auto_reconnect, true);
        assert!(config.headers.is_empty());
        assert_eq!(config.max_buffer_size, 1000);
    }

    /// 校验 WebSocket 重连延迟指数退避。
    #[test]
    fn websocket_reconnect_delay() {
        let config = TransportConfig::websocket("ws://localhost:8080/ws");
        let mut conn = TransportConnection::new(config);

        // 首次重连: 1000ms
        assert_eq!(conn.ws_reconnect_delay_ms(), 1000);

        conn.ws_reconnect_attempts = 1;
        assert_eq!(conn.ws_reconnect_delay_ms(), 2000);

        conn.ws_reconnect_attempts = 2;
        assert_eq!(conn.ws_reconnect_delay_ms(), 4000);

        conn.ws_reconnect_attempts = 5;
        assert_eq!(conn.ws_reconnect_delay_ms(), WS_MAX_RECONNECT_DELAY_MS); // 32000 capped at 30000

        conn.ws_reconnect_attempts = 10;
        assert_eq!(conn.ws_reconnect_delay_ms(), WS_MAX_RECONNECT_DELAY_MS);

        // 验证指数退避不会溢出
        conn.ws_reconnect_attempts = 20;
        assert_eq!(conn.ws_reconnect_delay_ms(), WS_MAX_RECONNECT_DELAY_MS);
    }

    /// 校验 WebSocket 重连决策逻辑。
    #[test]
    fn websocket_needs_reconnect_logic() {
        // auto_reconnect = true (默认)
        let config = TransportConfig::websocket("ws://localhost:8080/ws");
        let conn = TransportConnection::new(config);
        assert!(conn.ws_needs_reconnect());

        // auto_reconnect = false
        let config =
            TransportConfig::websocket("ws://localhost:8080/ws").with_auto_reconnect(false);
        let conn = TransportConnection::new(config);
        assert!(!conn.ws_needs_reconnect());

        // ws_permanently_closed = true
        let config = TransportConfig::websocket("ws://localhost:8080/ws");
        let mut conn = TransportConnection::new(config);
        conn.ws_permanently_closed = true;
        assert!(!conn.ws_needs_reconnect());

        // 超出重连预算
        let config = TransportConfig::websocket("ws://localhost:8080/ws");
        let mut conn = TransportConnection::new(config);
        conn.ws_reconnect_start_time =
            Some(Instant::now() - Duration::from_millis(WS_RECONNECT_GIVE_UP_MS + 1000));
        assert!(!conn.ws_needs_reconnect());
    }

    /// 校验 WebSocket 消息缓冲。
    #[test]
    fn websocket_message_buffer() {
        let config = TransportConfig::websocket("ws://localhost:8080/ws").with_max_buffer_size(3);
        let mut conn = TransportConnection::new(config);

        assert_eq!(conn.ws_buffer_size(), 0);

        conn.ws_message_buffer.push_back("msg1".to_string());
        conn.ws_message_buffer.push_back("msg2".to_string());
        conn.ws_message_buffer.push_back("msg3".to_string());
        assert_eq!(conn.ws_buffer_size(), 3);

        // 超过容量时移除最早的消息
        conn.ws_message_buffer.push_back("msg4".to_string());
        assert_eq!(conn.ws_buffer_size(), 4); // VecDeque 实际容量大于 max_buffer_size，容量限制在 write_websocket_text 中实现

        conn.ws_clear_buffer();
        assert_eq!(conn.ws_buffer_size(), 0);
    }

    /// 校验 WebSocket 永久关闭码。
    #[test]
    fn websocket_permanent_close_codes() {
        assert!(WS_PERMANENT_CLOSE_CODES.contains(&1002));
        assert!(WS_PERMANENT_CLOSE_CODES.contains(&4001));
        assert!(WS_PERMANENT_CLOSE_CODES.contains(&4003));
        assert!(!WS_PERMANENT_CLOSE_CODES.contains(&1000)); // 正常关闭
        assert!(!WS_PERMANENT_CLOSE_CODES.contains(&1001)); // Going Away
    }

    /// 校验 WebSocket 增强常量。
    #[test]
    fn websocket_constants() {
        assert_eq!(WS_BASE_RECONNECT_DELAY_MS, 1000);
        assert_eq!(WS_MAX_RECONNECT_DELAY_MS, 30000);
        assert_eq!(WS_RECONNECT_GIVE_UP_MS, 600_000);
        assert_eq!(WS_PING_INTERVAL_MS, 10000);
        assert_eq!(WS_KEEPALIVE_INTERVAL_MS, 300_000);
        assert_eq!(WS_SLEEP_DETECTION_THRESHOLD_MS, 60000);
    }

    /// 校验 TransportState Closing 状态。
    #[test]
    fn transport_state_closing() {
        let config = TransportConfig::stdio("echo");
        let mut conn = TransportConnection::new(config);
        assert_eq!(conn.state(), &TransportState::Disconnected);

        // 关闭时状态变为 Closing -> Closed
        conn.close().unwrap();
        assert_eq!(conn.state(), &TransportState::Closed);
    }

    /// 校验 WebSocket 重连尝试计数器。
    #[test]
    fn websocket_reconnect_attempts_counter() {
        let config = TransportConfig::websocket("ws://localhost:8080/ws");
        let mut conn = TransportConnection::new(config);

        assert_eq!(conn.ws_reconnect_attempts(), 0);

        conn.ws_reconnect_attempts = 5;
        assert_eq!(conn.ws_reconnect_attempts(), 5);

        // close() 会重置计数器
        conn.close().unwrap();
        assert_eq!(conn.ws_reconnect_attempts(), 0);
    }

    /// 校验 WebSocket 增强状态在 close() 后被清除。
    #[test]
    fn websocket_state_cleared_on_close() {
        let config = TransportConfig::websocket("ws://localhost:8080/ws").with_max_buffer_size(10);
        let mut conn = TransportConnection::new(config);

        // 设置一些状态
        conn.ws_reconnect_attempts = 3;
        conn.ws_message_buffer.push_back("msg1".to_string());
        conn.ws_last_sent_id = Some("id-123".to_string());
        conn.ws_permanently_closed = false;

        // close() 应清除所有状态
        conn.close().unwrap();

        assert_eq!(conn.ws_reconnect_attempts, 0);
        assert_eq!(conn.ws_message_buffer.len(), 0);
        assert!(conn.ws_last_sent_id.is_none());
        assert!(!conn.ws_permanently_closed);
    }
}

#[cfg(test)]
mod live_handshake_regressions {
    use super::*;
    use std::io::{Read, Write};
    #[test]
    fn websocket_handshake_applies_configured_timeout() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let (_socket, _) = listener.accept().unwrap();
            let _ = stop_rx.recv_timeout(Duration::from_secs(3));
        });
        let mut connection = TransportConnection::new(
            TransportConfig::websocket(format!("ws://{address}/"))
                .with_timeout(Duration::from_millis(150)),
        );
        let started = Instant::now();
        assert!(matches!(connection.connect(), Err(McpError::TimedOut)));
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = stop_tx.send(());
        worker.join().unwrap();
    }
    #[test]
    fn websocket_read_times_out_when_server_never_answers_initialize() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_nonblocking(true).unwrap();
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async move {
                let socket = tokio::net::TcpStream::from_std(socket).unwrap();
                // 完成 WebSocket 握手后保持连接打开，但永远不回应 initialize。
                let _ws = tokio_tungstenite::accept_async(socket).await.unwrap();
                let _ = tokio::task::spawn_blocking(move || {
                    stop_rx.recv_timeout(Duration::from_secs(3))
                })
                .await;
            });
        });
        let mut connection = TransportConnection::new(
            TransportConfig::websocket(format!("ws://{address}/"))
                .with_timeout(Duration::from_millis(300)),
        );
        connection.connect().unwrap();
        let started = Instant::now();
        let result = connection.send_wire_request(McpJsonRpcWireRequest::new(
            1,
            "initialize",
            Some(serde_json::json!({})),
        ));
        assert!(matches!(result, Err(McpError::TimedOut)));
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = connection.close();
        let _ = stop_tx.send(());
        worker.join().unwrap();
    }

    #[test]
    fn sse_connect_keeps_original_live_stream_and_decodes_split_unicode() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0u8; 4096];
            let bytes_read = socket.read(&mut request).unwrap();
            assert!(bytes_read > 0, "client closed before sending its request");
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n: heartbeat\r\n\r\n").unwrap();
            socket.flush().unwrap();
            std::thread::sleep(Duration::from_millis(20));
            socket
                .write_all(b"event: endpoint\r\ndata: /message\r\n\r\n")
                .unwrap();
            socket.flush().unwrap();
            let message = "data: {\"jsonrpc\":\"2.0\",\"method\":\"notice\",\"params\":{\"text\":\"中文\"}}\r\n\r\n".as_bytes();
            let split = message.iter().position(|byte| *byte >= 128).unwrap() + 1;
            socket.write_all(&message[..split]).unwrap();
            socket.flush().unwrap();
            std::thread::sleep(Duration::from_millis(20));
            socket.write_all(&message[split..]).unwrap();
            socket.flush().unwrap();
            let _ = stop_rx.recv_timeout(Duration::from_secs(3));
        });
        let (notice_tx, notice_rx) = std::sync::mpsc::channel();
        let observer = McpNotificationObserver::new(move |method, params| {
            let _ = notice_tx.send((method, params));
        });
        let mut connection = TransportConnection::new(
            TransportConfig::sse(format!("http://{address}/sse"))
                .with_timeout(Duration::from_secs(1))
                .with_notification_callback(observer),
        );
        let started = Instant::now();
        connection.connect().unwrap();
        assert_eq!(
            connection.sse_message_endpoint.as_deref(),
            Some(format!("http://{address}/message").as_str())
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        let (method, params) = notice_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(method, "notice");
        assert_eq!(params.unwrap()["text"], "中文");
        connection.close().unwrap();
        let _ = stop_tx.send(());
        worker.join().unwrap();
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;

    #[test]
    fn transport_config_debug_hides_header_and_env_values() {
        let config = TransportConfig::sse("https://h.test/sse")
            .with_header("Authorization", "Bearer SECRETVAL")
            .with_env("API_KEY", "ENVSECRET");
        let debug = format!("{config:?}");
        assert!(debug.contains("Authorization"));
        assert!(debug.contains("API_KEY"));
        assert!(!debug.contains("SECRETVAL"));
        assert!(!debug.contains("ENVSECRET"));
    }

    #[test]
    fn block_on_from_multi_thread_runtime_does_not_panic() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .build()
            .unwrap();
        let value = runtime.block_on(async {
            block_on_in_handle(&tokio::runtime::Handle::current(), async { 7 })
                .expect("multi-thread runtime must allow sync block_on")
        });
        assert_eq!(value, 7);
    }

    #[test]
    fn block_on_from_current_thread_runtime_returns_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let result = runtime.block_on(async {
            block_on_in_handle(&tokio::runtime::Handle::current(), async { 7 })
        });
        assert!(result.is_err());
    }

    #[test]
    fn remote_connect_denies_guarded_loopback_before_connecting() {
        let config = TransportConfig::sse("http://127.0.0.1:9/sse")
            .with_network_guard(NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll));
        let mut connection = TransportConnection::new(config);
        assert!(connection.connect().is_err());
        assert!(connection.runtime.is_none());
    }
}
