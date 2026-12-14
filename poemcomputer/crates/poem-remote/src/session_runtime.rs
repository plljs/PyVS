//! 远程会话真实传输 runtime 组合层。
//!
//! 本模块把 `RemoteCredentials`、HTTP SSE adapter 和 `RemoteSessionManager`
//! 组装到一起。它不读取环境变量，也不启动后台线程；上层 CLI/TUI/bridge runtime
//! 负责调用 `connect`、`poll_once` 和 `flush_pending_responses`。

use crate::code_session_api::RemoteCredentials;
use crate::session_manager::{RemoteSessionConfig, RemoteSessionManager, SessionEvent};
use crate::transport::{SSEHttpTransportAdapter, TransportFrame};
use crate::{ReconnectConfig, RemoteError};
use poem_i18n::t_with_params;
use poem_sandbox::NetworkGuard;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// 可跨线程触发的远程会话取消令牌。
#[derive(Debug, Clone, Default)]
pub struct RemoteCancellationToken(Arc<AtomicBool>);

impl RemoteCancellationToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// 已组装的真实远程 session runtime。
pub struct RemoteSessionRuntime {
    /// 会话状态机。
    pub manager: RemoteSessionManager,
    /// HTTP SSE 真实传输 adapter。
    pub adapter: SSEHttpTransportAdapter,
}

/// 单次 remote session runtime 轮询结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSessionRuntimeStep {
    /// 本次从入站帧产生的事件。
    pub events: Vec<SessionEvent>,
    /// 本次通过真实 transport 发送的 pending control response 数量。
    pub flushed_responses: usize,
    /// 轮询后高水位线。
    pub last_sequence_num: u64,
}

/// 真实 remote session runtime 循环配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSessionRuntimeRunConfig {
    /// 最大步进次数。
    pub max_steps: usize,
    /// 连续多少个空步进后停止。
    pub max_idle_steps: usize,
    /// 可重试错误后的等待时间。
    pub retry_delay: Duration,
    /// 最大重连/重试次数。零表示不重试。
    pub max_reconnect_attempts: u32,
    /// 循环总时长上限。
    pub max_duration: Option<Duration>,
}

impl Default for RemoteSessionRuntimeRunConfig {
    fn default() -> Self {
        Self {
            max_steps: 100,
            max_idle_steps: 3,
            retry_delay: Duration::from_millis(250),
            max_reconnect_attempts: 5,
            max_duration: Some(Duration::from_secs(30)),
        }
    }
}

/// runtime 循环停止原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteSessionRuntimeStopReason {
    /// 连续空轮询达到上限。
    Idle,
    /// 步进次数达到上限。
    MaxSteps,
    /// 总时长达到上限。
    TimeLimit,
}

/// runtime 循环汇总结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSessionRuntimeRunResult {
    /// 实际完成的步进次数。
    pub steps: usize,
    /// 循环期间产生的会话事件。
    pub events: Vec<SessionEvent>,
    /// 成功发送的 pending control response 总数。
    pub flushed_responses: usize,
    /// 可重试错误后完成的重连次数。
    pub reconnects: u32,
    /// 停止原因。
    pub stop_reason: RemoteSessionRuntimeStopReason,
    /// 停止时高水位线。
    pub last_sequence_num: u64,
}

impl std::fmt::Debug for RemoteSessionRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteSessionRuntime")
            .field("session_id", &self.manager.config.session_id)
            .field("state", &self.manager.state)
            .field("adapter", &self.adapter)
            .finish()
    }
}

impl RemoteSessionRuntime {
    /// 从远程 worker credentials 创建 HTTP SSE runtime。
    pub fn from_credentials(
        session_id: impl Into<String>,
        org_uuid: impl Into<String>,
        credentials: RemoteCredentials,
    ) -> Result<Self, RemoteError> {
        Self::from_credentials_with_reconnect_config(
            session_id,
            org_uuid,
            credentials,
            ReconnectConfig {
                max_attempts: 5,
                ..Default::default()
            },
        )
    }

    /// 从远程凭证创建并注入统一网络 Sandbox 门控。
    pub fn from_credentials_with_network_guard(
        session_id: impl Into<String>,
        org_uuid: impl Into<String>,
        credentials: RemoteCredentials,
        network_guard: NetworkGuard,
    ) -> Result<Self, RemoteError> {
        let mut runtime = Self::from_credentials(session_id, org_uuid, credentials)?;
        runtime.adapter = runtime.adapter.with_network_guard(network_guard);
        Ok(runtime)
    }

    /// 使用指定重连配置创建 HTTP SSE runtime。
    pub fn from_credentials_with_reconnect_config(
        session_id: impl Into<String>,
        org_uuid: impl Into<String>,
        credentials: RemoteCredentials,
        reconnect_config: ReconnectConfig,
    ) -> Result<Self, RemoteError> {
        let session_id = session_id.into();
        let org_uuid = org_uuid.into();
        validate_session_runtime_input(&session_id, &org_uuid, &credentials)?;
        let stream_url = build_session_sse_stream_url(&credentials.api_base_url, &session_id)?;
        let adapter = SSEHttpTransportAdapter::new(stream_url, session_id.clone())
            .with_bearer_token(&credentials.worker_jwt)?;
        let config = RemoteSessionConfig {
            session_id,
            api_base_url: credentials.api_base_url,
            org_uuid,
            viewer_only: false,
            reconnect_config,
        };
        let manager =
            RemoteSessionManager::with_runtime_transport(config, adapter.runtime_transport());
        Ok(Self { manager, adapter })
    }

    /// 打开 runtime-managed 会话状态机。
    pub fn connect(&mut self) -> Result<(), RemoteError> {
        self.manager.connect()
    }

    /// 从真实 SSE stream 拉取一次，并把所有帧送入会话状态机。
    pub fn poll_once(&mut self) -> Result<Vec<SessionEvent>, RemoteError> {
        let frames = self.adapter.fetch_once()?;
        self.process_frames(frames)
    }

    /// 执行一次真实 runtime 步进。
    ///
    /// 顺序为：读取 SSE -> 路由入站帧 -> 发送路由过程中生成的 pending control
    /// responses。该方法是上层事件循环的最小闭环单元；如果发送失败，pending 队列由
    /// `RemoteSessionManager` 保留，调用方可在重连后再次 flush。
    pub fn step_once(&mut self) -> Result<RemoteSessionRuntimeStep, RemoteError> {
        let events = self.poll_once()?;
        let flushed_responses = self.flush_pending_responses()?;
        Ok(RemoteSessionRuntimeStep {
            events,
            flushed_responses,
            last_sequence_num: self.last_sequence_num(),
        })
    }

    /// 按真实 transport 执行运行循环，直到空闲、达到步数上限或达到时间上限。
    ///
    /// 循环只复用 `step_once()` 的真实 GET/POST 闭环；遇到连接失败或 5xx 时按配置
    /// 重连并继续，遇到认证、权限、404、输入错误等永久错误会立即返回。POST 失败时
    /// `RemoteSessionManager` 已保留 pending response，下一轮会先尝试 flush，再继续拉取。
    pub fn run_until_idle(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
    ) -> Result<RemoteSessionRuntimeRunResult, RemoteError> {
        self.run_until_idle_with_cancellation(config, RemoteCancellationToken::new())
    }

    /// 使用跨线程取消令牌运行真实 transport 循环。
    pub fn run_until_idle_with_cancellation(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
        cancellation: RemoteCancellationToken,
    ) -> Result<RemoteSessionRuntimeRunResult, RemoteError> {
        validate_run_config(&config)?;
        check_cancelled(&cancellation)?;
        if !self.manager.is_connected() {
            self.connect()?;
        }

        let started_at = Instant::now();
        let mut steps = 0usize;
        let mut idle_steps = 0usize;
        let mut events = Vec::new();
        let mut flushed_responses = 0usize;
        let mut reconnects = 0u32;

        loop {
            check_cancelled(&cancellation)?;
            if let Some(max_duration) = config.max_duration
                && started_at.elapsed() >= max_duration
            {
                return Ok(RemoteSessionRuntimeRunResult {
                    steps,
                    events,
                    flushed_responses,
                    reconnects,
                    stop_reason: RemoteSessionRuntimeStopReason::TimeLimit,
                    last_sequence_num: self.last_sequence_num(),
                });
            }
            if steps >= config.max_steps {
                return Ok(RemoteSessionRuntimeRunResult {
                    steps,
                    events,
                    flushed_responses,
                    reconnects,
                    stop_reason: RemoteSessionRuntimeStopReason::MaxSteps,
                    last_sequence_num: self.last_sequence_num(),
                });
            }

            if let Some(max_duration) = config.max_duration {
                let remaining = max_duration.saturating_sub(started_at.elapsed());
                if remaining.is_zero() {
                    continue;
                }
                let request_timeout = self.adapter.request_timeout().min(remaining);
                self.adapter.set_request_timeout(request_timeout)?;
            }

            if self.manager.pending_response_count() > 0 {
                match self.flush_pending_responses() {
                    Ok(flushed) => {
                        if flushed > 0 {
                            flushed_responses += flushed;
                            idle_steps = 0;
                        }
                    }
                    Err(error) if is_retryable_runtime_error(&error) => {
                        reconnects = self.reconnect_after_retryable_error(
                            reconnects,
                            &config,
                            &cancellation,
                            error,
                        )?;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }

            match self.step_once() {
                Ok(step) => {
                    steps += 1;
                    let made_progress = !step.events.is_empty() || step.flushed_responses > 0;
                    flushed_responses += step.flushed_responses;
                    events.extend(step.events);
                    if made_progress {
                        idle_steps = 0;
                    } else {
                        idle_steps += 1;
                        if idle_steps >= config.max_idle_steps {
                            return Ok(RemoteSessionRuntimeRunResult {
                                steps,
                                events,
                                flushed_responses,
                                reconnects,
                                stop_reason: RemoteSessionRuntimeStopReason::Idle,
                                last_sequence_num: self.last_sequence_num(),
                            });
                        }
                    }
                }
                Err(error) if is_retryable_runtime_error(&error) => {
                    reconnects = self.reconnect_after_retryable_error(
                        reconnects,
                        &config,
                        &cancellation,
                        error,
                    )?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// 发送所有 pending control responses。
    pub fn flush_pending_responses(&mut self) -> Result<usize, RemoteError> {
        self.manager
            .flush_pending_responses_with(|payload| self.adapter.post_payload(payload))
    }

    /// 处理外部 runtime 已读取到的帧。
    pub fn process_frames(
        &mut self,
        frames: Vec<TransportFrame>,
    ) -> Result<Vec<SessionEvent>, RemoteError> {
        let mut events = Vec::new();
        for frame in frames {
            events.extend(self.manager.process_runtime_frame(frame)?);
        }
        Ok(events)
    }

    /// 当前高水位线。
    pub fn last_sequence_num(&self) -> u64 {
        self.manager
            .last_sequence_num()
            .max(self.adapter.last_sequence_num())
    }

    fn reconnect_after_retryable_error(
        &mut self,
        reconnects: u32,
        config: &RemoteSessionRuntimeRunConfig,
        cancellation: &RemoteCancellationToken,
        error: RemoteError,
    ) -> Result<u32, RemoteError> {
        if reconnects >= config.max_reconnect_attempts {
            return Err(error);
        }
        interruptible_sleep(config.retry_delay, cancellation)?;
        if self.manager.is_connected() {
            self.manager.simulate_disconnect();
        }
        if self.manager.try_reconnect() {
            Ok(reconnects + 1)
        } else {
            self.connect()?;
            Ok(reconnects + 1)
        }
    }
}

fn check_cancelled(cancellation: &RemoteCancellationToken) -> Result<(), RemoteError> {
    if cancellation.is_cancelled() {
        Err(RemoteError::Cancelled)
    } else {
        Ok(())
    }
}

fn interruptible_sleep(
    duration: Duration,
    cancellation: &RemoteCancellationToken,
) -> Result<(), RemoteError> {
    let started = Instant::now();
    while started.elapsed() < duration {
        check_cancelled(cancellation)?;
        std::thread::sleep(
            Duration::from_millis(25).min(duration.saturating_sub(started.elapsed())),
        );
    }
    check_cancelled(cancellation)
}

/// 构造 CCR v2 HTTP SSE stream URL。
pub fn build_session_sse_stream_url(
    api_base_url: &str,
    session_id: &str,
) -> Result<String, RemoteError> {
    let api_base_url = api_base_url.trim().trim_end_matches('/');
    let session_id = session_id.trim();
    if api_base_url.is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.apiBaseUrlCannotBeEmpty", &[]),
        });
    }
    if session_id.is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.sessionIdCannotBeEmpty", &[]),
        });
    }
    if !session_id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.sessionIdContainsUnsafeChars", &[]),
        });
    }
    Ok(format!(
        "{api_base_url}/v2/session_ingress/session/{session_id}/events/stream"
    ))
}

fn validate_session_runtime_input(
    session_id: &str,
    org_uuid: &str,
    credentials: &RemoteCredentials,
) -> Result<(), RemoteError> {
    if session_id.trim().is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.sessionIdCannotBeEmpty", &[]),
        });
    }
    if org_uuid.trim().is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.orgUuidCannotBeEmpty", &[]),
        });
    }
    if credentials.worker_jwt.trim().is_empty() {
        return Err(RemoteError::AuthFailed {
            reason: t_with_params("remote.workerJwtCannotBeEmpty", &[]),
        });
    }
    if credentials.api_base_url.trim().is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.apiBaseUrlCannotBeEmpty", &[]),
        });
    }
    Ok(())
}

fn validate_run_config(config: &RemoteSessionRuntimeRunConfig) -> Result<(), RemoteError> {
    if config.max_steps == 0 {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.runtimeRunMaxStepsMustBePositive", &[]),
        });
    }
    if config.max_idle_steps == 0 {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.runtimeRunMaxIdleStepsMustBePositive", &[]),
        });
    }
    Ok(())
}

fn is_retryable_runtime_error(error: &RemoteError) -> bool {
    matches!(
        error,
        RemoteError::ConnectionFailed { .. }
            | RemoteError::Disconnected
            | RemoteError::TimedOut
            | RemoteError::ServerError {
                status: 500..=599,
                ..
            }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use wiremock::matchers::{body_string_contains, header, method, path, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn credentials(api_base_url: String) -> RemoteCredentials {
        RemoteCredentials {
            worker_jwt: "worker-token".to_string(),
            api_base_url,
            expires_in: 3600,
            worker_epoch: 7,
        }
    }

    #[test]
    fn builds_session_sse_stream_url_for_ccr_v2() {
        assert_eq!(
            build_session_sse_stream_url("https://worker.example/", "cse_abc").unwrap(),
            "https://worker.example/v2/session_ingress/session/cse_abc/events/stream"
        );
        assert!(build_session_sse_stream_url("", "cse_abc").is_err());
        assert!(build_session_sse_stream_url("https://worker.example", "").is_err());
        assert!(build_session_sse_stream_url("https://worker.example", "../bad").is_err());
    }

    #[test]
    fn runtime_from_credentials_uses_runtime_managed_manager() {
        let mut runtime = RemoteSessionRuntime::from_credentials(
            "cse_abc",
            "org-1",
            credentials("https://worker.example".to_string()),
        )
        .unwrap();

        runtime.connect().unwrap();
        assert!(runtime.manager.is_connected());
        assert_eq!(runtime.manager.config.session_id, "cse_abc");
        assert_eq!(runtime.manager.config.org_uuid, "org-1");
        assert_eq!(
            runtime.adapter.post_url(),
            "https://worker.example/v2/session_ingress/session/cse_abc/events"
        );
    }

    #[tokio::test]
    async fn runtime_polls_real_sse_and_routes_events() {
        let server = MockServer::start().await;
        let event = serde_json::json!({
            "event_id": "evt-8",
            "sequence_num": 8,
            "payload": {
                "type": "user",
                "uuid": "u1",
                "message": {"content": "hello"}
            }
        });
        let body = format!("event: client_event\nid: 8\ndata: {event}\n\n");
        Mock::given(method("GET"))
            .and(path("/v2/session_ingress/session/cse_abc/events/stream"))
            .and(header("authorization", "Bearer worker-token"))
            .and(query_param_is_missing("from_sequence_num"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .expect(1)
            .mount(&server)
            .await;

        let api_base_url = server.uri();
        let result = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.connect()?;
            let events = runtime.poll_once()?;
            Ok::<_, RemoteError>((events, runtime.last_sequence_num()))
        })
        .await
        .unwrap()
        .unwrap();

        assert!(
            result
                .0
                .iter()
                .any(|event| matches!(event, SessionEvent::UserMessage(_)))
        );
        assert_eq!(result.1, 8);
    }

    #[tokio::test]
    async fn runtime_does_not_follow_sse_redirects_outside_checked_url() {
        let redirect_target = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/forbidden"))
            .respond_with(ResponseTemplate::new(200).set_body_string("should not be reached"))
            .expect(0)
            .mount(&redirect_target)
            .await;

        let entry = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/session_ingress/session/cse_abc/events/stream"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("location", format!("{}/forbidden", redirect_target.uri())),
            )
            .expect(1)
            .mount(&entry)
            .await;

        let api_base_url = entry.uri();
        let error = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.connect()?;
            runtime.poll_once()
        })
        .await
        .unwrap()
        .unwrap_err();

        assert!(matches!(
            error,
            RemoteError::ServerError { status: 307, .. }
        ));
        redirect_target.verify().await;
    }

    #[tokio::test]
    async fn runtime_maps_sse_request_timeout_to_structured_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/session_ingress/session/cse_abc/events/stream"))
            .respond_with(
                ResponseTemplate::new(200)
                    // 留出足够时间让请求在客户端超时触发前到达
                    // 较慢的 CI/Windows 主机上的 wiremock。
                    .set_delay(Duration::from_millis(500))
                    .set_body_string("event: client_event\ndata: {}\n\n"),
            )
            .expect(1)
            .mount(&server)
            .await;

        let api_base_url = server.uri();
        let error = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.adapter = runtime
                .adapter
                .with_request_timeout(Duration::from_millis(100));
            runtime.connect()?;
            runtime.poll_once()
        })
        .await
        .unwrap()
        .unwrap_err();

        assert_eq!(error, RemoteError::TimedOut);
    }

    #[tokio::test]
    async fn runtime_flushes_pending_control_responses_over_real_post() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v2/session_ingress/session/cse_abc/events"))
            .and(header("authorization", "Bearer worker-token"))
            .and(body_string_contains(r#""type":"control_response""#))
            .and(body_string_contains(r#""session_id":"cse_abc""#))
            .and(body_string_contains(r#""request_id":"req-1""#))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let api_base_url = server.uri();
        tokio::task::spawn_blocking(move || {
            let mut runtime =
                RemoteSessionRuntime::from_credentials("cse_abc", "org-1", credentials(api_base_url))?;
            runtime.connect()?;
            runtime.manager.handle_message(
                r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"initialize"}}"#,
            );
            assert_eq!(runtime.flush_pending_responses()?, 1);
            assert!(runtime.manager.take_pending_responses().is_empty());
            Ok::<_, RemoteError>(())
        })
        .await
        .unwrap()
        .unwrap();
    }

    #[tokio::test]
    async fn runtime_step_polls_control_request_and_posts_response() {
        let server = MockServer::start().await;
        let payload = serde_json::json!({
            "type": "control_request",
            "request_id": "req-init",
            "request": {"subtype": "initialize"}
        });
        let event = serde_json::json!({
            "event_id": "evt-21",
            "sequence_num": 21,
            "payload": payload
        });
        let body = format!("event: client_event\nid: 21\ndata: {event}\n\n");
        Mock::given(method("GET"))
            .and(path("/v2/session_ingress/session/cse_abc/events/stream"))
            .and(header("authorization", "Bearer worker-token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v2/session_ingress/session/cse_abc/events"))
            .and(header("authorization", "Bearer worker-token"))
            .and(body_string_contains(r#""type":"control_response""#))
            .and(body_string_contains(r#""request_id":"req-init""#))
            .and(body_string_contains(r#""subtype":"success""#))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let api_base_url = server.uri();
        let step = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.connect()?;
            runtime.step_once()
        })
        .await
        .unwrap()
        .unwrap();

        assert!(step.events.is_empty());
        assert_eq!(step.flushed_responses, 1);
        assert_eq!(step.last_sequence_num, 21);
    }

    #[tokio::test]
    async fn runtime_step_keeps_pending_response_when_post_fails() {
        let server = MockServer::start().await;
        let payload = serde_json::json!({
            "type": "control_request",
            "request_id": "req-init",
            "request": {"subtype": "initialize"}
        });
        let event = serde_json::json!({
            "event_id": "evt-22",
            "sequence_num": 22,
            "payload": payload
        });
        let body = format!("event: client_event\nid: 22\ndata: {event}\n\n");
        Mock::given(method("GET"))
            .and(path("/v2/session_ingress/session/cse_abc/events/stream"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v2/session_ingress/session/cse_abc/events"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;

        let api_base_url = server.uri();
        let result = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.connect()?;
            let error = runtime.step_once().unwrap_err();
            let pending = runtime.manager.take_pending_responses();
            Ok::<_, RemoteError>((error, pending.len(), runtime.last_sequence_num()))
        })
        .await
        .unwrap()
        .unwrap();

        assert!(matches!(
            result.0,
            RemoteError::ServerError { status: 500, .. }
        ));
        assert_eq!(result.1, 1);
        assert_eq!(result.2, 22);
    }

    #[tokio::test]
    async fn runtime_run_until_idle_polls_multiple_steps_and_stops_idle() {
        let event = serde_json::json!({
            "event_id": "evt-31",
            "sequence_num": 31,
            "payload": {
                "type": "user",
                "uuid": "u31",
                "message": {"content": "hello"}
            }
        });
        let body = format!("event: client_event\nid: 31\ndata: {event}\n\n");
        let server = SequentialSseServer::start(vec![
            SequentialSseResponse::new(200, body),
            SequentialSseResponse::new(200, ""),
            SequentialSseResponse::new(200, ""),
        ]);
        let api_base_url = server.uri();
        let result = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.run_until_idle(RemoteSessionRuntimeRunConfig {
                max_steps: 5,
                max_idle_steps: 2,
                retry_delay: Duration::ZERO,
                max_reconnect_attempts: 0,
                max_duration: None,
            })
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(result.steps, 3);
        assert_eq!(result.stop_reason, RemoteSessionRuntimeStopReason::Idle);
        assert_eq!(result.last_sequence_num, 31);
        assert_eq!(
            result
                .events
                .iter()
                .filter(|event| matches!(event, SessionEvent::UserMessage(_)))
                .count(),
            1
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        assert!(requests[0].contains("GET /v2/session_ingress/session/cse_abc/events/stream "));
        assert!(requests[1].contains("from_sequence_num=31"));
        assert!(
            requests[1]
                .to_ascii_lowercase()
                .contains("last-event-id: 31")
        );
        assert!(requests[2].contains("from_sequence_num=31"));
    }

    #[tokio::test]
    async fn runtime_run_until_idle_reconnects_after_retryable_get_error() {
        let event = serde_json::json!({
            "event_id": "evt-41",
            "sequence_num": 41,
            "payload": {
                "type": "user",
                "uuid": "u41",
                "message": {"content": "after retry"}
            }
        });
        let body = format!("event: client_event\nid: 41\ndata: {event}\n\n");
        let server = SequentialSseServer::start(vec![
            SequentialSseResponse::new(503, ""),
            SequentialSseResponse::new(200, body),
            SequentialSseResponse::new(200, ""),
        ]);
        let api_base_url = server.uri();
        let result = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.run_until_idle(RemoteSessionRuntimeRunConfig {
                max_steps: 3,
                max_idle_steps: 1,
                retry_delay: Duration::ZERO,
                max_reconnect_attempts: 1,
                max_duration: None,
            })
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(result.reconnects, 1);
        assert_eq!(result.stop_reason, RemoteSessionRuntimeStopReason::Idle);
        assert_eq!(result.last_sequence_num, 41);
        assert!(
            result
                .events
                .iter()
                .any(|event| matches!(event, SessionEvent::UserMessage(_)))
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        assert!(requests[0].contains("GET /v2/session_ingress/session/cse_abc/events/stream "));
        assert!(requests[2].contains("from_sequence_num=41"));
        assert!(
            requests[2]
                .to_ascii_lowercase()
                .contains("last-event-id: 41")
        );
    }

    #[tokio::test]
    async fn runtime_run_until_idle_preserves_pending_when_post_retries_exhaust() {
        let server = MockServer::start().await;
        let payload = serde_json::json!({
            "type": "control_request",
            "request_id": "req-loop",
            "request": {"subtype": "initialize"}
        });
        let event = serde_json::json!({
            "event_id": "evt-51",
            "sequence_num": 51,
            "payload": payload
        });
        let body = format!("event: client_event\nid: 51\ndata: {event}\n\n");
        Mock::given(method("GET"))
            .and(path("/v2/session_ingress/session/cse_abc/events/stream"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v2/session_ingress/session/cse_abc/events"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;

        let api_base_url = server.uri();
        let result = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            let error = runtime
                .run_until_idle(RemoteSessionRuntimeRunConfig {
                    max_steps: 2,
                    max_idle_steps: 1,
                    retry_delay: Duration::ZERO,
                    max_reconnect_attempts: 0,
                    max_duration: None,
                })
                .unwrap_err();
            Ok::<_, RemoteError>((
                error,
                runtime.manager.pending_response_count(),
                runtime.last_sequence_num(),
            ))
        })
        .await
        .unwrap()
        .unwrap();

        assert!(matches!(
            result.0,
            RemoteError::ServerError { status: 500, .. }
        ));
        assert_eq!(result.1, 1);
        assert_eq!(result.2, 51);
    }

    #[tokio::test]
    async fn runtime_run_until_idle_does_not_retry_permanent_auth_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/session_ingress/session/cse_abc/events/stream"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;

        let api_base_url = server.uri();
        let error = tokio::task::spawn_blocking(move || {
            let mut runtime = RemoteSessionRuntime::from_credentials(
                "cse_abc",
                "org-1",
                credentials(api_base_url),
            )?;
            runtime.run_until_idle(RemoteSessionRuntimeRunConfig {
                max_steps: 3,
                max_idle_steps: 1,
                retry_delay: Duration::ZERO,
                max_reconnect_attempts: 3,
                max_duration: None,
            })
        })
        .await
        .unwrap()
        .unwrap_err();

        assert!(matches!(error, RemoteError::AuthFailed { .. }));
    }

    struct SequentialSseResponse {
        status: u16,
        body: String,
    }

    impl SequentialSseResponse {
        fn new(status: u16, body: impl Into<String>) -> Self {
            Self {
                status,
                body: body.into(),
            }
        }
    }

    struct SequentialSseServer {
        address: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl SequentialSseServer {
        fn start(responses: Vec<SequentialSseResponse>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let requests_for_thread = requests.clone();
            std::thread::spawn(move || {
                for response in responses {
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    let mut buffer = [0u8; 4096];
                    let read = stream.read(&mut buffer).unwrap_or(0);
                    requests_for_thread
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buffer[..read]).to_string());
                    let reason = if response.status == 200 { "OK" } else { "ERR" };
                    let content_type = if response.status == 200 {
                        "text/event-stream"
                    } else {
                        "text/plain"
                    };
                    let reply = format!(
                        "HTTP/1.1 {} {}\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                        response.status,
                        reason,
                        content_type,
                        response.body.len(),
                        response.body
                    );
                    let _ = stream.write_all(reply.as_bytes());
                }
            });
            Self { address, requests }
        }

        fn uri(&self) -> String {
            format!("http://{}", self.address)
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }
}
