//! 远程会话管理器。
//!
//! 管理远程 CCR 会话的连接、消息处理、权限请求/响应流程和重连。

use crate::RemoteError;
use crate::message_adapter::{
    SDKControlRequest, SDKControlRequestSubtype, SDKControlResponse, SDKMessage,
};
use crate::message_routing::{IngressRouter, IngressRouterConfig, RoutingAction, RoutingResult};
use crate::permission_bridge::{PermissionRequestDetail, RemotePermissionBridge};
use crate::transport::{ReconnectConfig, TransportFrame, TransportKind, WebSocketLikeTransport};
use poem_i18n::t_with_params;
use std::time::Duration;

const SESSION_NOT_FOUND_CLOSE_CODE: u16 = 4001;
const MAX_SESSION_NOT_FOUND_RETRIES: u32 = 3;
const PERMANENT_CLOSE_CODES: &[u16] = &[4003];

/// 会话状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// 未连接。
    Disconnected,
    /// 正在连接。
    Connecting,
    /// 已连接。
    Connected,
    /// 正在重连。
    Reconnecting,
    /// 连接失败。
    Failed,
}

/// 会话事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// 收到用户消息。
    UserMessage(SDKMessage),
    /// 收到助手消息。
    AssistantMessage(SDKMessage),
    /// 收到系统消息。
    SystemMessage(SDKMessage),
    /// 收到流事件。
    StreamEvent(SDKMessage),
    /// 权限请求。
    PermissionRequest(PermissionRequestDetail),
    /// 权限已取消。
    PermissionCancelled {
        /// 请求 ID。
        request_id: String,
        /// 工具使用 ID。
        tool_use_id: Option<String>,
    },
    /// 连接已建立。
    Connected,
    /// 连接已断开。
    Disconnected,
    /// 正在重连。
    Reconnecting,
    /// 连接失败。
    Failed(String),
}

/// 远程会话配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSessionConfig {
    /// 会话 ID。
    pub session_id: String,
    /// API 基础 URL。
    pub api_base_url: String,
    /// 组织 UUID。
    pub org_uuid: String,
    /// 是否为查看者模式（不发送中断）。
    pub viewer_only: bool,
    /// 重连配置。
    pub reconnect_config: ReconnectConfig,
}

impl Default for RemoteSessionConfig {
    /// 创建远程会话默认配置。
    ///
    /// 旧 TS `SessionsWebSocket` 对普通 transient close 使用 `MAX_RECONNECT_ATTEMPTS = 5`。
    /// 底层 `ReconnectConfig` 仍保留无限重连默认值，供 bridge poll/SSE 抽象自行覆盖；远程
    /// 会话 WebSocket 默认必须显式收敛到旧版上限。
    fn default() -> Self {
        Self {
            session_id: String::new(),
            api_base_url: String::new(),
            org_uuid: String::new(),
            viewer_only: false,
            reconnect_config: ReconnectConfig {
                max_attempts: 5,
                ..Default::default()
            },
        }
    }
}

/// 远程会话管理器。
///
/// 协调 WebSocket/SSE 连接、消息路由、权限请求/响应流程和重连。
pub struct RemoteSessionManager {
    /// 配置。
    pub config: RemoteSessionConfig,
    /// 会话状态。
    pub state: SessionState,
    /// 入站路由器。
    router: IngressRouter,
    /// 权限桥接器。
    permission_bridge: RemotePermissionBridge,
    /// 待发送的控制响应队列。
    pending_responses: Vec<String>,
    /// 事件队列（供外部轮询）。
    event_queue: Vec<SessionEvent>,
    /// 连接尝试次数。
    connect_attempts: u32,
    /// 4001 session-not-found 专用重试次数。
    session_not_found_retries: u32,
    /// 是否启用测试用模拟连接。
    mock_mode: bool,
    /// 会话使用的传输抽象。
    ///
    /// 该传输负责保存连接状态、出站帧和入站帧高水位线。真实网络客户端可在后续
    /// 替换或包装该抽象，但会话管理层必须先通过它执行可验证的连接和消息语义。
    transport: WebSocketLikeTransport,
}

impl RemoteSessionManager {
    /// 创建会话管理器。
    pub fn new(config: RemoteSessionConfig) -> Self {
        let reconnect_config = config.reconnect_config.clone();
        let router_config = IngressRouterConfig {
            session_id: config.session_id.clone(),
            outbound_only: false,
            uuid_set_limit: 1000,
        };
        Self {
            config,
            state: SessionState::Disconnected,
            router: IngressRouter::new(router_config),
            permission_bridge: RemotePermissionBridge::new(),
            pending_responses: Vec::new(),
            event_queue: Vec::new(),
            connect_attempts: 0,
            session_not_found_retries: 0,
            mock_mode: false,
            transport: WebSocketLikeTransport::new(TransportKind::SSE)
                .with_reconnect_config(reconnect_config),
        }
    }

    /// 使用指定传输创建会话管理器。
    ///
    /// `config` 是会话配置；`transport` 是调用方注入的传输实现。函数不打开网络或修改
    /// 外部状态，只把传输挂到会话状态机，便于测试和未来接入真实 SSE/WebSocket 客户端。
    /// 普通 `with_transport` 不改变传输能力；若要接入运行时托管的真实传输边界，应使用
    /// `with_runtime_transport` 或传入 `WebSocketLikeTransport::runtime_managed(...)`。
    pub fn with_transport(
        config: RemoteSessionConfig,
        mut transport: WebSocketLikeTransport,
    ) -> Self {
        transport.reconnect_config = config.reconnect_config.clone();
        let mut manager = Self::new(config);
        manager.transport = transport;
        manager
    }

    /// 使用运行时托管的真实传输边界创建会话管理器。
    ///
    /// 该入口用于架构层把 Sessions WebSocket/SSE 网络 adapter 注入 Rust 会话状态机。
    /// 它不会伪造网络 IO；只要求调用方显式传入 runtime-managed transport，默认内存队列
    /// 仍会 fail-closed。
    pub fn with_runtime_transport(
        config: RemoteSessionConfig,
        transport: WebSocketLikeTransport,
    ) -> Self {
        Self::with_transport(config, transport.into_runtime_managed())
    }

    /// 创建测试用模拟远程会话管理器。
    #[cfg(test)]
    pub fn new_mock(config: RemoteSessionConfig) -> Self {
        Self::new_in_memory_fixture(config)
    }

    /// 创建显式启用的本地验证 fixture。
    ///
    /// 仅供 `xtask` 等迁移验证程序使用；产品 crate 不启用 `fixtures` feature，因此
    /// 生产运行时无法把内存状态机误当成真实远程连接。
    #[cfg(feature = "fixtures")]
    pub fn new_fixture(config: RemoteSessionConfig) -> Self {
        Self::new_in_memory_fixture(config)
    }

    #[cfg(any(test, feature = "fixtures"))]
    fn new_in_memory_fixture(config: RemoteSessionConfig) -> Self {
        let mut manager = Self::new(config);
        manager.mock_mode = true;
        manager
    }

    /// 获取当前会话状态。
    pub fn state(&self) -> SessionState {
        self.state
    }

    /// 是否已连接。
    pub fn is_connected(&self) -> bool {
        self.state == SessionState::Connected && self.transport.is_connected()
    }

    /// 连接到远程会话。
    ///
    /// 真实网络传输由 [`crate::session_runtime::RemoteSessionRuntime`] 注入；裸管理器
    /// 必须 fail-closed，避免把内存队列 transport 误报为已连接到 CCR。只有
    /// `new_mock()` 创建的测试管理器，或显式注入 runtime-managed transport 的管理器
    /// 可以打开连接状态机。
    pub fn connect(&mut self) -> Result<(), RemoteError> {
        if !self.can_open_transport() {
            self.state = SessionState::Failed;
            let reason = t_with_params(
                "remote.noRuntimeManagedTransportCannotEstablishCcrSession",
                &[],
            );
            self.event_queue.push(SessionEvent::Failed(reason.clone()));
            return Err(RemoteError::ConnectionFailed { reason });
        }
        self.state = SessionState::Connecting;
        self.transport.open();
        self.connect_attempts = 0;
        self.session_not_found_retries = 0;
        self.state = SessionState::Connected;
        self.event_queue.push(SessionEvent::Connected);
        Ok(())
    }

    /// 断开连接。
    pub fn disconnect(&mut self) {
        self.transport.close();
        self.state = SessionState::Disconnected;
        self.event_queue.push(SessionEvent::Disconnected);
    }

    /// 模拟断开（用于测试重连）。
    pub fn simulate_disconnect(&mut self) {
        self.transport.simulate_disconnect();
        self.state = SessionState::Reconnecting;
        self.event_queue.push(SessionEvent::Reconnecting);
    }

    /// 按旧 TS `SessionsWebSocket.handleClose()` 处理 WebSocket close code。
    ///
    /// 返回值是应等待后再重连的延迟。真实网络层可据此调度 `connect()`；测试和上层状态机
    /// 可直接断言预算与 permanent close 语义。
    pub fn handle_close_code(&mut self, close_code: u16) -> Option<Duration> {
        if self.state == SessionState::Disconnected || self.state == SessionState::Failed {
            return None;
        }

        self.transport.close();
        let previous_state = self.state;

        if PERMANENT_CLOSE_CODES.contains(&close_code) {
            self.state = SessionState::Failed;
            self.event_queue.push(SessionEvent::Failed(format!(
                "close_code={close_code}: {}",
                t_with_params(
                    "remote.permanentCloseCodeNoReconnect",
                    &[("code", &close_code.to_string())],
                )
            )));
            return None;
        }

        if close_code == SESSION_NOT_FOUND_CLOSE_CODE {
            self.session_not_found_retries += 1;
            if self.session_not_found_retries > MAX_SESSION_NOT_FOUND_RETRIES {
                self.state = SessionState::Failed;
                self.event_queue.push(SessionEvent::Failed(format!(
                    "close_code={SESSION_NOT_FOUND_CLOSE_CODE};max_retries={MAX_SESSION_NOT_FOUND_RETRIES}: {}",
                    t_with_params(
                        "remote.sessionNotFoundRetriesExhausted",
                        &[("max", &MAX_SESSION_NOT_FOUND_RETRIES.to_string())],
                    )
                )));
                return None;
            }

            self.state = SessionState::Reconnecting;
            self.event_queue.push(SessionEvent::Reconnecting);
            let delay = self
                .config
                .reconnect_config
                .initial_delay
                .saturating_mul(self.session_not_found_retries);
            return Some(delay);
        }

        if previous_state == SessionState::Connected {
            self.transport.simulate_disconnect();
            self.state = SessionState::Reconnecting;
            self.event_queue.push(SessionEvent::Reconnecting);
            return Some(self.config.reconnect_config.initial_delay);
        }

        self.state = SessionState::Failed;
        self.event_queue.push(SessionEvent::Failed(t_with_params(
            "remote.connectionClosedNoReconnect",
            &[],
        )));
        None
    }

    /// 尝试重连。
    pub fn try_reconnect(&mut self) -> bool {
        if !self.can_open_transport() {
            self.state = SessionState::Failed;
            self.event_queue.push(SessionEvent::Failed(t_with_params(
                "remote.noRuntimeManagedTransportCannotReconnectCcrSession",
                &[],
            )));
            return false;
        }
        if self.state == SessionState::Failed {
            return false;
        }
        if self.config.reconnect_config.max_attempts > 0
            && self.connect_attempts >= self.config.reconnect_config.max_attempts
        {
            self.state = SessionState::Failed;
            self.event_queue.push(SessionEvent::Failed(t_with_params(
                "remote.maxReconnectAttemptsReached",
                &[],
            )));
            return false;
        }
        self.connect_attempts += 1;
        if self.transport.try_reconnect() {
            self.state = SessionState::Connected;
            self.connect_attempts = 0;
            self.session_not_found_retries = 0;
            self.event_queue.push(SessionEvent::Connected);
            true
        } else {
            self.state = SessionState::Reconnecting;
            false
        }
    }

    fn can_open_transport(&self) -> bool {
        self.mock_mode || self.transport.is_runtime_managed()
    }

    /// 处理入站消息。
    ///
    /// `data` 是原始 JSON 字符串。
    pub fn handle_message(&mut self, data: &str) -> Vec<SessionEvent> {
        let result = self.router.route(data);
        self.process_routing_result(result)
    }

    /// 处理路由结果。
    fn process_routing_result(&mut self, result: RoutingResult) -> Vec<SessionEvent> {
        let mut events = Vec::new();

        match result.action {
            RoutingAction::ForwardUserMessage(msg) => {
                events.push(SessionEvent::UserMessage(msg));
            }
            RoutingAction::ForwardAssistantMessage(msg) => {
                events.push(SessionEvent::AssistantMessage(msg));
            }
            RoutingAction::ForwardSystemMessage(msg) => {
                events.push(SessionEvent::SystemMessage(msg));
            }
            RoutingAction::HandleControlRequest(req) => {
                self.handle_control_request(req, &mut events);
            }
            RoutingAction::HandleControlResponse(_resp) => {
                // 控制响应通常不需要特殊处理
            }
            RoutingAction::Ignored => {}
            RoutingAction::ParseError(err) => {
                events.push(SessionEvent::Failed(err));
            }
        }

        events
    }

    /// 处理控制请求。
    fn handle_control_request(&mut self, req: SDKControlRequest, events: &mut Vec<SessionEvent>) {
        match req.subtype {
            SDKControlRequestSubtype::CanUseTool => {
                if let Some(detail) = self.permission_bridge.handle_request(&req) {
                    events.push(SessionEvent::PermissionRequest(detail));
                }
            }
            SDKControlRequestSubtype::Initialize => {
                let response = SDKControlResponse::initialize_success(&req.request_id)
                    .with_session_id(&self.config.session_id)
                    .to_json();
                self.pending_responses.push(response);
            }
            SDKControlRequestSubtype::Interrupt => {
                if self.config.viewer_only {
                    // 查看者模式：发送错误响应
                    let response = self.router.make_control_response(
                        &req.request_id,
                        false,
                        Some("Viewer-only mode does not support interrupt"),
                    );
                    self.pending_responses.push(response);
                } else {
                    let response = self
                        .router
                        .make_control_response(&req.request_id, true, None);
                    self.pending_responses.push(response);
                }
            }
            SDKControlRequestSubtype::SetModel
            | SDKControlRequestSubtype::SetMaxThinkingTokens
            | SDKControlRequestSubtype::SetPermissionMode => {
                let response = self.router.make_control_response(
                    &req.request_id,
                    false,
                    Some(&format!(
                        "{} is not supported in this remote session context",
                        req.subtype.as_str()
                    )),
                );
                self.pending_responses.push(response);
            }
            SDKControlRequestSubtype::Unknown(subtype) => {
                let response = self.router.make_control_response(
                    &req.request_id,
                    false,
                    Some(&format!(
                        "REPL bridge does not handle control_request subtype: {subtype}"
                    )),
                );
                self.pending_responses.push(response);
            }
        }
    }

    /// 允许权限请求。
    pub fn allow_permission(&mut self, request_id: &str) -> Option<String> {
        self.permission_bridge.allow_request(request_id)
    }

    /// 允许权限请求并加入待发送响应队列。
    ///
    /// 返回值是已入队的控制响应 JSON。该方法用于远程权限桥完整链路：UI/CLI 做出允许
    /// 决策后，响应必须进入传输 flush 队列，断线时由 `flush_pending_responses` 保留。
    pub fn allow_permission_and_queue(&mut self, request_id: &str) -> Option<String> {
        let response = self.allow_permission(request_id)?;
        self.pending_responses.push(response.clone());
        Some(response)
    }

    /// 拒绝权限请求。
    pub fn deny_permission(&mut self, request_id: &str, message: &str) -> Option<String> {
        self.permission_bridge.deny_request(request_id, message)
    }

    /// 拒绝权限请求并加入待发送响应队列。
    ///
    /// 返回值是已入队的控制响应 JSON。该方法不直接访问网络；实际发送由
    /// `flush_pending_responses` 统一处理，保证与 initialize/interrupt 控制响应同一语义。
    pub fn deny_permission_and_queue(&mut self, request_id: &str, message: &str) -> Option<String> {
        let response = self.deny_permission(request_id, message)?;
        self.pending_responses.push(response.clone());
        Some(response)
    }

    /// 取消权限请求。
    pub fn cancel_permission(&mut self, request_id: &str) -> bool {
        let tool_use_id = self
            .permission_bridge
            .pending_requests()
            .iter()
            .find(|request| request.request_id == request_id)
            .map(|request| request.tool_use_id.clone())
            .filter(|tool_use_id| !tool_use_id.is_empty());
        let cancelled = self.permission_bridge.cancel_request(request_id);
        if cancelled {
            self.event_queue.push(SessionEvent::PermissionCancelled {
                request_id: request_id.to_string(),
                tool_use_id,
            });
        }
        cancelled
    }

    /// 获取待处理的权限请求。
    pub fn pending_permissions(&self) -> &[PermissionRequestDetail] {
        self.permission_bridge.pending_requests()
    }

    /// 是否有待处理的权限请求。
    pub fn has_pending_permissions(&self) -> bool {
        self.permission_bridge.has_pending()
    }

    /// 获取并清空待发送的控制响应。
    pub fn take_pending_responses(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_responses)
    }

    /// 返回待发送 control response 数量。
    ///
    /// 真实 runtime 循环用它判断是否需要先重试上次发送失败后保留下来的响应，避免
    /// 只有出站 pending 而入站 SSE 暂时为空时停在 idle。
    pub fn pending_response_count(&self) -> usize {
        self.pending_responses.len()
    }

    /// 将待发送控制响应写入传输。
    ///
    /// `timeout` 是每帧发送超时；返回值是成功写入的帧数量。函数会按旧 REPL bridge
    /// 语义把控制响应发送到 `control` 通道，并在发送成功后清空对应响应。
    /// 如果传输未连接、被取消或超时，返回 `RemoteError` 并保留尚未发送的响应。
    pub fn flush_pending_responses(&mut self, timeout: Duration) -> Result<usize, RemoteError> {
        let pending = std::mem::take(&mut self.pending_responses);
        let mut sent_count = 0usize;
        let mut remaining = Vec::new();

        let mut pending_iter = pending.into_iter();
        while let Some(response) = pending_iter.next() {
            let frame = TransportFrame::new("control", response.clone(), false)?;
            match self.transport.send(frame, false, timeout) {
                Ok(()) => sent_count += 1,
                Err(error) => {
                    remaining.push(response);
                    remaining.extend(pending_iter);
                    self.pending_responses = remaining;
                    return Err(error);
                }
            }
        }

        Ok(sent_count)
    }

    /// 使用调用方提供的真实传输发送待发送控制响应。
    ///
    /// 该入口用于 HTTP SSE / WebSocket runtime adapter 接管网络 IO。会话管理器仍负责
    /// pending 队列语义：发送失败时保留当前及之后的响应，成功发送后只清除已确认项。
    pub fn flush_pending_responses_with<F>(&mut self, mut send: F) -> Result<usize, RemoteError>
    where
        F: FnMut(&str) -> Result<(), RemoteError>,
    {
        if !self.is_connected() {
            return Err(RemoteError::Disconnected);
        }

        let pending = std::mem::take(&mut self.pending_responses);
        let mut sent_count = 0usize;
        let mut remaining = Vec::new();

        let mut pending_iter = pending.into_iter();
        while let Some(response) = pending_iter.next() {
            match send(&response) {
                Ok(()) => sent_count += 1,
                Err(error) => {
                    remaining.push(response);
                    remaining.extend(pending_iter);
                    self.pending_responses = remaining;
                    return Err(error);
                }
            }
        }

        Ok(sent_count)
    }

    /// 向传输注入一条入站帧。
    ///
    /// `payload` 是服务器侧发送的原始 SDK JSON；`sequence_num` 是 SSE 高水位线。
    /// 该函数用于测试和 adapter 层把已读取的网络帧交给会话管理器，不做路由处理。
    pub fn enqueue_inbound_frame(
        &mut self,
        payload: impl Into<String>,
        sequence_num: u64,
    ) -> Result<(), RemoteError> {
        let frame =
            TransportFrame::new("ingress", payload.into(), false)?.with_sequence_num(sequence_num);
        self.transport.send(frame, false, Duration::from_secs(30))
    }

    /// 从传输读取一条入站帧并路由为会话事件。
    ///
    /// 返回值是该帧产生的事件列表。空队列或断开连接时返回传输错误，调用方可据此决定
    /// 是否进入重连流程。
    pub fn receive_next_frame(&mut self) -> Result<Vec<SessionEvent>, RemoteError> {
        let frame = self.transport.receive()?;
        Ok(self.handle_message(&frame.payload))
    }

    /// 处理由真实 runtime transport 读取到的一条入站帧。
    ///
    /// 与 `receive_next_frame()` 不同，此函数不经过内存队列；它用于 SSE/WebSocket adapter
    /// 已经从网络层拿到帧后的同步分发，并维护同一份 sequence 高水位线。
    pub fn process_runtime_frame(
        &mut self,
        frame: TransportFrame,
    ) -> Result<Vec<SessionEvent>, RemoteError> {
        if !self.is_connected() {
            return Err(RemoteError::Disconnected);
        }
        if frame.sequence_num > self.transport.last_sequence_num {
            self.transport.last_sequence_num = frame.sequence_num;
        }
        Ok(self.handle_message(&frame.payload))
    }

    /// 返回传输的 SSE 序列号高水位线。
    ///
    /// 该值用于重连时从上一条已处理事件之后恢复，避免旧实现中提到的全量重放。
    pub fn last_sequence_num(&self) -> u64 {
        self.transport.get_last_sequence_num()
    }

    /// 获取并清空事件队列。
    pub fn take_events(&mut self) -> Vec<SessionEvent> {
        std::mem::take(&mut self.event_queue)
    }

    /// 记录已发送消息的 UUID（用于回声检测）。
    pub fn record_posted_uuid(&mut self, uuid: impl Into<String>) {
        self.router.record_posted(uuid);
    }

    /// 注册工具存根。
    pub fn register_tool_stub(&mut self, stub: crate::permission_bridge::ToolStub) {
        self.permission_bridge.register_tool_stub(stub);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_config() -> RemoteSessionConfig {
        RemoteSessionConfig {
            session_id: "sess-1".to_string(),
            api_base_url: "https://api.example.com".to_string(),
            org_uuid: "org-1".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn session_manager_new() {
        let mgr = RemoteSessionManager::new(default_config());
        assert_eq!(mgr.state(), SessionState::Disconnected);
        assert!(!mgr.is_connected());
    }

    #[test]
    fn session_manager_default_connect_fails_closed_without_real_transport() {
        let mut mgr = RemoteSessionManager::new(default_config());
        let error = mgr.connect().unwrap_err();
        assert!(matches!(error, RemoteError::ConnectionFailed { .. }));
        assert_eq!(mgr.state(), SessionState::Failed);
        assert!(!mgr.is_connected());
        let events = mgr.take_events();
        assert!(events.iter().any(|event| {
            matches!(event, SessionEvent::Failed(message) if message.contains("noRuntimeManagedTransport"))
        }));
    }

    #[test]
    fn session_manager_mock_connect() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        assert_eq!(mgr.state(), SessionState::Connected);
        assert!(mgr.is_connected());
        let events = mgr.take_events();
        assert!(events.contains(&SessionEvent::Connected));
    }

    #[test]
    fn session_manager_with_plain_transport_still_fails_closed() {
        let mut mgr = RemoteSessionManager::with_transport(
            default_config(),
            WebSocketLikeTransport::new(TransportKind::WebSocket),
        );

        let error = mgr.connect().unwrap_err();

        assert!(matches!(error, RemoteError::ConnectionFailed { .. }));
        assert_eq!(mgr.state(), SessionState::Failed);
        assert!(!mgr.is_connected());
        assert!(mgr.take_events().iter().any(|event| {
            matches!(event, SessionEvent::Failed(message) if message.contains("noRuntimeManagedTransport"))
        }));
    }

    #[test]
    fn session_manager_runtime_transport_connects_and_flushes() {
        let mut mgr = RemoteSessionManager::with_runtime_transport(
            default_config(),
            WebSocketLikeTransport::new(TransportKind::WebSocket),
        );

        mgr.connect().unwrap();
        assert_eq!(mgr.state(), SessionState::Connected);
        assert!(mgr.is_connected());
        assert!(mgr.take_events().contains(&SessionEvent::Connected));

        mgr.handle_message(
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"initialize"}}"#,
        );
        assert_eq!(
            mgr.flush_pending_responses(Duration::from_secs(1)).unwrap(),
            1
        );
        assert!(mgr.take_pending_responses().is_empty());
        let events = mgr.receive_next_frame().unwrap();
        assert!(events.is_empty());
    }

    #[test]
    fn session_manager_runtime_transport_reconnects() {
        let mut mgr = RemoteSessionManager::with_runtime_transport(
            default_config(),
            WebSocketLikeTransport::runtime_managed(TransportKind::SSE),
        );

        mgr.connect().unwrap();
        mgr.simulate_disconnect();
        assert_eq!(mgr.state(), SessionState::Reconnecting);
        assert!(mgr.try_reconnect());
        assert_eq!(mgr.state(), SessionState::Connected);
        assert!(mgr.is_connected());
    }

    #[test]
    fn session_manager_disconnect() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        mgr.disconnect();
        assert_eq!(mgr.state(), SessionState::Disconnected);
        let events = mgr.take_events();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::Disconnected))
        );
    }

    #[test]
    fn session_manager_handle_user_message() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"user","uuid":"u1","message":{"content":"hello"}}"#;
        let events = mgr.handle_message(json);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::UserMessage(_)))
        );
    }

    #[test]
    fn session_manager_handle_control_request_initialize() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json =
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"initialize"}}"#;
        mgr.handle_message(json);
        let responses = mgr.take_pending_responses();
        assert_eq!(responses.len(), 1);
        assert!(responses[0].contains("success"));
        let response: serde_json::Value = serde_json::from_str(&responses[0]).unwrap();
        assert_eq!(response["session_id"], "sess-1");
        assert_eq!(response["response"]["request_id"], "req-1");
        assert_eq!(
            response["response"]["response"]["commands"],
            serde_json::json!([])
        );
        assert_eq!(response["response"]["response"]["output_style"], "normal");
        assert_eq!(
            response["response"]["response"]["available_output_styles"],
            serde_json::json!(["normal"])
        );
        assert_eq!(
            response["response"]["response"]["models"],
            serde_json::json!([])
        );
        assert_eq!(
            response["response"]["response"]["account"],
            serde_json::json!({})
        );
        assert_eq!(
            response["response"]["response"]["pid"],
            serde_json::json!(std::process::id())
        );
    }

    #[test]
    fn session_manager_flushes_control_responses_to_transport() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json =
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"initialize"}}"#;

        mgr.handle_message(json);
        let sent = mgr.flush_pending_responses(Duration::from_secs(1)).unwrap();

        assert_eq!(sent, 1);
        assert!(mgr.take_pending_responses().is_empty());
        let events = mgr.receive_next_frame().unwrap();
        assert!(events.is_empty());
        assert_eq!(mgr.last_sequence_num(), 0);
    }

    #[test]
    fn session_manager_receives_inbound_frames_and_tracks_sequence() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();

        mgr.enqueue_inbound_frame(
            r#"{"type":"user","uuid":"u1","message":{"content":"hello"}}"#,
            42,
        )
        .unwrap();
        let events = mgr.receive_next_frame().unwrap();

        assert!(
            events
                .iter()
                .any(|event| matches!(event, SessionEvent::UserMessage(_)))
        );
        assert_eq!(mgr.last_sequence_num(), 42);
    }

    #[test]
    fn session_manager_handle_permission_request() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-1"}}"#;
        let events = mgr.handle_message(json);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::PermissionRequest(_)))
        );
        assert!(mgr.has_pending_permissions());
    }

    #[test]
    fn session_manager_permission_request_preserves_remote_tool_input() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{
            "type": "control_request",
            "requestId": "req-input",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "bash",
                "tool_use_id": "tu-input",
                "description": "Run shell command",
                "permissionSuggestions": [{
                    "type": "addRules",
                    "rules": ["Bash(pwd)"],
                    "behavior": "allow",
                    "destination": "projectSettings"
                }],
                "blockedPath": "src/secret.txt",
                "input": {
                    "command": "pwd",
                    "timeout": 1000
                }
            }
        }"#;

        let events = mgr.handle_message(json);

        assert!(
            events.iter().any(|event| {
                matches!(
                    event,
                    SessionEvent::PermissionRequest(detail)
                        if detail.request_id == "req-input"
                            && detail.tool_name == "bash"
                            && detail.tool_use_id == "tu-input"
                            && detail.tool_input.contains("\"command\":\"pwd\"")
                            && detail.tool_input.contains("\"timeout\":1000")
                            && detail.description.as_deref() == Some("Run shell command")
                            && detail.blocked_path.as_deref() == Some("src/secret.txt")
                            && detail.permission_suggestions.as_deref().is_some_and(|suggestions| suggestions.contains("projectSettings"))
                )
            }),
            "expected permission request to preserve remote input: {events:?}"
        );
        assert_eq!(mgr.pending_permissions().len(), 1);
        assert!(
            mgr.pending_permissions()[0]
                .tool_input
                .contains("\"command\":\"pwd\"")
        );
        assert_eq!(
            mgr.pending_permissions()[0].description.as_deref(),
            Some("Run shell command")
        );
        assert_eq!(
            mgr.pending_permissions()[0].blocked_path.as_deref(),
            Some("src/secret.txt")
        );
    }

    #[test]
    fn session_manager_allow_permission() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-1"}}"#;
        mgr.handle_message(json);
        let response = mgr.allow_permission("req-1").unwrap();
        assert!(response.contains("allow"));
        assert!(!mgr.has_pending_permissions());
    }

    #[test]
    fn session_manager_deny_permission() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-1"}}"#;
        mgr.handle_message(json);
        let response = mgr.deny_permission("req-1", "blocked").unwrap();
        assert!(response.contains("deny"));
    }

    #[test]
    fn session_manager_queues_permission_response_and_flushes_after_reconnect() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let request = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-1","tool_input":"{\"cmd\":\"pwd\"}"}}"#;
        let events = mgr.handle_message(request);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SessionEvent::PermissionRequest(detail) if detail.request_id == "req-1"))
        );
        assert!(mgr.has_pending_permissions());

        let response = mgr.allow_permission_and_queue("req-1").unwrap();
        assert!(response.contains("control_response"));
        assert!(response.contains("allow"));
        assert!(!mgr.has_pending_permissions());

        mgr.simulate_disconnect();
        let error = mgr
            .flush_pending_responses(Duration::from_secs(1))
            .unwrap_err();
        assert!(matches!(error, RemoteError::Disconnected));

        assert!(mgr.try_reconnect());
        let sent = mgr.flush_pending_responses(Duration::from_secs(1)).unwrap();
        assert_eq!(sent, 1);
        let events = mgr.receive_next_frame().unwrap();
        assert!(events.is_empty());
    }

    #[test]
    fn session_manager_deny_permission_and_queue_preserves_deny_message() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let request = r#"{"type":"control_request","request_id":"req-deny","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-deny"}}"#;
        mgr.handle_message(request);

        let response = mgr
            .deny_permission_and_queue("req-deny", "blocked by remote policy")
            .unwrap();

        assert!(response.contains("deny"));
        assert!(response.contains("blocked by remote policy"));
        assert_eq!(
            mgr.flush_pending_responses(Duration::from_secs(1)).unwrap(),
            1
        );
    }

    #[test]
    fn session_manager_cancel_permission() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-1"}}"#;
        mgr.handle_message(json);
        assert!(mgr.cancel_permission("req-1"));
        assert!(!mgr.has_pending_permissions());
    }

    #[test]
    fn session_manager_reconnect() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        mgr.simulate_disconnect();
        assert_eq!(mgr.state(), SessionState::Reconnecting);
        assert!(mgr.try_reconnect());
        assert_eq!(mgr.state(), SessionState::Connected);
    }

    #[test]
    fn session_manager_reconnect_max_attempts() {
        let config = RemoteSessionConfig {
            reconnect_config: ReconnectConfig {
                max_attempts: 2,
                ..Default::default()
            },
            ..default_config()
        };
        let mut mgr = RemoteSessionManager::new_mock(config);
        mgr.connect_attempts = 2;
        mgr.simulate_disconnect();
        assert!(!mgr.try_reconnect());
        assert_eq!(mgr.state(), SessionState::Failed);
    }

    #[test]
    fn session_manager_default_reconnect_limit_matches_legacy_sessions_websocket() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();

        mgr.simulate_disconnect();
        mgr.transport.reconnect_state.next_reconnect_at =
            Some(std::time::Instant::now() + Duration::from_secs(60));
        for _ in 0..5 {
            assert!(!mgr.try_reconnect());
            assert_eq!(mgr.state(), SessionState::Reconnecting);
        }

        assert!(!mgr.try_reconnect());
        assert_eq!(mgr.state(), SessionState::Failed);
        assert!(
            mgr.take_events()
                .iter()
                .any(|event| matches!(event, SessionEvent::Failed(message) if message.contains("maxReconnectAttemptsReached")))
        );
    }

    #[test]
    fn session_manager_4001_uses_legacy_session_not_found_retry_budget() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();

        assert_eq!(
            mgr.handle_close_code(SESSION_NOT_FOUND_CLOSE_CODE),
            Some(Duration::from_secs(2))
        );
        assert_eq!(mgr.state(), SessionState::Reconnecting);
        mgr.connect().unwrap();
        assert_eq!(mgr.session_not_found_retries, 0);

        for expected_delay in [
            Duration::from_secs(2),
            Duration::from_secs(4),
            Duration::from_secs(6),
        ] {
            mgr.state = SessionState::Connected;
            mgr.transport.open();
            assert_eq!(
                mgr.handle_close_code(SESSION_NOT_FOUND_CLOSE_CODE),
                Some(expected_delay)
            );
        }

        mgr.state = SessionState::Connected;
        mgr.transport.open();
        assert_eq!(mgr.handle_close_code(SESSION_NOT_FOUND_CLOSE_CODE), None);
        assert_eq!(mgr.state(), SessionState::Failed);
        assert!(!mgr.try_reconnect());
        assert!(mgr.take_events().iter().any(|event| {
            matches!(event, SessionEvent::Failed(message) if message.contains("4001") && message.contains("3"))
        }));
    }

    #[test]
    fn session_manager_permanent_close_code_does_not_reconnect_like_legacy_ts() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();

        assert_eq!(mgr.handle_close_code(4003), None);
        assert_eq!(mgr.state(), SessionState::Failed);
        assert!(!mgr.try_reconnect());
        assert!(mgr.take_events().iter().any(|event| {
            matches!(event, SessionEvent::Failed(message) if message.contains("4003"))
        }));
    }

    #[test]
    fn session_manager_viewer_mode_interrupt() {
        let config = RemoteSessionConfig {
            viewer_only: true,
            ..default_config()
        };
        let mut mgr = RemoteSessionManager::new_mock(config);
        mgr.connect().unwrap();
        let json =
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"interrupt"}}"#;
        mgr.handle_message(json);
        let responses = mgr.take_pending_responses();
        assert_eq!(responses.len(), 1);
        assert!(responses[0].contains("error"));
    }

    #[test]
    fn session_manager_unknown_control_request_returns_error() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"control_request","request_id":"req-unknown","request":{"subtype":"unknown_remote_op"}}"#;

        mgr.handle_message(json);
        let responses = mgr.take_pending_responses();

        assert_eq!(responses.len(), 1);
        let response: serde_json::Value = serde_json::from_str(&responses[0]).unwrap();
        assert_eq!(response["response"]["subtype"], "error");
        assert_eq!(response["response"]["request_id"], "req-unknown");
        assert_eq!(
            response["response"]["error"],
            "REPL bridge does not handle control_request subtype: unknown_remote_op"
        );
    }

    #[test]
    fn session_manager_mutable_control_request_returns_error() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"control_request","request_id":"req-model","request":{"subtype":"set_model","model":"poem-sonnet"}}"#;

        mgr.handle_message(json);
        let responses = mgr.take_pending_responses();

        assert_eq!(responses.len(), 1);
        let response: serde_json::Value = serde_json::from_str(&responses[0]).unwrap();
        assert_eq!(response["response"]["subtype"], "error");
        assert_eq!(
            response["response"]["error"],
            "set_model is not supported in this remote session context"
        );
    }

    #[test]
    fn session_manager_cancel_permission_preserves_tool_use_id() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        let json = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"bash","tool_use_id":"tu-1"}}"#;
        mgr.handle_message(json);

        assert!(mgr.cancel_permission("req-1"));
        let events = mgr.take_events();

        assert!(events.iter().any(|event| {
            matches!(
                event,
                SessionEvent::PermissionCancelled {
                    request_id,
                    tool_use_id: Some(tool_use_id)
                } if request_id == "req-1" && tool_use_id == "tu-1"
            )
        }));
    }

    #[test]
    fn session_manager_record_posted_uuid() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        mgr.connect().unwrap();
        mgr.record_posted_uuid("u1");
        let json = r#"{"type":"user","uuid":"u1","message":{"content":"echo"}}"#;
        let events = mgr.handle_message(json);
        // 回声被忽略
        assert!(events.is_empty());
    }

    #[test]
    fn session_state_transitions() {
        let mut mgr = RemoteSessionManager::new_mock(default_config());
        assert_eq!(mgr.state(), SessionState::Disconnected);
        mgr.connect().unwrap();
        assert_eq!(mgr.state(), SessionState::Connected);
        mgr.simulate_disconnect();
        assert_eq!(mgr.state(), SessionState::Reconnecting);
        mgr.try_reconnect();
        assert_eq!(mgr.state(), SessionState::Connected);
        mgr.disconnect();
        assert_eq!(mgr.state(), SessionState::Disconnected);
    }
}
