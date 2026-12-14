use crate::{RemoteError, network_guard};
use poem_i18n::t_with_params;
use poem_sandbox::NetworkGuard;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

const DEFAULT_SSE_HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// 传输类型。
///
/// 支持 WebSocket 和 SSE 两种传输语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// WebSocket 语义传输。
    WebSocket,
    /// SSE（Server-Sent Events）语义传输。
    SSE,
}

/// 传输帧。
///
/// 帧保存通道、文本负载和是否已脱敏。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportFrame {
    /// 通道名称。
    pub channel: String,
    /// 文本负载。
    pub payload: String,
    /// 是否已经脱敏。
    pub redacted: bool,
    /// 事件 ID（SSE 用于序列号跟踪）。
    pub event_id: Option<String>,
    /// 序列号（SSE 流中的高水位线）。
    pub sequence_num: u64,
}

/// 原始 SSE 帧。
///
/// 对齐 TS `parseSSEFrames`：支持 `event:`、`id:`、多行 `data:`，并保留纯注释帧用于
/// 调用方刷新 liveness。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SSEFrame {
    /// SSE event 字段。
    pub event: Option<String>,
    /// SSE id 字段。
    pub id: Option<String>,
    /// SSE data 字段；多行 data 以 `\n` 拼接。
    pub data: Option<String>,
    /// 是否为注释帧。
    pub is_comment: bool,
}

/// SSE 增量解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSSEFrames {
    /// 已完整解析出的帧。
    pub frames: Vec<SSEFrame>,
    /// 未完成的剩余缓冲区。
    pub remaining: String,
}

impl TransportFrame {
    /// 创建传输帧。
    ///
    /// `channel` 是通道；`payload` 是负载；`redact` 控制是否脱敏。
    pub fn new(
        channel: impl Into<String>,
        payload: impl Into<String>,
        redact: bool,
    ) -> Result<Self, RemoteError> {
        let channel = channel.into();
        if channel.trim().is_empty() {
            return Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.transportChannelCannotBeEmpty", &[]),
            });
        }
        let payload = payload.into();
        Ok(Self {
            channel,
            payload: if redact {
                redacted_text(&payload)
            } else {
                payload
            },
            redacted: redact,
            event_id: None,
            sequence_num: 0,
        })
    }

    /// 设置事件 ID。
    pub fn with_event_id(mut self, id: impl Into<String>) -> Self {
        self.event_id = Some(id.into());
        self
    }

    /// 设置序列号。
    pub fn with_sequence_num(mut self, seq: u64) -> Self {
        self.sequence_num = seq;
        self
    }
}

/// 重连配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconnectConfig {
    /// 初始重连延迟。
    pub initial_delay: Duration,
    /// 最大重连延迟（指数退避上限）。
    pub max_delay: Duration,
    /// 最大重连尝试次数。零表示不限制。
    pub max_attempts: u32,
    /// 放弃总时间上限。
    pub give_up_after: Duration,
    /// 是否启用抖动。
    pub jitter: bool,
}

impl Default for ReconnectConfig {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(2000),
            max_delay: Duration::from_secs(120),
            max_attempts: 0,
            give_up_after: Duration::from_secs(600),
            jitter: true,
        }
    }
}

/// 重连状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconnectState {
    /// 当前尝试次数。
    pub attempts: u32,
    /// 当前延迟。
    pub current_delay: Duration,
    /// 首次断开时间。
    pub disconnected_at: Option<Instant>,
    /// 是否已放弃。
    pub gave_up: bool,
    /// 下次重连时间。
    pub next_reconnect_at: Option<Instant>,
}

impl Default for ReconnectState {
    fn default() -> Self {
        Self {
            attempts: 0,
            current_delay: Duration::from_millis(2000),
            disconnected_at: None,
            gave_up: false,
            next_reconnect_at: None,
        }
    }
}

impl ReconnectState {
    /// 记录一次断开。
    pub fn on_disconnect(&mut self, config: &ReconnectConfig) {
        if self.disconnected_at.is_none() {
            self.disconnected_at = Some(Instant::now());
        }
        self.attempts += 1;

        // 检查是否超过最大尝试次数
        if config.max_attempts > 0 && self.attempts >= config.max_attempts {
            self.gave_up = true;
            return;
        }

        // 检查是否超过总时间限制
        if let Some(start) = self.disconnected_at
            && start.elapsed() >= config.give_up_after
        {
            self.gave_up = true;
            return;
        }

        // 计算下次重连时间（带抖动）
        let jitter_ms = if config.jitter {
            // 简单抖动：±25%
            let base = self.current_delay.as_millis() as u64;
            let quarter = base / 4;
            // 使用 attempts 作为伪随机种子
            let offset = (self.attempts as u64 * 31) % (quarter * 2 + 1);
            base.saturating_sub(quarter).saturating_add(offset)
        } else {
            self.current_delay.as_millis() as u64
        };

        self.next_reconnect_at = Some(Instant::now() + Duration::from_millis(jitter_ms));

        // 指数退避
        self.current_delay = (self.current_delay * 2).min(config.max_delay);
    }

    /// 是否应该重连。
    pub fn should_reconnect(&self) -> bool {
        !self.gave_up
    }

    /// 是否到了重连时间。
    pub fn is_ready(&self) -> bool {
        self.next_reconnect_at
            .map(|t| Instant::now() >= t)
            .unwrap_or(true)
    }

    /// 重置重连状态（连接成功后调用）。
    pub fn reset(&mut self) {
        self.attempts = 0;
        self.current_delay = Duration::from_millis(2000);
        self.disconnected_at = None;
        self.gave_up = false;
        self.next_reconnect_at = None;
    }

    /// 断开至今的时长。
    pub fn disconnected_duration(&self) -> Duration {
        self.disconnected_at
            .map(|t| t.elapsed())
            .unwrap_or(Duration::ZERO)
    }
}

/// 传输状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportState {
    /// 未连接。
    Closed,
    /// 正在连接。
    Connecting,
    /// 已连接。
    Connected,
    /// 正在重连。
    Reconnecting,
}

/// 传输能力来源。
///
/// 默认 `InMemoryTest` 只提供本地帧队列语义，不能代表真实 CCR 网络连接；
/// `RuntimeManaged` 表示连接生命周期由上层运行时/网络 adapter 托管，会话管理器
/// 可以把它作为已注入的真实传输边界使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportCapability {
    /// 本地内存队列，仅用于单元测试和纯状态机验证。
    InMemoryTest,
    /// 由运行时或外部网络 adapter 托管的传输边界。
    RuntimeManaged,
}

/// WebSocket-like 传输。
///
/// 该结构实现可测试的帧队列，不声明真实网络能力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSocketLikeTransport {
    /// 传输类型。
    pub kind: TransportKind,
    /// 传输状态。
    pub state: TransportState,
    /// 是否已连接（向后兼容）。
    pub connected: bool,
    /// 传输能力来源。
    pub capability: TransportCapability,
    frames: VecDeque<TransportFrame>,
    /// 重连配置。
    pub reconnect_config: ReconnectConfig,
    /// 重连状态。
    pub reconnect_state: ReconnectState,
    /// 最后收到的序列号（SSE 高水位线）。
    pub last_sequence_num: u64,
    /// 丢弃的批次计数。
    pub dropped_batch_count: u64,
}

impl Default for WebSocketLikeTransport {
    /// 创建默认传输。
    fn default() -> Self {
        Self {
            kind: TransportKind::WebSocket,
            state: TransportState::Closed,
            connected: false,
            capability: TransportCapability::InMemoryTest,
            frames: VecDeque::new(),
            reconnect_config: ReconnectConfig::default(),
            reconnect_state: ReconnectState::default(),
            last_sequence_num: 0,
            dropped_batch_count: 0,
        }
    }
}

impl WebSocketLikeTransport {
    /// 创建指定类型的传输。
    pub fn new(kind: TransportKind) -> Self {
        Self {
            kind,
            ..Default::default()
        }
    }

    /// 创建由运行时/网络 adapter 托管的传输边界。
    ///
    /// 该构造函数只声明传输已由外部真实运行时接管；它本身仍不打开 socket，也不发起
    /// 网络 IO。会话管理器据此允许非 mock 的连接状态机进入 connected。
    pub fn runtime_managed(kind: TransportKind) -> Self {
        Self {
            kind,
            capability: TransportCapability::RuntimeManaged,
            ..Default::default()
        }
    }

    /// 将现有传输标记为运行时托管，保留队列、重连配置和序列号状态。
    pub fn into_runtime_managed(mut self) -> Self {
        self.capability = TransportCapability::RuntimeManaged;
        self
    }

    /// 是否由运行时或真实网络 adapter 托管。
    pub fn is_runtime_managed(&self) -> bool {
        self.capability == TransportCapability::RuntimeManaged
    }

    /// 创建带重连配置的传输。
    pub fn with_reconnect_config(mut self, config: ReconnectConfig) -> Self {
        self.reconnect_config = config;
        self
    }

    /// 打开传输。
    ///
    /// 返回值表示连接状态已建立。
    pub fn open(&mut self) {
        self.connected = true;
        self.state = TransportState::Connected;
        self.reconnect_state.reset();
    }

    /// 关闭传输。
    ///
    /// 关闭后发送和接收会返回连接错误。
    pub fn close(&mut self) {
        self.connected = false;
        self.state = TransportState::Closed;
    }

    /// 模拟断开连接（用于测试重连逻辑）。
    ///
    /// 断开后重连状态被设置为立即可重连。
    pub fn simulate_disconnect(&mut self) {
        self.connected = false;
        self.state = TransportState::Reconnecting;
        self.reconnect_state
            .on_disconnect(&self.reconnect_config.clone());
        // 设置为立即可重连（测试用）
        self.reconnect_state.next_reconnect_at = None;
    }

    /// 尝试重连。
    ///
    /// 返回值表示是否重连成功。
    pub fn try_reconnect(&mut self) -> bool {
        if !self.reconnect_state.should_reconnect() {
            return false;
        }
        if !self.reconnect_state.is_ready() {
            return false;
        }
        // 模拟重连成功
        self.connected = true;
        self.state = TransportState::Connected;
        self.reconnect_state.reset();
        true
    }

    /// 发送一帧。
    ///
    /// `frame` 是传输帧；`cancelled` 和 `timeout` 控制取消与超时。
    pub fn send(
        &mut self,
        frame: TransportFrame,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<(), RemoteError> {
        if !self.connected {
            return Err(RemoteError::Disconnected);
        }
        if cancelled {
            return Err(RemoteError::Cancelled);
        }
        let started_at = Instant::now();
        if timeout.is_zero() || started_at.elapsed() > timeout {
            return Err(RemoteError::TimedOut);
        }
        self.frames.push_back(frame);
        Ok(())
    }

    /// 批量发送帧。
    pub fn send_batch(
        &mut self,
        frames: Vec<TransportFrame>,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<(), RemoteError> {
        for frame in frames {
            self.send(frame, cancelled, timeout)?;
        }
        Ok(())
    }

    /// 接收一帧。
    ///
    /// 返回值是队首帧；空队列返回输入错误，便于测试区分。
    pub fn receive(&mut self) -> Result<TransportFrame, RemoteError> {
        if !self.connected {
            return Err(RemoteError::Disconnected);
        }
        let frame = self.frames.pop_front().ok_or(RemoteError::InvalidInput {
            reason: t_with_params("remote.transportFrameQueueEmpty", &[]),
        })?;
        // 更新序列号高水位线
        if frame.sequence_num > self.last_sequence_num {
            self.last_sequence_num = frame.sequence_num;
        }
        Ok(frame)
    }

    /// 返回最后序列号（SSE 高水位线）。
    pub fn get_last_sequence_num(&self) -> u64 {
        self.last_sequence_num
    }

    /// 返回连接状态标签。
    pub fn get_state_label(&self) -> &'static str {
        match self.state {
            TransportState::Closed => "closed",
            TransportState::Connecting => "connecting",
            TransportState::Connected => "connected",
            TransportState::Reconnecting => "reconnecting",
        }
    }

    /// 是否已连接（兼容旧接口）。
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// 是否已关闭。
    pub fn is_closed(&self) -> bool {
        self.state == TransportState::Closed
    }
}

/// SSE 传输。
///
/// 实现 SSE 语义的传输，包括序列号跟踪和事件 ID。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SSETransport {
    /// 基础传输。
    pub inner: WebSocketLikeTransport,
    /// SSE 流 URL。
    pub stream_url: String,
    /// 会话 ID。
    pub session_id: String,
    /// 初始序列号（重连时使用）。
    pub initial_sequence_num: u64,
    seen_sequence_nums: HashSet<u64>,
}

impl SSETransport {
    /// 创建 SSE 传输。
    pub fn new(stream_url: impl Into<String>, session_id: impl Into<String>) -> Self {
        let stream_url = stream_url.into();
        let session_id = session_id.into();
        Self {
            inner: WebSocketLikeTransport::new(TransportKind::SSE),
            stream_url,
            session_id,
            initial_sequence_num: 0,
            seen_sequence_nums: HashSet::new(),
        }
    }

    /// 设置初始序列号（重连恢复用）。
    pub fn with_initial_sequence_num(mut self, seq: u64) -> Self {
        self.initial_sequence_num = seq;
        self.inner.last_sequence_num = seq;
        self
    }

    /// 设置重连配置。
    pub fn with_reconnect_config(mut self, config: ReconnectConfig) -> Self {
        self.inner.reconnect_config = config;
        self
    }

    /// 打开 SSE 连接。
    pub fn connect(&mut self) {
        self.inner.open();
    }

    /// 关闭 SSE 连接。
    pub fn close(&mut self) {
        self.inner.close();
    }

    /// 是否已连接。
    pub fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }

    /// 是否已关闭。
    pub fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }

    /// 发送帧。
    pub fn send(&mut self, frame: TransportFrame) -> Result<(), RemoteError> {
        self.inner.send(frame, false, Duration::from_secs(30))
    }

    /// 接收帧。
    pub fn receive(&mut self) -> Result<TransportFrame, RemoteError> {
        self.inner.receive()
    }

    /// 获取最后序列号。
    pub fn get_last_sequence_num(&self) -> u64 {
        self.inner.get_last_sequence_num()
    }

    /// 派生 SSE 写入端点。
    ///
    /// TS `convertSSEUrlToPostUrl` 会把
    /// `/v2/session_ingress/session/<id>/events/stream` 转为同源的 `/events`。
    pub fn post_url(&self) -> String {
        convert_sse_url_to_post_url(&self.stream_url)
    }

    /// 返回当前高水位线对应的恢复 URL。
    ///
    /// 当 `last_sequence_num > 0` 时追加/覆盖 `from_sequence_num`，用于服务端重放接续。
    pub fn resume_stream_url(&self) -> Result<String, RemoteError> {
        append_from_sequence_num(&self.stream_url, self.get_last_sequence_num())
    }

    /// 返回恢复连接时应携带的 SSE headers。
    ///
    /// TS 在高水位线大于 0 时设置 `Last-Event-ID`；这里保留基础 Accept header，便于真实
    /// 客户端接入时复用。
    pub fn resume_headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![("Accept".to_string(), "text/event-stream".to_string())];
        let last_sequence_num = self.get_last_sequence_num();
        if last_sequence_num > 0 {
            headers.push(("Last-Event-ID".to_string(), last_sequence_num.to_string()));
        }
        headers
    }

    /// 解析一段 SSE 文本，并把 `event: client_event` 解包成 ingress 传输帧。
    ///
    /// `buffer` 是当前累计文本；返回已转换帧和未完成的剩余文本。该函数不访问网络，便于
    /// 本地复刻 TS `readStream -> handleSSEFrame` 的业务语义。
    pub fn ingest_sse_buffer(
        &mut self,
        buffer: &str,
    ) -> Result<(Vec<TransportFrame>, String), RemoteError> {
        let parsed = parse_sse_frames(buffer);
        let mut frames = Vec::new();

        for frame in parsed.frames {
            if let Some(id) = &frame.id
                && let Ok(sequence_num) = id.parse::<u64>()
            {
                self.record_sse_sequence_num(sequence_num);
            }

            if frame.event.as_deref() != Some("client_event") {
                continue;
            }

            let Some(data) = frame.data.as_deref() else {
                continue;
            };
            let event: serde_json::Value =
                serde_json::from_str(data).map_err(|error| RemoteError::InvalidInput {
                    reason: t_with_params(
                        "remote.parseSseClientEventFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
            let Some(payload) = event.get("payload") else {
                continue;
            };
            if !payload.get("type").is_some_and(|value| value.is_string()) {
                continue;
            }

            let sequence_num = event
                .get("sequence_num")
                .and_then(|value| value.as_u64())
                .or_else(|| frame.id.as_deref().and_then(|id| id.parse::<u64>().ok()))
                .unwrap_or(0);
            self.record_sse_sequence_num(sequence_num);

            let mut transport_frame = TransportFrame::new("ingress", payload.to_string(), false)?
                .with_sequence_num(sequence_num);
            if let Some(event_id) = event
                .get("event_id")
                .and_then(|value| value.as_str())
                .or(frame.id.as_deref())
            {
                transport_frame = transport_frame.with_event_id(event_id);
            }
            frames.push(transport_frame);
        }

        Ok((frames, parsed.remaining))
    }

    fn record_sse_sequence_num(&mut self, sequence_num: u64) {
        if sequence_num == 0 {
            return;
        }
        self.seen_sequence_nums.insert(sequence_num);
        if self.seen_sequence_nums.len() > 1000 {
            let threshold = self.inner.last_sequence_num.saturating_sub(200);
            self.seen_sequence_nums.retain(|seen| *seen >= threshold);
        }
        if sequence_num > self.inner.last_sequence_num {
            self.inner.last_sequence_num = sequence_num;
        }
    }

    /// 获取连接状态标签。
    pub fn get_state_label(&self) -> &'static str {
        self.inner.get_state_label()
    }

    /// 模拟断开。
    pub fn simulate_disconnect(&mut self) {
        self.inner.simulate_disconnect();
    }

    /// 尝试重连。
    pub fn try_reconnect(&mut self) -> bool {
        self.inner.try_reconnect()
    }
}

/// 基于 HTTP 的真实 SSE transport adapter。
///
/// 该 adapter 负责真实网络 IO：GET 读取 SSE stream 文本，POST 写入 control/events
/// payload；解析和序列号恢复仍复用 `SSETransport`。它不在构造时建立长连接，调用方
/// 可以把 `runtime_transport()` 注入 `RemoteSessionManager`，再按自身事件循环调用
/// `fetch_once()` / `post_payload()`。
#[derive(Debug, Clone)]
pub struct SSEHttpTransportAdapter {
    sse: SSETransport,
    client: Client,
    client_ready: bool,
    headers: HeaderMap,
    network_guard: Option<NetworkGuard>,
    request_timeout: Duration,
}

impl SSEHttpTransportAdapter {
    /// 创建真实 HTTP SSE adapter。
    pub fn new(stream_url: impl Into<String>, session_id: impl Into<String>) -> Self {
        let stream_url = stream_url.into();
        let (client, client_ready) =
            match build_sse_http_client(&stream_url, DEFAULT_SSE_HTTP_TIMEOUT) {
                Ok(client) => (client, true),
                Err(_) => (Client::new(), false),
            };
        Self {
            sse: SSETransport::new(stream_url, session_id),
            client,
            client_ready,
            headers: HeaderMap::new(),
            network_guard: None,
            request_timeout: DEFAULT_SSE_HTTP_TIMEOUT,
        }
    }

    /// 注入 SSE GET/POST 使用的统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    /// Override the hard timeout for each blocking SSE GET or events POST.
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        if timeout.is_zero() {
            self.client_ready = false;
            return self;
        }
        match build_sse_http_client(&self.sse.stream_url, timeout) {
            Ok(client) => {
                self.client = client;
                self.client_ready = true;
                self.request_timeout = timeout;
            }
            Err(_) => self.client_ready = false,
        }
        self
    }

    /// 更新后续 GET/POST 的硬超时，同时保留认证 header、序号和网络门控。
    pub fn set_request_timeout(&mut self, timeout: Duration) -> Result<(), RemoteError> {
        if timeout.is_zero() {
            return Err(RemoteError::TimedOut);
        }
        self.client = build_sse_http_client(&self.sse.stream_url, timeout).map_err(|error| {
            RemoteError::ConnectionFailed {
                reason: t_with_params(
                    "remote.contextFailed",
                    &[
                        ("context", "创建 SSE HTTP client"),
                        ("error", &error.to_string()),
                    ],
                ),
            }
        })?;
        self.client_ready = true;
        self.request_timeout = timeout;
        Ok(())
    }

    /// 当前单次 HTTP 请求硬超时。
    pub fn request_timeout(&self) -> Duration {
        self.request_timeout
    }

    /// 设置 bearer token。
    pub fn with_bearer_token(mut self, token: &str) -> Result<Self, RemoteError> {
        let value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
            RemoteError::InvalidInput {
                reason: t_with_params("remote.sseBearerTokenCannotConvertToHttpHeader", &[]),
            }
        })?;
        self.headers.insert(AUTHORIZATION, value);
        Ok(self)
    }

    /// 添加自定义 header。
    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self, RemoteError> {
        let name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|error| RemoteError::InvalidInput {
                reason: t_with_params(
                    "remote.sseHeaderNameInvalid",
                    &[("error", &error.to_string())],
                ),
            })?;
        let value = HeaderValue::from_str(value).map_err(|error| RemoteError::InvalidInput {
            reason: t_with_params(
                "remote.sseHeaderValueInvalid",
                &[("error", &error.to_string())],
            ),
        })?;
        self.headers.insert(name, value);
        Ok(self)
    }

    /// 返回可注入 RemoteSessionManager 的 runtime-managed 传输边界。
    pub fn runtime_transport(&self) -> WebSocketLikeTransport {
        self.sse
            .inner
            .clone()
            .into_runtime_managed()
            .with_reconnect_config(self.sse.inner.reconnect_config.clone())
    }

    /// 当前 resume stream URL。
    pub fn resume_stream_url(&self) -> Result<String, RemoteError> {
        self.sse.resume_stream_url()
    }

    /// 当前 POST events URL。
    pub fn post_url(&self) -> String {
        self.sse.post_url()
    }

    /// 当前 SSE 高水位线。
    pub fn last_sequence_num(&self) -> u64 {
        self.sse.get_last_sequence_num()
    }

    /// 执行一次真实 SSE GET，并把响应体中的完整 client_event 转成传输帧。
    ///
    /// 这是 blocking 版本的一次性拉取入口；长连接循环由上层 runtime 控制。HTTP
    /// 非成功状态会映射为远程错误，不会被当作空帧成功。
    pub fn fetch_once(&mut self) -> Result<Vec<TransportFrame>, RemoteError> {
        if !self.client_ready {
            return Err(RemoteError::ConnectionFailed {
                reason: t_with_params("remote.createSseHttpClientFailed", &[]),
            });
        }
        let url = self.sse.resume_stream_url()?;
        network_guard::check_url(self.network_guard.as_ref(), &url, "读取 SSE stream")?;
        let mut headers = self.headers.clone();
        for (name, value) in self.sse.resume_headers() {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                RemoteError::InvalidInput {
                    reason: t_with_params(
                        "remote.sseResumeHeaderNameInvalid",
                        &[("error", &error.to_string())],
                    ),
                }
            })?;
            let value =
                HeaderValue::from_str(&value).map_err(|error| RemoteError::InvalidInput {
                    reason: t_with_params(
                        "remote.sseResumeHeaderValueInvalid",
                        &[("error", &error.to_string())],
                    ),
                })?;
            headers.insert(name, value);
        }
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));

        let response = self
            .client
            .get(&url)
            .headers(headers)
            .send()
            .map_err(|error| map_transport_request_error("读取 SSE stream", error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(map_http_status_error(
                status.as_u16(),
                "SSE stream",
                &self.sse.session_id,
            ));
        }
        let text = response
            .text()
            .map_err(|error| RemoteError::ConnectionFailed {
                reason: t_with_params(
                    "remote.readSseStreamBodyFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        let (frames, remaining) = self.sse.ingest_sse_buffer(&text)?;
        if !remaining.trim().is_empty() {
            return Err(RemoteError::ConnectionFailed {
                reason: t_with_params("remote.sseStreamBodyIncompleteFrame", &[]),
            });
        }
        Ok(frames)
    }

    /// 通过真实 HTTP POST 发送 payload。
    pub fn post_payload(&self, payload: &str) -> Result<(), RemoteError> {
        if !self.client_ready {
            return Err(RemoteError::ConnectionFailed {
                reason: t_with_params("remote.createSseHttpClientFailed", &[]),
            });
        }
        let post_url = self.sse.post_url();
        network_guard::check_url(self.network_guard.as_ref(), &post_url, "发送 SSE events")?;
        let mut headers = self.headers.clone();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let response = self
            .client
            .post(post_url)
            .headers(headers)
            .body(payload.to_string())
            .send()
            .map_err(|error| map_transport_request_error("发送 SSE events payload", error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(map_http_status_error(
                status.as_u16(),
                "SSE events POST",
                &self.sse.session_id,
            ));
        }
        Ok(())
    }
}

fn build_sse_http_client(stream_url: &str, timeout: Duration) -> Result<Client, reqwest::Error> {
    let mut builder = Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback_url(stream_url) {
        builder = builder.no_proxy();
    }
    builder.build()
}

fn map_transport_request_error(context: &str, error: reqwest::Error) -> RemoteError {
    if error.is_timeout() {
        RemoteError::TimedOut
    } else {
        RemoteError::ConnectionFailed {
            reason: t_with_params(
                "remote.contextFailed",
                &[("context", context), ("error", &error.to_string())],
            ),
        }
    }
}

fn is_loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

fn map_http_status_error(status: u16, context: &str, session_id: &str) -> RemoteError {
    match status {
        401 => RemoteError::AuthFailed {
            reason: t_with_params("remote.contextReturned401", &[("context", context)]),
        },
        403 => RemoteError::PermissionDenied,
        404 => RemoteError::SessionNotFound {
            session_id: session_id.to_string(),
        },
        _ => RemoteError::ServerError {
            status,
            message: t_with_params(
                "remote.contextReturnedHttpStatus",
                &[("context", context), ("status", &status.to_string())],
            ),
        },
    }
}

/// 增量解析 SSE 帧。
///
/// 对齐 TS `parseSSEFrames`：帧以空行分隔，`data:` 多行合并，冒号后的单个空格被剥离，
/// 未完成帧保留在 `remaining`。
pub fn parse_sse_frames(buffer: &str) -> ParsedSSEFrames {
    let mut frames = Vec::new();
    let mut pos = 0usize;

    while let Some((idx, delimiter_len)) = find_sse_frame_delimiter(buffer, pos) {
        let raw_frame = &buffer[pos..idx];
        pos = idx + delimiter_len;

        if raw_frame.trim().is_empty() {
            continue;
        }

        let mut frame = SSEFrame::default();
        for line in raw_frame.lines() {
            if line.starts_with(':') {
                frame.is_comment = true;
                continue;
            }

            let Some(colon_idx) = line.find(':') else {
                continue;
            };
            let field = &line[..colon_idx];
            let value = if line.as_bytes().get(colon_idx + 1) == Some(&b' ') {
                &line[colon_idx + 2..]
            } else {
                &line[colon_idx + 1..]
            };

            match field {
                "event" => frame.event = Some(value.to_string()),
                "id" => frame.id = Some(value.to_string()),
                "data" => {
                    frame.data = Some(match frame.data.take() {
                        Some(existing) => format!("{existing}\n{value}"),
                        None => value.to_string(),
                    });
                }
                _ => {}
            }
        }

        if frame.data.is_some() || frame.is_comment {
            frames.push(frame);
        }
    }

    ParsedSSEFrames {
        frames,
        remaining: buffer[pos..].to_string(),
    }
}

/// 将 SSE stream URL 转为 HTTP POST events URL。
pub fn convert_sse_url_to_post_url(sse_url: &str) -> String {
    if let Ok(mut url) = reqwest::Url::parse(sse_url) {
        let mut path = url.path().to_string();
        if path.ends_with("/stream") {
            path.truncate(path.len() - "/stream".len());
            url.set_path(&path);
        }
        url.set_query(None);
        url.to_string()
    } else {
        sse_url
            .strip_suffix("/stream")
            .unwrap_or(sse_url)
            .to_string()
    }
}

fn find_sse_frame_delimiter(buffer: &str, start: usize) -> Option<(usize, usize)> {
    let bytes = buffer.as_bytes();
    let mut idx = start;
    while idx < bytes.len() {
        match bytes[idx] {
            b'\n' => {
                if bytes.get(idx + 1) == Some(&b'\n') {
                    return Some((idx, 2));
                }
            }
            b'\r' => {
                if bytes.get(idx + 1) == Some(&b'\n')
                    && bytes.get(idx + 2) == Some(&b'\r')
                    && bytes.get(idx + 3) == Some(&b'\n')
                {
                    return Some((idx, 4));
                }
                if bytes.get(idx + 1) == Some(&b'\r') {
                    return Some((idx, 2));
                }
            }
            _ => {}
        }
        idx += 1;
    }
    None
}

fn append_from_sequence_num(url: &str, sequence_num: u64) -> Result<String, RemoteError> {
    if sequence_num == 0 {
        return Ok(url.to_string());
    }
    let mut parsed = reqwest::Url::parse(url).map_err(|error| RemoteError::InvalidInput {
        reason: t_with_params(
            "remote.sseStreamUrlInvalid",
            &[("error", &error.to_string())],
        ),
    })?;
    let existing_pairs = parsed
        .query_pairs()
        .filter(|(key, _)| key != "from_sequence_num")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    parsed.set_query(None);
    {
        let mut query = parsed.query_pairs_mut();
        for (key, value) in existing_pairs {
            query.append_pair(&key, &value);
        }
        query.append_pair("from_sequence_num", &sequence_num.to_string());
    }
    Ok(parsed.to_string())
}

/// 脱敏文本。
///
/// `text` 是日志文本；返回值遮盖常见 token、key、secret 字段值。
pub fn redacted_text(text: &str) -> String {
    let mut output = Vec::new();
    for part in text.split_whitespace() {
        let lower = part.to_ascii_lowercase();
        if lower.contains("token=") || lower.contains("key=") || lower.contains("secret=") {
            let name = part.split('=').next().unwrap_or("secret");
            output.push(format!("{name}=<redacted>"));
        } else {
            output.push(part.to_string());
        }
    }
    output.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_sandbox::{NetworkGuard, NetworkPermission};
    use wiremock::matchers::{body_string, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn sse_http_adapter_network_guard_denies_get_and_post_before_request() {
        let mut adapter =
            SSEHttpTransportAdapter::new("https://blocked.example/events/stream", "sess-1")
                .with_network_guard(
                    NetworkGuard::new(NetworkPermission::DenyAll).with_enforcement(true),
                );
        assert!(matches!(
            adapter.fetch_once(),
            Err(RemoteError::NetworkDenied { ref domain }) if domain == "blocked.example"
        ));
        assert!(matches!(
            adapter.post_payload("{}"),
            Err(RemoteError::NetworkDenied { ref domain }) if domain == "blocked.example"
        ));
    }

    #[test]
    fn transport_frame_new_validates_channel() {
        assert!(TransportFrame::new("", "payload", false).is_err());
        assert!(TransportFrame::new("  ", "payload", false).is_err());
        assert!(TransportFrame::new("ch", "payload", false).is_ok());
    }

    #[test]
    fn transport_frame_redacts_secrets() {
        let frame = TransportFrame::new("ch", "token=abc key=xyz hello", true).unwrap();
        assert!(frame.payload.contains("token=<redacted>"));
        assert!(frame.payload.contains("key=<redacted>"));
        assert!(frame.payload.contains("hello"));
    }

    #[test]
    fn transport_frame_with_event_id() {
        let frame = TransportFrame::new("ch", "data", false)
            .unwrap()
            .with_event_id("evt-123")
            .with_sequence_num(42);
        assert_eq!(frame.event_id, Some("evt-123".to_string()));
        assert_eq!(frame.sequence_num, 42);
    }

    #[test]
    fn websocket_transport_send_receive() {
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        let frame = TransportFrame::new("ch", "hello", false).unwrap();
        transport
            .send(frame.clone(), false, Duration::from_secs(1))
            .unwrap();
        let received = transport.receive().unwrap();
        assert_eq!(received.payload, "hello");
    }

    #[test]
    fn websocket_transport_disconnected_send() {
        let mut transport = WebSocketLikeTransport::default();
        let frame = TransportFrame::new("ch", "hello", false).unwrap();
        assert!(matches!(
            transport.send(frame, false, Duration::from_secs(1)),
            Err(RemoteError::Disconnected)
        ));
    }

    #[test]
    fn websocket_transport_empty_receive() {
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        assert!(matches!(
            transport.receive(),
            Err(RemoteError::InvalidInput { .. })
        ));
    }

    #[test]
    fn websocket_transport_state_label() {
        let mut transport = WebSocketLikeTransport::default();
        assert_eq!(transport.get_state_label(), "closed");
        transport.open();
        assert_eq!(transport.get_state_label(), "connected");
    }

    #[test]
    fn websocket_transport_runtime_managed_capability_is_explicit() {
        let transport = WebSocketLikeTransport::runtime_managed(TransportKind::WebSocket);

        assert!(transport.is_runtime_managed());
        assert_eq!(transport.kind, TransportKind::WebSocket);
        assert_eq!(transport.state, TransportState::Closed);
        assert!(!transport.is_connected());
    }

    #[test]
    fn websocket_transport_into_runtime_managed_preserves_state() {
        let mut transport = WebSocketLikeTransport::new(TransportKind::SSE).with_reconnect_config(
            ReconnectConfig {
                max_attempts: 7,
                ..Default::default()
            },
        );
        transport.last_sequence_num = 42;

        let transport = transport.into_runtime_managed();

        assert!(transport.is_runtime_managed());
        assert_eq!(transport.kind, TransportKind::SSE);
        assert_eq!(transport.reconnect_config.max_attempts, 7);
        assert_eq!(transport.last_sequence_num, 42);
    }

    #[test]
    fn websocket_transport_batch_send() {
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        let frames = vec![
            TransportFrame::new("ch", "a", false).unwrap(),
            TransportFrame::new("ch", "b", false).unwrap(),
        ];
        transport
            .send_batch(frames, false, Duration::from_secs(1))
            .unwrap();
        assert_eq!(transport.receive().unwrap().payload, "a");
        assert_eq!(transport.receive().unwrap().payload, "b");
    }

    #[test]
    fn websocket_transport_sequence_num_tracking() {
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        let f1 = TransportFrame::new("ch", "a", false)
            .unwrap()
            .with_sequence_num(5);
        let f2 = TransportFrame::new("ch", "b", false)
            .unwrap()
            .with_sequence_num(10);
        transport.send(f1, false, Duration::from_secs(1)).unwrap();
        transport.send(f2, false, Duration::from_secs(1)).unwrap();
        assert_eq!(transport.get_last_sequence_num(), 0);
        transport.receive().unwrap();
        assert_eq!(transport.get_last_sequence_num(), 5);
        transport.receive().unwrap();
        assert_eq!(transport.get_last_sequence_num(), 10);
    }

    #[test]
    fn reconnect_state_default() {
        let state = ReconnectState::default();
        assert_eq!(state.attempts, 0);
        assert!(!state.gave_up);
        assert!(state.should_reconnect());
    }

    #[test]
    fn reconnect_state_max_attempts() {
        let config = ReconnectConfig {
            max_attempts: 3,
            ..Default::default()
        };
        let mut state = ReconnectState::default();
        state.on_disconnect(&config);
        assert!(state.should_reconnect());
        state.on_disconnect(&config);
        assert!(state.should_reconnect());
        state.on_disconnect(&config);
        assert!(!state.should_reconnect());
        assert!(state.gave_up);
    }

    #[test]
    fn reconnect_state_give_up_after() {
        let config = ReconnectConfig {
            give_up_after: Duration::from_millis(1),
            ..Default::default()
        };
        let mut state = ReconnectState {
            disconnected_at: Some(Instant::now() - Duration::from_millis(100)),
            ..Default::default()
        };
        state.on_disconnect(&config);
        assert!(!state.should_reconnect());
    }

    #[test]
    fn reconnect_state_reset() {
        let config = ReconnectConfig::default();
        let mut state = ReconnectState::default();
        state.on_disconnect(&config);
        assert!(state.attempts > 0);
        state.reset();
        assert_eq!(state.attempts, 0);
        assert!(!state.gave_up);
    }

    #[test]
    fn transport_reconnect_flow() {
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        assert!(transport.is_connected());

        // 模拟断开
        transport.simulate_disconnect();
        assert!(!transport.is_connected());
        assert_eq!(transport.get_state_label(), "reconnecting");

        // 尝试重连
        let reconnected = transport.try_reconnect();
        assert!(reconnected);
        assert!(transport.is_connected());
        assert_eq!(transport.get_state_label(), "connected");
    }

    #[test]
    fn sse_transport_basic() {
        let mut sse = SSETransport::new("https://example.com/events", "sess-1");
        assert!(!sse.is_connected());
        sse.connect();
        assert!(sse.is_connected());

        let frame = TransportFrame::new("ch", "data", false).unwrap();
        sse.send(frame).unwrap();
        let received = sse.receive().unwrap();
        assert_eq!(received.payload, "data");
    }

    #[test]
    fn sse_transport_sequence_resume() {
        let sse = SSETransport::new("https://example.com/events", "sess-1")
            .with_initial_sequence_num(100);
        assert_eq!(sse.get_last_sequence_num(), 100);
    }

    #[test]
    fn parse_sse_frames_matches_ts_parser_shape() {
        let parsed = parse_sse_frames(
            ":keepalive\n\n\
             event: client_event\n\
             id: 42\n\
             data: {\"a\":1}\n\
             data: {\"b\":2}\n\n\
             event: client_event\n\
             data: incomplete",
        );

        assert_eq!(parsed.frames.len(), 2);
        assert!(parsed.frames[0].is_comment);
        assert_eq!(parsed.frames[1].event.as_deref(), Some("client_event"));
        assert_eq!(parsed.frames[1].id.as_deref(), Some("42"));
        assert_eq!(
            parsed.frames[1].data.as_deref(),
            Some("{\"a\":1}\n{\"b\":2}")
        );
        assert_eq!(
            parsed.remaining,
            "event: client_event\ndata: incomplete".to_string()
        );
    }

    #[test]
    fn parse_sse_frames_accepts_crlf_delimiters() {
        let parsed = parse_sse_frames(
            ":keepalive\r\n\r\n\
             event: client_event\r\n\
             id: 43\r\n\
             data: {\"ok\":true}\r\n\r\n\
             event: client_event\r\n\
             data: partial",
        );

        assert_eq!(parsed.frames.len(), 2);
        assert!(parsed.frames[0].is_comment);
        assert_eq!(parsed.frames[1].event.as_deref(), Some("client_event"));
        assert_eq!(parsed.frames[1].id.as_deref(), Some("43"));
        assert_eq!(parsed.frames[1].data.as_deref(), Some("{\"ok\":true}"));
        assert_eq!(
            parsed.remaining,
            "event: client_event\r\ndata: partial".to_string()
        );
    }

    #[test]
    fn sse_transport_derives_post_url_from_stream_url() {
        let sse = SSETransport::new(
            "https://api.example.com/v2/session_ingress/session/sess-1/events/stream?x=1",
            "sess-1",
        );

        assert_eq!(
            sse.post_url(),
            "https://api.example.com/v2/session_ingress/session/sess-1/events"
        );
        assert_eq!(
            convert_sse_url_to_post_url("https://api.example.com/events"),
            "https://api.example.com/events"
        );
    }

    #[test]
    fn sse_transport_builds_resume_url_and_headers() {
        let sse = SSETransport::new(
            "https://api.example.com/events/stream?from_sequence_num=1&filter=all",
            "sess-1",
        )
        .with_initial_sequence_num(100);

        assert_eq!(
            sse.resume_stream_url().unwrap(),
            "https://api.example.com/events/stream?filter=all&from_sequence_num=100"
        );
        assert_eq!(
            sse.resume_headers(),
            vec![
                ("Accept".to_string(), "text/event-stream".to_string()),
                ("Last-Event-ID".to_string(), "100".to_string())
            ]
        );
    }

    #[test]
    fn sse_transport_ingests_client_event_payload_and_tracks_sequence() {
        let mut sse = SSETransport::new("https://api.example.com/events/stream", "sess-1")
            .with_initial_sequence_num(40);
        let event = serde_json::json!({
            "event_id": "evt-42",
            "sequence_num": 42,
            "event_type": "stdout",
            "source": "worker",
            "payload": {
                "type": "assistant",
                "uuid": "u1",
                "message": {"content": []}
            },
            "created_at": "2026-06-04T00:00:00Z"
        });
        let buffer = format!("event: client_event\nid: 42\ndata: {event}\n\n");

        let (frames, remaining) = sse.ingest_sse_buffer(&buffer).unwrap();

        assert!(remaining.is_empty());
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].channel, "ingress");
        assert_eq!(frames[0].event_id.as_deref(), Some("evt-42"));
        assert_eq!(frames[0].sequence_num, 42);
        let payload: serde_json::Value = serde_json::from_str(&frames[0].payload).unwrap();
        assert_eq!(payload["type"], "assistant");
        assert_eq!(payload["uuid"], "u1");
        assert_eq!(sse.get_last_sequence_num(), 42);
        assert_eq!(
            sse.resume_stream_url().unwrap(),
            "https://api.example.com/events/stream?from_sequence_num=42"
        );
    }

    #[test]
    fn sse_transport_ignores_non_client_events_and_payloads_without_type() {
        let mut sse = SSETransport::new("https://api.example.com/events/stream", "sess-1");
        let without_type = serde_json::json!({
            "event_id": "evt-7",
            "sequence_num": 7,
            "payload": {"message": "no type"}
        });
        let buffer = format!(
            "event: session_update\nid: 5\ndata: {{}}\n\n\
             event: client_event\nid: 7\ndata: {without_type}\n\n"
        );

        let (frames, remaining) = sse.ingest_sse_buffer(&buffer).unwrap();

        assert!(frames.is_empty());
        assert!(remaining.is_empty());
        assert_eq!(sse.get_last_sequence_num(), 7);
    }

    #[test]
    fn sse_transport_reconnect() {
        let mut sse = SSETransport::new("https://example.com/events", "sess-1");
        sse.connect();
        sse.simulate_disconnect();
        assert!(!sse.is_connected());
        assert!(sse.try_reconnect());
        assert!(sse.is_connected());
    }

    #[tokio::test]
    async fn sse_http_adapter_fetches_real_stream_and_tracks_resume() {
        let server = MockServer::start().await;
        let event = serde_json::json!({
            "event_id": "evt-42",
            "sequence_num": 42,
            "event_type": "stdout",
            "payload": {
                "type": "user",
                "uuid": "u1",
                "message": {"content": "hello"}
            }
        });
        let body = format!("event: client_event\nid: 42\ndata: {event}\n\n");
        Mock::given(method("GET"))
            .and(path("/events/stream"))
            .and(header("accept", "text/event-stream"))
            .and(header("authorization", "Bearer token-1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .expect(1)
            .mount(&server)
            .await;

        let stream_url = format!("{}/events/stream", server.uri());
        let result = tokio::task::spawn_blocking(move || {
            let mut adapter =
                SSEHttpTransportAdapter::new(stream_url, "sess-1").with_bearer_token("token-1")?;
            let frames = adapter.fetch_once()?;
            Ok::<_, RemoteError>((
                frames,
                adapter.last_sequence_num(),
                adapter.resume_stream_url()?,
            ))
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(result.0.len(), 1);
        assert_eq!(result.0[0].channel, "ingress");
        assert_eq!(result.0[0].event_id.as_deref(), Some("evt-42"));
        assert_eq!(result.0[0].sequence_num, 42);
        assert!(result.0[0].payload.contains("\"type\":\"user\""));
        assert_eq!(result.1, 42);
        assert!(result.2.contains("from_sequence_num=42"));
    }

    #[tokio::test]
    async fn sse_http_adapter_uses_resume_headers_and_query() {
        let server = MockServer::start().await;
        let event = serde_json::json!({
            "event_id": "evt-101",
            "sequence_num": 101,
            "payload": {
                "type": "assistant",
                "uuid": "u2",
                "message": {"content": []}
            }
        });
        let body = format!("event: client_event\nid: 101\ndata: {event}\n\n");
        Mock::given(method("GET"))
            .and(path("/events/stream"))
            .and(query_param("filter", "all"))
            .and(query_param("from_sequence_num", "100"))
            .and(header("last-event-id", "100"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .expect(1)
            .mount(&server)
            .await;

        let stream_url = format!("{}/events/stream?filter=all", server.uri());
        let result = tokio::task::spawn_blocking(move || {
            let mut adapter = SSEHttpTransportAdapter::new(stream_url, "sess-1");
            adapter.sse = adapter.sse.with_initial_sequence_num(100);
            let frames = adapter.fetch_once()?;
            Ok::<_, RemoteError>((frames.len(), adapter.last_sequence_num()))
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(result, (1, 101));
    }

    #[tokio::test]
    async fn sse_http_adapter_posts_events_payload() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/events"))
            .and(header("content-type", "application/json"))
            .and(body_string(r#"{"type":"control_response"}"#))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let stream_url = format!("{}/events/stream?from_sequence_num=1", server.uri());
        tokio::task::spawn_blocking(move || {
            SSEHttpTransportAdapter::new(stream_url, "sess-1")
                .post_payload(r#"{"type":"control_response"}"#)
        })
        .await
        .unwrap()
        .unwrap();
    }

    #[test]
    fn sse_http_adapter_runtime_transport_is_runtime_managed() {
        let adapter =
            SSEHttpTransportAdapter::new("https://api.example.com/events/stream", "sess-1");
        let transport = adapter.runtime_transport();

        assert!(transport.is_runtime_managed());
        assert_eq!(transport.kind, TransportKind::SSE);
        assert!(!transport.is_connected());
    }

    #[test]
    fn redacted_text_basic() {
        assert_eq!(redacted_text("hello world"), "hello world");
        assert_eq!(redacted_text("token=abc123 data"), "token=<redacted> data");
        assert_eq!(
            redacted_text("key=secret key=val"),
            "key=<redacted> key=<redacted>"
        );
    }

    #[test]
    fn transport_cancelled_send() {
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        let frame = TransportFrame::new("ch", "data", false).unwrap();
        assert!(matches!(
            transport.send(frame, true, Duration::from_secs(1)),
            Err(RemoteError::Cancelled)
        ));
    }

    #[test]
    fn transport_sse_variant() {
        let transport = WebSocketLikeTransport::new(TransportKind::SSE);
        assert_eq!(transport.kind, TransportKind::SSE);
    }
}
