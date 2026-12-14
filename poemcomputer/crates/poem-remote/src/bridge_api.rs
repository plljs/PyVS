//! Bridge API 客户端。
//! 实现远程 Bridge API 的注册、轮询、确认、停止、心跳、归档和重连。
use crate::{RemoteError, network_guard};
use poem_i18n::t_with_params;
use poem_sandbox::NetworkGuard;
use reqwest::blocking::{Client, Response};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Bridge API 固定版本头。
const POEMAI_VERSION: &str = "2023-06-01";
/// environments API beta 头。
const BETA_HEADER: &str = "environments-2025-11-01";

/// Bridge API 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeApiConfig {
    /// API 基础 URL。
    pub base_url: String,
    /// 访问令牌。
    pub access_token: String,
    /// Runner 版本。
    pub runner_version: String,
    /// HTTP 超时。
    pub timeout: Duration,
    /// 可信设备令牌。
    pub trusted_device_token: Option<String>,
}

impl Default for BridgeApiConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            access_token: String::new(),
            runner_version: "1.0.0".to_string(),
            timeout: Duration::from_secs(15),
            trusted_device_token: None,
        }
    }
}

/// Bridge 环境配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeEnvironmentConfig {
    /// 机器名称。
    pub machine_name: String,
    /// 工作目录。
    pub directory: String,
    /// Git 分支。
    pub branch: String,
    /// Git 仓库 URL。
    pub git_repo_url: Option<String>,
    /// 最大会话并发数。
    pub max_sessions: u32,
    /// Worker 类型。
    pub worker_type: String,
    /// Bridge ID。
    pub bridge_id: String,
    /// 复用的环境 ID。
    pub reuse_environment_id: Option<String>,
}

impl Default for BridgeEnvironmentConfig {
    fn default() -> Self {
        Self {
            machine_name: "localhost".to_string(),
            directory: ".".to_string(),
            branch: "main".to_string(),
            git_repo_url: None,
            max_sessions: 32,
            worker_type: "poem_code".to_string(),
            bridge_id: String::new(),
            reuse_environment_id: None,
        }
    }
}

/// 工作响应。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WorkResponse {
    /// 工作 ID。
    pub id: String,
    /// 工作类型。
    pub work_type: String,
    /// 环境 ID。
    pub environment_id: String,
    /// 状态。
    pub state: String,
    /// 会话 ID。
    pub session_id: String,
    /// Secret。
    pub secret: String,
    /// 创建时间。
    pub created_at: String,
}

/// `WorkResponse.data` 结构体。
#[derive(Debug, Deserialize)]
struct WorkData {
    /// 工作数据类型，例如 session 或 healthcheck。
    #[serde(rename = "type")]
    work_type: String,
    /// 会话 ID 或 healthcheck ID。
    id: String,
}

/// 旧 API 返回的原始工作响应。
#[derive(Debug, Deserialize)]
struct WireWorkResponse {
    /// 工作 ID。
    id: String,
    /// 环境 ID。
    environment_id: String,
    /// 状态。
    state: String,
    /// 工作数据。
    data: WorkData,
    /// 工作 secret。
    secret: String,
    /// 创建时间。
    created_at: String,
}

impl From<WireWorkResponse> for WorkResponse {
    /// 将旧版 wire 结构体扁平化为 Rust 公共结构体。
    fn from(value: WireWorkResponse) -> Self {
        Self {
            id: value.id,
            work_type: value.data.work_type,
            environment_id: value.environment_id,
            state: value.state,
            session_id: value.data.id,
            secret: value.secret,
            created_at: value.created_at,
        }
    }
}

/// 注册结果。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RegistrationResult {
    /// 环境 ID。
    pub environment_id: String,
    /// 环境 secret。
    pub environment_secret: String,
}

/// 心跳结果。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HeartbeatResult {
    /// 租约是否已延期。
    pub lease_extended: bool,
    /// 状态。
    pub state: String,
}

/// 权限响应事件记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionResponseRecord {
    /// 会话 ID。
    pub session_id: String,
    /// 权限请求 ID。
    pub request_id: String,
    /// 权限行为。
    pub behavior: String,
}

/// CCR worker 投递确认状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus {
    /// SSE client_event 已被 worker 接收。
    Received,
    /// 事件正在处理中。
    Processing,
    /// 事件已处理完成。
    Processed,
}

impl DeliveryStatus {
    /// 返回 CCR API 使用的 wire 字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Received => "received",
            Self::Processing => "processing",
            Self::Processed => "processed",
        }
    }
}

/// 已发送的 CCR 投递确认记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryAckRecord {
    /// 会话 ID。
    pub session_id: String,
    /// SSE client_event 的 event_id。
    pub event_id: String,
    /// 投递确认状态。
    pub status: DeliveryStatus,
    /// Worker epoch。
    pub worker_epoch: Option<u64>,
}

/// 已发送的 Bridge 会话标题更新记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTitleUpdateRecord {
    /// 会话 ID。
    pub session_id: String,
    /// 会话标题。
    pub title: String,
}

/// Bridge API 客户端操作结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeApiResult<T> {
    /// 成功。
    Ok(T),
    /// 不应重试的致命错误。
    Fatal(RemoteError),
    /// 可重试的错误。
    Retryable(RemoteError),
}

/// OAuth 401 刷新回调。
pub type BridgeAuth401Handler = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Bridge API 客户端。
pub struct BridgeApiClient {
    /// HTTP 客户端。
    http: Client,
    http_ready: bool,
    /// 配置。
    pub config: BridgeApiConfig,
    /// 已注册的环境 ID。
    registered_environment_id: Option<String>,
    /// 环境 secret。
    environment_secret: Option<String>,
    /// 模拟模式的工作队列。
    work_queue: Vec<WorkResponse>,
    /// 已确认的工作 ID。
    acknowledged_work: Vec<String>,
    /// 活跃会话列表。
    active_sessions: Vec<String>,
    /// 已发送的权限响应事件。
    permission_responses: Vec<PermissionResponseRecord>,
    /// 已发送的 CCR 投递确认记录。
    delivery_acks: Vec<DeliveryAckRecord>,
    /// 已发送的标题更新记录。
    title_updates: Vec<SessionTitleUpdateRecord>,
    /// 是否启用测试模拟模式。
    mock_mode: bool,
    /// OAuth 401 刷新回调。
    auth_401_handler: Option<BridgeAuth401Handler>,
    /// OAuth 重试后使用的刷新访问令牌。
    refreshed_access_token: Mutex<Option<String>>,
    network_guard: Option<NetworkGuard>,
}
impl BridgeApiClient {
    /// 创建 Bridge API 客户端?
    pub fn new(config: BridgeApiConfig) -> Self {
        let mut builder = Client::builder()
            .timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback_base_url(&config.base_url) {
            builder = builder.no_proxy();
        }
        let (http, http_ready) = match builder.build() {
            Ok(http) => (http, true),
            Err(_) => (Client::new(), false),
        };
        Self {
            http,
            http_ready,
            config,
            registered_environment_id: None,
            environment_secret: None,
            work_queue: Vec::new(),
            acknowledged_work: Vec::new(),
            active_sessions: Vec::new(),
            permission_responses: Vec::new(),
            delivery_acks: Vec::new(),
            title_updates: Vec::new(),
            mock_mode: false,
            auth_401_handler: None,
            refreshed_access_token: Mutex::new(None),
            network_guard: None,
        }
    }

    /// 注入 Bridge HTTP 请求使用的统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    /// 设置 OAuth 401 刷新回调?
    pub fn with_auth_401_handler(mut self, handler: BridgeAuth401Handler) -> Self {
        self.auth_401_handler = Some(handler);
        self
    }

    /// 替换 OAuth 401 刷新回调?
    pub fn set_auth_401_handler(&mut self, handler: BridgeAuth401Handler) {
        self.auth_401_handler = Some(handler);
    }

    /// 创建测试用内存模?Bridge API 客户端?
    #[cfg(test)]
    pub fn new_mock(config: BridgeApiConfig) -> Self {
        let mut client = Self::new(config);
        client.mock_mode = true;
        client
    }

    /// 当前客户端是否为测试模拟模式?
    pub fn is_mock_mode(&self) -> bool {
        self.mock_mode
    }

    /// 注册 Bridge 环境?
    pub fn register_environment(
        &mut self,
        env_config: &BridgeEnvironmentConfig,
    ) -> BridgeApiResult<RegistrationResult> {
        if self.config.access_token.is_empty() {
            return BridgeApiResult::Fatal(RemoteError::PermissionDenied);
        }

        if !self.mock_mode {
            if let Err(error) = validate_bridge_id(&env_config.bridge_id) {
                return BridgeApiResult::Fatal(error);
            }
            let request = RegisterEnvironmentRequest::from(env_config);
            let response = match self.send_oauth_request(
                "Registration",
                &t_with_params("remote.registerBridgeEnvironmentRequestFailed", &[]),
                |token| {
                    Ok(self
                        .http
                        .post(self.url("/v1/environments/bridge")?)
                        .headers(self.oauth_headers(token)?)
                        .timeout(self.config.timeout)
                        .json(&request))
                },
            ) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
            let result: BridgeApiResult<RegistrationResult> =
                decode_json_response(response, "Registration", false);
            if let BridgeApiResult::Ok(registration) = &result {
                self.registered_environment_id = Some(registration.environment_id.clone());
                self.environment_secret = Some(registration.environment_secret.clone());
            }
            return result;
        }

        let env_id = env_config
            .reuse_environment_id
            .clone()
            .unwrap_or_else(|| format!("env-{}", env_config.bridge_id));
        let env_secret = format!("secret-{}", env_id);

        self.registered_environment_id = Some(env_id.clone());
        self.environment_secret = Some(env_secret.clone());

        BridgeApiResult::Ok(RegistrationResult {
            environment_id: env_id,
            environment_secret: env_secret,
        })
    }

    /// 轮询工作?
    pub fn poll_for_work(
        &self,
        environment_id: &str,
        _signal: Option<&()>,
    ) -> BridgeApiResult<Option<WorkResponse>> {
        if !self.mock_mode {
            if let Err(error) = validate_bridge_id(environment_id) {
                return BridgeApiResult::Fatal(error);
            }
            let secret = match self.environment_secret.as_deref() {
                Some(secret) => secret,
                None => {
                    return BridgeApiResult::Fatal(RemoteError::AuthFailed {
                        reason: "poll before register: missing environment secret".to_string(),
                    });
                }
            };
            let response = match self
                .http
                .get(
                    match self.url(&format!("/v1/environments/{environment_id}/work/poll")) {
                        Ok(url) => url,
                        Err(error) => return BridgeApiResult::Fatal(error),
                    },
                )
                .headers(match self.auth_headers(secret) {
                    Ok(headers) => headers,
                    Err(error) => return BridgeApiResult::Fatal(error),
                })
                .timeout(Duration::from_secs(10))
                .send()
            {
                Ok(response) => response,
                Err(error) => {
                    return retryable_connection_error(
                        &t_with_params("remote.pollBridgeWorkRequestFailed", &[]),
                        error,
                    );
                }
            };
            return decode_optional_work_response(response, "Poll");
        }
        if self.registered_environment_id.as_deref() != Some(environment_id) {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "environment ID mismatch".to_string(),
            });
        }

        BridgeApiResult::Ok(self.work_queue.first().cloned())
    }

    /// 确认工作?
    pub fn acknowledge_work(
        &mut self,
        environment_id: &str,
        work_id: &str,
        session_token: &str,
    ) -> BridgeApiResult<()> {
        if !self.mock_mode {
            if let Err(error) =
                validate_bridge_id(environment_id).and_then(|_| validate_bridge_id(work_id))
            {
                return BridgeApiResult::Fatal(error);
            }
            let response = match self
                .http
                .post(
                    match self.url(&format!(
                        "/v1/environments/{environment_id}/work/{work_id}/ack"
                    )) {
                        Ok(url) => url,
                        Err(error) => return BridgeApiResult::Fatal(error),
                    },
                )
                .headers(match self.auth_headers(session_token) {
                    Ok(headers) => headers,
                    Err(error) => return BridgeApiResult::Fatal(error),
                })
                .timeout(Duration::from_secs(10))
                .json(&serde_json::json!({}))
                .send()
            {
                Ok(response) => response,
                Err(error) => {
                    return retryable_connection_error(
                        &t_with_params("remote.acknowledgeBridgeWorkRequestFailed", &[]),
                        error,
                    );
                }
            };
            return decode_empty_response(response, "Acknowledge", false);
        }
        if self.registered_environment_id.as_deref() != Some(environment_id) {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "environment ID mismatch".to_string(),
            });
        }

        self.acknowledged_work.push(work_id.to_string());
        self.active_sessions.push(session_token.to_string());
        BridgeApiResult::Ok(())
    }

    /// 停止工作?
    pub fn stop_work(
        &self,
        environment_id: &str,
        work_id: &str,
        force: bool,
    ) -> BridgeApiResult<()> {
        if !self.mock_mode {
            if let Err(error) =
                validate_bridge_id(environment_id).and_then(|_| validate_bridge_id(work_id))
            {
                return BridgeApiResult::Fatal(error);
            }
            let body = serde_json::json!({ "force": force });
            let path = format!("/v1/environments/{environment_id}/work/{work_id}/stop");
            let response = match self.send_oauth_request(
                "StopWork",
                &t_with_params("remote.stopBridgeWorkRequestFailed", &[]),
                |token| {
                    Ok(self
                        .http
                        .post(self.url(&path)?)
                        .headers(self.oauth_headers(token)?)
                        .timeout(Duration::from_secs(10))
                        .json(&body))
                },
            ) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
            return decode_empty_response(response, "StopWork", false);
        }
        if self.registered_environment_id.as_deref() != Some(environment_id) {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "environment ID mismatch".to_string(),
            });
        }

        if work_id.is_empty() {
            return BridgeApiResult::Retryable(RemoteError::InvalidInput {
                reason: t_with_params("remote.workIdCannotBeEmpty", &[]),
            });
        }

        BridgeApiResult::Ok(())
    }

    /// 发送心跳?
    pub fn heartbeat_work(
        &self,
        environment_id: &str,
        work_id: &str,
        session_token: &str,
    ) -> BridgeApiResult<HeartbeatResult> {
        if !self.mock_mode {
            if let Err(error) =
                validate_bridge_id(environment_id).and_then(|_| validate_bridge_id(work_id))
            {
                return BridgeApiResult::Fatal(error);
            }
            let response = match self
                .http
                .post(
                    match self.url(&format!(
                        "/v1/environments/{environment_id}/work/{work_id}/heartbeat"
                    )) {
                        Ok(url) => url,
                        Err(error) => return BridgeApiResult::Fatal(error),
                    },
                )
                .headers(match self.auth_headers(session_token) {
                    Ok(headers) => headers,
                    Err(error) => return BridgeApiResult::Fatal(error),
                })
                .timeout(Duration::from_secs(10))
                .json(&serde_json::json!({}))
                .send()
            {
                Ok(response) => response,
                Err(error) => {
                    return retryable_connection_error(
                        "send Bridge heartbeat request failed",
                        error,
                    );
                }
            };
            return decode_json_response(response, "Heartbeat", false);
        }
        if self.registered_environment_id.as_deref() != Some(environment_id) {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "environment ID mismatch".to_string(),
            });
        }

        BridgeApiResult::Ok(HeartbeatResult {
            lease_extended: true,
            state: "active".to_string(),
        })
    }

    /// 注销环境?
    pub fn deregister_environment(&mut self, environment_id: &str) -> BridgeApiResult<()> {
        if !self.mock_mode {
            if let Err(error) = validate_bridge_id(environment_id) {
                return BridgeApiResult::Fatal(error);
            }
            let path = format!("/v1/environments/bridge/{environment_id}");
            let response = match self.send_oauth_request(
                "Deregister",
                &t_with_params("remote.deregisterBridgeEnvironmentRequestFailed", &[]),
                |token| {
                    Ok(self
                        .http
                        .delete(self.url(&path)?)
                        .headers(self.oauth_headers(token)?)
                        .timeout(Duration::from_secs(10)))
                },
            ) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
            let result = decode_empty_response(response, "Deregister", false);
            if matches!(result, BridgeApiResult::Ok(())) {
                self.registered_environment_id = None;
                self.environment_secret = None;
            }
            return result;
        }
        if self.registered_environment_id.as_deref() != Some(environment_id) {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "environment ID mismatch".to_string(),
            });
        }

        self.registered_environment_id = None;
        self.environment_secret = None;
        BridgeApiResult::Ok(())
    }

    /// 归档会话?
    pub fn archive_session(&mut self, session_id: &str) -> BridgeApiResult<()> {
        if !self.mock_mode {
            if let Err(error) = validate_bridge_id(session_id) {
                return BridgeApiResult::Fatal(error);
            }
            let compat_session_id = to_compat_session_id(session_id);
            let body = serde_json::json!({});
            let path = format!("/v1/sessions/{compat_session_id}/archive");
            let response = match self.send_oauth_request(
                "ArchiveSession",
                "archive Bridge session request failed",
                |token| {
                    Ok(self
                        .http
                        .post(self.url(&path)?)
                        .headers(self.oauth_headers(token)?)
                        .timeout(Duration::from_secs(10))
                        .json(&body))
                },
            ) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
            let result = decode_empty_response(response, "ArchiveSession", true);
            if matches!(result, BridgeApiResult::Ok(())) {
                self.active_sessions
                    .retain(|session| session != session_id && session != &compat_session_id);
            }
            return result;
        }
        self.active_sessions.retain(|s| s != session_id);
        BridgeApiResult::Ok(())
    }

    /// 重连会话?
    pub fn reconnect_session(&self, environment_id: &str, session_id: &str) -> BridgeApiResult<()> {
        if !self.mock_mode {
            if let Err(error) =
                validate_bridge_id(environment_id).and_then(|_| validate_bridge_id(session_id))
            {
                return BridgeApiResult::Fatal(error);
            }
            let infra_session_id = to_infra_session_id(session_id);
            let body = serde_json::json!({ "session_id": infra_session_id });
            let path = format!("/v1/environments/{environment_id}/bridge/reconnect");
            let response = match self.send_oauth_request(
                "ReconnectSession",
                "reconnect Bridge session request failed",
                |token| {
                    Ok(self
                        .http
                        .post(self.url(&path)?)
                        .headers(self.oauth_headers(token)?)
                        .timeout(Duration::from_secs(10))
                        .json(&body))
                },
            ) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
            return decode_empty_response(response, "ReconnectSession", false);
        }
        if self.registered_environment_id.as_deref() != Some(environment_id) {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "environment ID mismatch".to_string(),
            });
        }

        if session_id.is_empty() {
            return BridgeApiResult::Retryable(RemoteError::InvalidInput {
                reason: "session ID must not be empty".to_string(),
            });
        }

        BridgeApiResult::Ok(())
    }

    /// 更新 Bridge 会话标题?    
    ///
    /// 对齐 TS `updateBridgeSessionTitle`：调?`/v1/sessions/{id}` ?PATCH，body ?    
    /// `{ title }`，并?v2 `cse_*` 会话 ID 转成 compat gateway 接受?`session_*`?    
    /// 调用方决定是否吞掉错误；本方法不伪造真?HTTP 成功?
    pub fn update_session_title(&mut self, session_id: &str, title: &str) -> BridgeApiResult<()> {
        if let Err(error) = validate_bridge_id(session_id) {
            return BridgeApiResult::Fatal(error);
        }
        let trimmed_title = title.trim();
        if trimmed_title.is_empty() {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "Bridge session title must not be empty".to_string(),
            });
        }
        if !self.mock_mode {
            let compat_session_id = to_compat_session_id(session_id);
            let body = SessionTitleUpdateRequest {
                title: trimmed_title,
            };
            let path = format!("/v1/sessions/{compat_session_id}");
            let response = match self.send_oauth_request(
                "UpdateSessionTitle",
                "update Bridge session title request failed",
                |token| {
                    Ok(self
                        .http
                        .patch(self.url(&path)?)
                        .headers(self.oauth_headers(token)?)
                        .timeout(Duration::from_secs(10))
                        .json(&body))
                },
            ) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
            return decode_empty_response(response, "UpdateSessionTitle", false);
        }
        self.title_updates.push(SessionTitleUpdateRecord {
            session_id: session_id.to_string(),
            title: trimmed_title.to_string(),
        });
        BridgeApiResult::Ok(())
    }

    /// 发?CCR worker delivery ack?    
    ///
    /// TS `CCRClient.reportDelivery` 在收到每?SSE `client_event` 后，会通过
    /// `/worker/events/delivery` 批量上报 `worker_epoch`、`event_id` 和状态。该旧方?    
    /// 保持兼容，适用于尚未接?epoch 的调用方；新调用方应使用
    /// `send_delivery_ack_batch`?
    pub fn send_delivery_ack(
        &mut self,
        session_id: &str,
        event_id: &str,
        status: DeliveryStatus,
        session_token: &str,
    ) -> BridgeApiResult<()> {
        self.send_delivery_ack_batch(session_id, None, &[(event_id, status)], session_token)
    }

    /// 发?CCR worker delivery ack 批次?    
    ///
    /// 对齐 TS `CCRClient.deliveryUploader`?    
    /// `POST /v1/code/sessions/{session_id}/worker/events/delivery`，请求体?    
    /// `{ worker_epoch, updates: [{ event_id, status }] }`。真?HTTP 路径不会伪造成功；
    /// mock 模式只记录请求形状用于本地验证?
    pub fn send_delivery_ack_batch(
        &mut self,
        session_id: &str,
        worker_epoch: Option<u64>,
        updates: &[(&str, DeliveryStatus)],
        session_token: &str,
    ) -> BridgeApiResult<()> {
        if let Err(error) = validate_delivery_ack_batch_params(session_id, updates, session_token) {
            return BridgeApiResult::Fatal(error);
        }
        if !self.mock_mode {
            let infra_session_id = to_infra_session_id(session_id);
            let batch = DeliveryAckBatch {
                worker_epoch,
                updates: updates
                    .iter()
                    .map(|(event_id, status)| DeliveryAckUpdate {
                        event_id,
                        status: status.as_str(),
                    })
                    .collect(),
            };
            let response = match self
                .http
                .post(
                    match self.url(&format!(
                        "/v1/code/sessions/{infra_session_id}/worker/events/delivery"
                    )) {
                        Ok(url) => url,
                        Err(error) => return BridgeApiResult::Fatal(error),
                    },
                )
                .headers(match self.auth_headers(session_token) {
                    Ok(headers) => headers,
                    Err(error) => return BridgeApiResult::Fatal(error),
                })
                .timeout(Duration::from_secs(10))
                .json(&batch)
                .send()
            {
                Ok(response) => response,
                Err(error) => {
                    return retryable_connection_error(
                        "send CCR delivery ack request failed",
                        error,
                    );
                }
            };
            return decode_empty_response(response, "SendDeliveryAck", false);
        }
        self.delivery_acks
            .extend(updates.iter().map(|(event_id, status)| DeliveryAckRecord {
                session_id: session_id.to_string(),
                event_id: (*event_id).to_string(),
                status: *status,
                worker_epoch,
            }));
        BridgeApiResult::Ok(())
    }

    /// 发送权限响应事件?
    pub fn send_permission_response(
        &mut self,
        session_id: &str,
        request_id: &str,
        behavior: &str,
        session_token: &str,
    ) -> BridgeApiResult<()> {
        if let Err(error) =
            validate_permission_response_params(session_id, request_id, behavior, session_token)
        {
            return BridgeApiResult::Fatal(error);
        }
        if !self.mock_mode {
            let compat_session_id = to_compat_session_id(session_id);
            let event = PermissionResponseBatch {
                events: vec![PermissionResponseEvent {
                    event_type: "control_response",
                    response: PermissionResponsePayload {
                        subtype: "success",
                        request_id,
                        response: PermissionDecision { behavior },
                    },
                }],
            };
            let response = match self
                .http
                .post(
                    match self.url(&format!("/v1/sessions/{compat_session_id}/events")) {
                        Ok(url) => url,
                        Err(error) => return BridgeApiResult::Fatal(error),
                    },
                )
                .headers(match self.auth_headers(session_token) {
                    Ok(headers) => headers,
                    Err(error) => return BridgeApiResult::Fatal(error),
                })
                .timeout(Duration::from_secs(10))
                .json(&event)
                .send()
            {
                Ok(response) => response,
                Err(error) => {
                    return retryable_connection_error(
                        "send permission response event request failed",
                        error,
                    );
                }
            };
            return decode_empty_response(response, "SendPermissionResponseEvent", false);
        }
        self.permission_responses.push(PermissionResponseRecord {
            session_id: session_id.to_string(),
            request_id: request_id.to_string(),
            behavior: behavior.to_string(),
        });
        BridgeApiResult::Ok(())
    }

    /// 发送跨会话事件到目标会话。
    ///
    /// 与 `send_permission_response` 不同，此方法发送任意 JSON 事件，
    /// 用于跨会话消息传递（如 `send_message` 事件）。
    pub fn send_session_event(
        &mut self,
        session_id: &str,
        event_type: &str,
        event_payload: &serde_json::Value,
    ) -> BridgeApiResult<()> {
        if let Err(error) = validate_bridge_id(session_id) {
            return BridgeApiResult::Fatal(error);
        }
        if event_type.is_empty() {
            return BridgeApiResult::Fatal(RemoteError::InvalidInput {
                reason: "session event type must not be empty".to_string(),
            });
        }

        if !self.mock_mode {
            let compat_session_id = to_compat_session_id(session_id);
            let body = serde_json::json!({
                "events": [{
                    "type": event_type,
                    "payload": event_payload,
                }]
            });
            let response = match self
                .http
                .post(
                    match self.url(&format!("/v1/sessions/{compat_session_id}/events")) {
                        Ok(url) => url,
                        Err(error) => return BridgeApiResult::Fatal(error),
                    },
                )
                .headers(match self.auth_headers(&self.config.access_token) {
                    Ok(headers) => headers,
                    Err(error) => return BridgeApiResult::Fatal(error),
                })
                .timeout(Duration::from_secs(10))
                .json(&body)
                .send()
            {
                Ok(response) => response,
                Err(error) => {
                    return retryable_connection_error("send session event request failed", error);
                }
            };
            return decode_empty_response(response, "SendSessionEvent", false);
        }
        // Mock mode: 记录事件
        self.permission_responses.push(PermissionResponseRecord {
            session_id: session_id.to_string(),
            request_id: format!("event_{event_type}"),
            behavior: event_payload.to_string(),
        });
        BridgeApiResult::Ok(())
    }

    // --- 测试辅助方法 ---

    /// 添加模拟工作项（测试用）。
    pub fn enqueue_work(&mut self, work: WorkResponse) {
        self.work_queue.push(work);
    }

    /// 获取已确认的工作 ID 列表。
    pub fn acknowledged_work(&self) -> &[String] {
        &self.acknowledged_work
    }

    /// 获取活跃会话列表。
    pub fn active_sessions(&self) -> &[String] {
        &self.active_sessions
    }

    /// 获取已发送的权限响应事件。
    pub fn permission_responses(&self) -> &[PermissionResponseRecord] {
        &self.permission_responses
    }

    /// 获取已发送的 CCR 投递确认。
    pub fn delivery_acks(&self) -> &[DeliveryAckRecord] {
        &self.delivery_acks
    }

    /// 获取已发送的模拟标题更新。
    pub fn title_updates(&self) -> &[SessionTitleUpdateRecord] {
        &self.title_updates
    }

    /// 获取已注册的环境 ID。
    pub fn registered_environment_id(&self) -> Option<&str> {
        self.registered_environment_id.as_deref()
    }

    /// 恢复已注册环境凭据。
    ///
    /// `environment_id` 是已注册环境 ID；`environment_secret` 是 register 返回的环境
    /// secret。函数只更新客户端内存状态，不发起网络请求，用于 CLI 重启后继续 poll。
    pub fn restore_environment_credentials(
        &mut self,
        environment_id: impl Into<String>,
        environment_secret: impl Into<String>,
    ) -> BridgeApiResult<()> {
        let environment_id = environment_id.into();
        let environment_secret = environment_secret.into();
        if let Err(error) = validate_bridge_id(&environment_id) {
            return BridgeApiResult::Fatal(error);
        }
        if environment_secret.trim().is_empty() {
            return BridgeApiResult::Fatal(RemoteError::AuthFailed {
                reason: "Bridge environment secret must not be empty".to_string(),
            });
        }
        self.registered_environment_id = Some(environment_id);
        self.environment_secret = Some(environment_secret);
        BridgeApiResult::Ok(())
    }

    /// 拼接 Bridge API URL。
    fn url(&self, path: &str) -> Result<String, RemoteError> {
        if !self.http_ready {
            return Err(RemoteError::ConnectionFailed {
                reason: t_with_params("remote.createBridgeHttpClientFailed", &[]),
            });
        }
        validate_bridge_base_url(&self.config.base_url)?;
        let url = format!("{}{}", self.config.base_url.trim_end_matches('/'), path);
        network_guard::check_url(self.network_guard.as_ref(), &url, "Bridge API")?;
        Ok(url)
    }

    /// 发送 OAuth 请求，并按旧 TS `withOAuthRetry` 语义在 401 后最多刷新重试一次。
    fn send_oauth_request<F>(
        &self,
        _context: &str,
        request_error_context: &str,
        mut build: F,
    ) -> BridgeApiResult<Response>
    where
        F: FnMut(&str) -> Result<reqwest::blocking::RequestBuilder, RemoteError>,
    {
        let access_token = self.current_oauth_access_token();
        let response =
            match self.send_built_oauth_request(&access_token, request_error_context, &mut build) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
        if response.status().as_u16() != 401 {
            return BridgeApiResult::Ok(response);
        }

        let Some(handler) = &self.auth_401_handler else {
            return BridgeApiResult::Ok(response);
        };
        let Some(new_token) = handler(&access_token) else {
            return BridgeApiResult::Ok(response);
        };
        if new_token.trim().is_empty() {
            return BridgeApiResult::Ok(response);
        }

        self.store_refreshed_oauth_access_token(new_token.clone());
        let retry_response =
            match self.send_built_oauth_request(&new_token, request_error_context, &mut build) {
                BridgeApiResult::Ok(response) => response,
                BridgeApiResult::Fatal(error) => return BridgeApiResult::Fatal(error),
                BridgeApiResult::Retryable(error) => return BridgeApiResult::Retryable(error),
            };
        if retry_response.status().as_u16() == 401 {
            return BridgeApiResult::Ok(response);
        }
        BridgeApiResult::Ok(retry_response)
    }

    fn send_built_oauth_request<F>(
        &self,
        token: &str,
        request_error_context: &str,
        build: &mut F,
    ) -> BridgeApiResult<Response>
    where
        F: FnMut(&str) -> Result<reqwest::blocking::RequestBuilder, RemoteError>,
    {
        let builder = match build(token) {
            Ok(builder) => builder,
            Err(error) => return BridgeApiResult::Fatal(error),
        };
        match builder.send() {
            Ok(response) => BridgeApiResult::Ok(response),
            Err(error) => retryable_connection_error(request_error_context, error),
        }
    }

    fn current_oauth_access_token(&self) -> String {
        self.refreshed_access_token
            .lock()
            .ok()
            .and_then(|token| token.clone())
            .unwrap_or_else(|| self.config.access_token.clone())
    }

    fn store_refreshed_oauth_access_token(&self, token: String) {
        if let Ok(mut current) = self.refreshed_access_token.lock() {
            *current = Some(token);
        }
    }

    /// 构造 OAuth 认证头。
    fn oauth_headers(&self, token: &str) -> Result<HeaderMap, RemoteError> {
        self.auth_headers(token)
    }

    /// 构造旧 Bridge API 所需的统一请求头。
    fn auth_headers(&self, token: &str) -> Result<HeaderMap, RemoteError> {
        if token.trim().is_empty() {
            return Err(RemoteError::AuthFailed {
                reason: "Bridge API token must not be empty".to_string(),
            });
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                RemoteError::InvalidInput {
                    reason: "Bridge API token contains invalid header characters".to_string(),
                }
            })?,
        );
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            HeaderName::from_static("poemai-version"),
            HeaderValue::from_static(POEMAI_VERSION),
        );
        headers.insert(
            HeaderName::from_static("poemai-beta"),
            HeaderValue::from_static(BETA_HEADER),
        );
        headers.insert(
            HeaderName::from_static("x-environment-runner-version"),
            HeaderValue::from_str(&self.config.runner_version).map_err(|_| {
                RemoteError::InvalidInput {
                    reason: "runner version contains invalid header characters".to_string(),
                }
            })?,
        );
        if let Some(device_token) = self.config.trusted_device_token.as_deref()
            && !device_token.trim().is_empty()
        {
            headers.insert(
                HeaderName::from_static("x-trusted-device-token"),
                HeaderValue::from_str(device_token).map_err(|_| RemoteError::InvalidInput {
                    reason: "trusted device token contains invalid header characters".to_string(),
                })?,
            );
        }
        Ok(headers)
    }
}

fn is_loopback_base_url(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

/// 注册环境请求体。
#[derive(Debug, Serialize)]
struct RegisterEnvironmentRequest<'a> {
    /// 机器名称。
    machine_name: &'a str,
    /// 工作目录。
    directory: &'a str,
    /// Git 分支。
    branch: &'a str,
    /// Git 仓库 URL。
    git_repo_url: Option<&'a str>,
    /// 最大会话数。
    max_sessions: u32,
    /// 元数据。
    metadata: RegisterEnvironmentMetadata<'a>,
    /// 复用的环境 ID。
    #[serde(skip_serializing_if = "Option::is_none")]
    environment_id: Option<&'a str>,
}

impl<'a> From<&'a BridgeEnvironmentConfig> for RegisterEnvironmentRequest<'a> {
    /// 从 Rust 配置构建 Bridge API 请求体。
    fn from(value: &'a BridgeEnvironmentConfig) -> Self {
        Self {
            machine_name: &value.machine_name,
            directory: &value.directory,
            branch: &value.branch,
            git_repo_url: value.git_repo_url.as_deref(),
            max_sessions: value.max_sessions,
            metadata: RegisterEnvironmentMetadata {
                worker_type: &value.worker_type,
            },
            environment_id: value.reuse_environment_id.as_deref(),
        }
    }
}

/// 注册环境元数据。
#[derive(Debug, Serialize)]
struct RegisterEnvironmentMetadata<'a> {
    /// Worker 类型。
    worker_type: &'a str,
}

/// Bridge 会话标题更新请求体。
#[derive(Debug, Serialize)]
struct SessionTitleUpdateRequest<'a> {
    /// 新会话标题。
    title: &'a str,
}

/// 权限响应事件批次。
#[derive(Debug, Serialize)]
struct PermissionResponseBatch<'a> {
    /// 事件列表。
    events: Vec<PermissionResponseEvent<'a>>,
}

/// 权限响应事件。
#[derive(Debug, Serialize)]
struct PermissionResponseEvent<'a> {
    /// 事件类型。
    #[serde(rename = "type")]
    event_type: &'a str,
    /// 响应负载。
    response: PermissionResponsePayload<'a>,
}

/// 权限响应负载。
#[derive(Debug, Serialize)]
struct PermissionResponsePayload<'a> {
    /// SDK 控制响应子类型。
    subtype: &'a str,
    /// 权限请求 ID。
    request_id: &'a str,
    /// 权限决策。
    response: PermissionDecision<'a>,
}

/// 权限决策。
#[derive(Debug, Serialize)]
struct PermissionDecision<'a> {
    /// 旧协议行为值，例如 allow/deny。
    behavior: &'a str,
}

/// CCR 投递确认批次请求体。
#[derive(Debug, Serialize)]
struct DeliveryAckBatch<'a> {
    /// 工作器纪元；TS `CCRClient` 始终携带此字段，但旧调用方可能省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    worker_epoch: Option<u64>,
    /// 投递状态更新列表。
    updates: Vec<DeliveryAckUpdate<'a>>,
}

/// 单条 CCR 投递确认。
#[derive(Debug, Serialize)]
struct DeliveryAckUpdate<'a> {
    /// SSE client_event 的 event_id。
    event_id: &'a str,
    /// 投递状态。
    status: &'a str,
}

/// 校验 Bridge API `base_url` 是否已配置且不是占位符。
fn validate_bridge_base_url(base_url: &str) -> Result<(), RemoteError> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: "Bridge API base_url is not configured. Set POEMAI_BASE_URL or pass an explicit base_url when creating BridgeApiConfig.".to_string(),
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("api.example.com") {
        return Err(RemoteError::InvalidInput {
            reason: format!(
                "Bridge API base_url must not use placeholder host (got {trimmed}). Configure the real PoemAI API base URL."
            ),
        });
    }
    reqwest::Url::parse(trimmed).map_err(|error| RemoteError::InvalidInput {
        reason: format!("Bridge API base_url is not a valid URL ({trimmed}): {error}"),
    })?;
    Ok(())
}

/// 验证 Bridge ID 是否安全?
///
/// 仅允许字母、数字、下划线和连字符。
fn validate_bridge_id(id: &str) -> Result<(), RemoteError> {
    if id.is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: "Bridge ID must not be empty".to_string(),
        });
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(RemoteError::InvalidInput {
            reason: "Bridge ID contains unsafe characters".to_string(),
        });
    }
    Ok(())
}

/// 将 `cse_*` 转为 v1 兼容 API 使用的 `session_*`。
///
/// 对齐 TS `bridge/sessionIdCompat.ts::toCompatSessionId` 默认启用行为。
fn to_compat_session_id(id: &str) -> String {
    id.strip_prefix("cse_")
        .map(|rest| format!("session_{rest}"))
        .unwrap_or_else(|| id.to_string())
}

/// 将 `session_*` 转为基础设施/worker API 使用的 `cse_*`。
///
/// 对齐 TS `bridge/sessionIdCompat.ts::toInfraSessionId`。
fn to_infra_session_id(id: &str) -> String {
    id.strip_prefix("session_")
        .map(|rest| format!("cse_{rest}"))
        .unwrap_or_else(|| id.to_string())
}

fn validate_delivery_ack_batch_params(
    session_id: &str,
    updates: &[(&str, DeliveryStatus)],
    session_token: &str,
) -> Result<(), RemoteError> {
    validate_bridge_id(session_id)?;
    if updates.is_empty() {
        return Err(RemoteError::InvalidInput {
            reason: "CCR delivery ack updates must not be empty".to_string(),
        });
    }
    for (event_id, _) in updates {
        validate_bridge_id(event_id)?;
    }
    if session_token.trim().is_empty() {
        return Err(RemoteError::AuthFailed {
            reason: "CCR delivery ack session token must not be empty".to_string(),
        });
    }
    Ok(())
}

fn validate_permission_response_params(
    session_id: &str,
    request_id: &str,
    behavior: &str,
    session_token: &str,
) -> Result<(), RemoteError> {
    validate_bridge_id(session_id)?;
    validate_bridge_id(request_id)?;
    if !matches!(behavior, "allow" | "deny") {
        return Err(RemoteError::InvalidInput {
            reason: "permission response behavior must be allow or deny".to_string(),
        });
    }
    if session_token.trim().is_empty() {
        return Err(RemoteError::AuthFailed {
            reason: "permission response session token must not be empty".to_string(),
        });
    }
    Ok(())
}

/// 解码 JSON 成功响应。
fn decode_json_response<T>(
    response: Response,
    context: &str,
    accept_conflict: bool,
) -> BridgeApiResult<T>
where
    T: for<'de> Deserialize<'de>,
{
    let status = response.status().as_u16();
    if is_success_status(status) {
        return match response.json::<T>() {
            Ok(value) => BridgeApiResult::Ok(value),
            Err(error) => BridgeApiResult::Fatal(RemoteError::ConnectionFailed {
                reason: format!("{context}: failed to parse Bridge API response: {error}"),
            }),
        };
    }
    map_bridge_status(
        status,
        extract_error_body(response),
        context,
        accept_conflict,
    )
}

/// Decode an empty success response.
fn decode_empty_response(
    response: Response,
    context: &str,
    accept_conflict: bool,
) -> BridgeApiResult<()> {
    let status = response.status().as_u16();
    if is_success_status(status) || (accept_conflict && status == 409) {
        return BridgeApiResult::Ok(());
    }
    map_bridge_status(
        status,
        extract_error_body(response),
        context,
        accept_conflict,
    )
}

/// 解码轮询响应，将空正文或 `null` 视为无工作。
fn decode_optional_work_response(
    response: Response,
    context: &str,
) -> BridgeApiResult<Option<WorkResponse>> {
    let status = response.status().as_u16();
    if !is_success_status(status) {
        return map_bridge_status(status, extract_error_body(response), context, false);
    }

    let bytes = match response.bytes() {
        Ok(bytes) => bytes,
        Err(error) => {
            return BridgeApiResult::Retryable(RemoteError::ConnectionFailed {
                reason: format!("{context}: failed to read poll response: {error}"),
            });
        }
    };
    if bytes.is_empty() || bytes.as_ref() == b"null" {
        return BridgeApiResult::Ok(None);
    }

    match serde_json::from_slice::<WireWorkResponse>(&bytes) {
        Ok(work) => BridgeApiResult::Ok(Some(work.into())),
        Err(error) => BridgeApiResult::Fatal(RemoteError::ConnectionFailed {
            reason: format!("{context}: failed to parse poll work response: {error}"),
        }),
    }
}

/// Determine whether a Bridge API status is successful.
fn is_success_status(status: u16) -> bool {
    status == 200 || status == 204
}

/// Map a request error to a retryable connection error.
fn retryable_connection_error<T>(context: &str, error: reqwest::Error) -> BridgeApiResult<T> {
    BridgeApiResult::Retryable(RemoteError::ConnectionFailed {
        reason: format!("{context}: {error}"),
    })
}

/// Fields from Bridge API error responses that affect TS `handleErrorStatus` classification.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BridgeErrorBody {
    /// Human-readable error details.
    detail: Option<String>,
    /// 服务器错误类型，例如 `environment_expired`。
    error_type: Option<String>,
}

/// Extract server error details and error type.
fn extract_error_body(response: Response) -> BridgeErrorBody {
    let text = match response.text() {
        Ok(text) => text,
        Err(_) => return BridgeErrorBody::default(),
    };
    if text.trim().is_empty() {
        return BridgeErrorBody::default();
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
        let error_type = value
            .get("error")
            .and_then(|value| value.as_object())
            .and_then(|error| error.get("type"))
            .and_then(|value| value.as_str())
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string);
        for key in ["detail", "message", "error"] {
            if let Some(detail) = value.get(key).and_then(|value| value.as_str())
                && !detail.trim().is_empty()
            {
                return BridgeErrorBody {
                    detail: Some(detail.to_string()),
                    error_type,
                };
            }
        }
        return BridgeErrorBody {
            detail: None,
            error_type,
        };
    }
    BridgeErrorBody {
        detail: Some(text),
        error_type: None,
    }
}

/// Map TS `handleErrorStatus` fatal/retryable semantics.
fn map_bridge_status<T>(
    status: u16,
    error: BridgeErrorBody,
    context: &str,
    _accept_conflict: bool,
) -> BridgeApiResult<T> {
    let detail = error.detail;
    match status {
        401 => BridgeApiResult::Fatal(RemoteError::AuthFailed {
            reason: format!(
                "{context}: Authentication failed (401){}",
                detail_suffix(&detail)
            ),
        }),
        403 if is_expired_error_type(error.error_type.as_deref()) => {
            BridgeApiResult::Fatal(RemoteError::ServerError {
                status,
                message: "Remote Control session has expired. Please restart with 'poem remote-control' or /remote-control.".to_string(),
            })
        }
        403 => BridgeApiResult::Fatal(RemoteError::ServerError {
            status,
            message: format!(
                "{context}: Access denied (403){}. Check your organization permissions.",
                detail_suffix(&detail)
            ),
        }),
        404 => BridgeApiResult::Fatal(RemoteError::ServerError {
            status,
            message: detail.unwrap_or_else(|| format!("{context}: Not found (404)")),
        }),
        410 => BridgeApiResult::Fatal(RemoteError::ServerError {
            status,
            message: detail.unwrap_or_else(|| {
                "Remote Control session has expired. Please restart.".to_string()
            }),
        }),
        429 => BridgeApiResult::Retryable(RemoteError::ServerError {
            status,
            message: format!("{context}: Rate limited (429)"),
        }),
        408 | 504 => BridgeApiResult::Retryable(RemoteError::TimedOut),
        _ => BridgeApiResult::Retryable(RemoteError::ServerError {
            status,
            message: detail.unwrap_or_else(|| format!("{context}: HTTP {status}")),
        }),
    }
}

/// Check whether the error type indicates an expired Remote Control session/environment.
fn is_expired_error_type(error_type: Option<&str>) -> bool {
    error_type
        .map(|value| value.contains("expired") || value.contains("lifetime"))
        .unwrap_or(false)
}

/// Return whether a Bridge 403 matches TS `isSuppressible403` suppressible permission errors.
///
/// 内部辅助函数，用于判断是否可抑制的权限错误。
#[cfg(test)]
fn is_suppressible_403(error: &RemoteError) -> bool {
    match error {
        RemoteError::ServerError {
            status: 403,
            message,
        } => message.contains("external_poll_sessions") || message.contains("environments:manage"),
        _ => false,
    }
}

/// Format optional error detail text.
fn detail_suffix(detail: &Option<String>) -> String {
    detail
        .as_ref()
        .map(|value| format!(": {value}"))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_sandbox::{NetworkGuard, NetworkPermission};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn default_api_config() -> BridgeApiConfig {
        BridgeApiConfig {
            access_token: "test-token".to_string(),
            ..Default::default()
        }
    }

    fn server_api_config(server: &MockServer) -> BridgeApiConfig {
        BridgeApiConfig {
            base_url: server.uri(),
            access_token: "test-token".to_string(),
            runner_version: "2.3.4".to_string(),
            timeout: Duration::from_secs(5),
            trusted_device_token: Some("trusted-device".to_string()),
        }
    }

    #[test]
    fn bridge_network_guard_denies_before_oauth_request_and_retry() {
        let mut client = BridgeApiClient::new(BridgeApiConfig {
            base_url: "https://blocked.poem.test".to_string(),
            access_token: "token".to_string(),
            ..Default::default()
        })
        .with_network_guard(NetworkGuard::new(NetworkPermission::DenyAll).with_enforcement(true));
        let result = client.register_environment(&BridgeEnvironmentConfig {
            bridge_id: "bridge-test".to_string(),
            ..Default::default()
        });
        assert!(matches!(
            result,
            BridgeApiResult::Fatal(RemoteError::NetworkDenied { ref domain })
                if domain == "blocked.poem.test"
        ));
    }

    #[test]
    fn bridge_api_register() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let env_config = BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        };
        let result = client.register_environment(&env_config);
        match result {
            BridgeApiResult::Ok(reg) => {
                assert!(!reg.environment_id.is_empty());
                assert!(!reg.environment_secret.is_empty());
            }
            _ => panic!("expected Ok"),
        }
        assert!(client.registered_environment_id().is_some());
    }

    #[tokio::test]
    async fn bridge_api_real_client_registers_legacy_shape() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .and(header("authorization", "Bearer test-token"))
            .and(header("poemai-version", POEMAI_VERSION))
            .and(header("poemai-beta", BETA_HEADER))
            .and(header("x-environment-runner-version", "2.3.4"))
            .and(header("x-trusted-device-token", "trusted-device"))
            .and(body_json(serde_json::json!({
                "machine_name": "devbox",
                "directory": "D:/repo",
                "branch": "main",
                "git_repo_url": "https://example.test/repo.git",
                "max_sessions": 8,
                "metadata": { "worker_type": "poem_code" }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "environment_id": "env-real",
                "environment_secret": "env-secret"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let config = server_api_config(&server);
        let result = tokio::task::spawn_blocking(move || {
            let mut client = BridgeApiClient::new(config);
            let result = client.register_environment(&BridgeEnvironmentConfig {
                machine_name: "devbox".to_string(),
                directory: "D:/repo".to_string(),
                branch: "main".to_string(),
                git_repo_url: Some("https://example.test/repo.git".to_string()),
                max_sessions: 8,
                bridge_id: "bridge-1".to_string(),
                ..Default::default()
            });
            (
                result,
                client.registered_environment_id().map(str::to_string),
            )
        })
        .await
        .unwrap();

        match result.0 {
            BridgeApiResult::Ok(registration) => {
                assert_eq!(registration.environment_id, "env-real");
                assert_eq!(registration.environment_secret, "env-secret");
            }
            other => panic!("expected real registration Ok, got {other:?}"),
        }
        assert_eq!(result.1.as_deref(), Some("env-real"));
    }

    #[tokio::test]
    async fn bridge_api_oauth_401_refreshes_and_retries_once() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .and(header("authorization", "Bearer stale-token"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "detail": "stale token"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .and(header("authorization", "Bearer fresh-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "environment_id": "env-refreshed",
                "environment_secret": "env-secret"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let refresh_count = Arc::new(AtomicUsize::new(0));
        let refresh_count_for_handler = Arc::clone(&refresh_count);
        let mut config = server_api_config(&server);
        config.access_token = "stale-token".to_string();
        let result = tokio::task::spawn_blocking(move || {
            let handler: BridgeAuth401Handler = Arc::new(move |stale_access_token| {
                assert_eq!(stale_access_token, "stale-token");
                refresh_count_for_handler.fetch_add(1, Ordering::SeqCst);
                Some("fresh-token".to_string())
            });
            let mut client = BridgeApiClient::new(config).with_auth_401_handler(handler);
            client.register_environment(&BridgeEnvironmentConfig {
                bridge_id: "bridge-1".to_string(),
                ..Default::default()
            })
        })
        .await
        .unwrap();

        match result {
            BridgeApiResult::Ok(registration) => {
                assert_eq!(registration.environment_id, "env-refreshed");
                assert_eq!(registration.environment_secret, "env-secret");
            }
            other => panic!("expected refreshed registration Ok, got {other:?}"),
        }
        assert_eq!(refresh_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn bridge_api_oauth_retry_still_401_returns_original_auth_failure() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .and(header("authorization", "Bearer stale-token"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "detail": "stale token"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .and(header("authorization", "Bearer fresh-token"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "detail": "fresh token rejected"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let mut config = server_api_config(&server);
        config.access_token = "stale-token".to_string();
        let result = tokio::task::spawn_blocking(move || {
            let handler: BridgeAuth401Handler = Arc::new(|stale_access_token| {
                assert_eq!(stale_access_token, "stale-token");
                Some("fresh-token".to_string())
            });
            let mut client = BridgeApiClient::new(config).with_auth_401_handler(handler);
            client.register_environment(&BridgeEnvironmentConfig {
                bridge_id: "bridge-1".to_string(),
                ..Default::default()
            })
        })
        .await
        .unwrap();

        match result {
            BridgeApiResult::Fatal(RemoteError::AuthFailed { reason }) => {
                assert!(reason.contains("Authentication failed (401)"));
                assert!(reason.contains("stale token"));
                assert!(!reason.contains("fresh token rejected"));
            }
            other => panic!("expected original 401 AuthFailed, got {other:?}"),
        }
    }

    #[test]
    fn bridge_api_register_no_token() {
        let config = BridgeApiConfig {
            access_token: String::new(),
            ..Default::default()
        };
        let mut client = BridgeApiClient::new_mock(config);
        let result = client.register_environment(&BridgeEnvironmentConfig::default());
        assert!(matches!(result, BridgeApiResult::Fatal(_)));
    }

    #[tokio::test]
    async fn bridge_api_real_client_handles_work_lifecycle_endpoints() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "environment_id": "env-real",
                "environment_secret": "env-secret"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/environments/env-real/work/poll"))
            .and(header("authorization", "Bearer env-secret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "work-1",
                "type": "work",
                "environment_id": "env-real",
                "state": "pending",
                "data": { "type": "session", "id": "sess-1" },
                "secret": "encoded-secret",
                "created_at": "2026-01-01T00:00:00Z"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/env-real/work/work-1/ack"))
            .and(header("authorization", "Bearer session-token"))
            .and(body_json(serde_json::json!({})))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/env-real/work/work-1/heartbeat"))
            .and(header("authorization", "Bearer session-token"))
            .and(body_json(serde_json::json!({})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "lease_extended": true,
                "state": "active",
                "last_heartbeat": "2026-01-01T00:00:01Z",
                "ttl_seconds": 30
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions/sess-1/archive"))
            .and(header("authorization", "Bearer test-token"))
            .respond_with(ResponseTemplate::new(409))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions/sess-1/events"))
            .and(header("authorization", "Bearer session-token"))
            .and(body_json(serde_json::json!({
                "events": [{
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": "request-1",
                        "response": { "behavior": "allow" }
                    }
                }]
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/code/sessions/sess-1/worker/events/delivery"))
            .and(header("authorization", "Bearer session-token"))
            .and(body_json(serde_json::json!({
                "worker_epoch": 7,
                "updates": [{
                    "event_id": "event-1",
                    "status": "received"
                }, {
                    "event_id": "event-2",
                    "status": "processed"
                }]
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let config = server_api_config(&server);
        tokio::task::spawn_blocking(move || {
            let mut client = BridgeApiClient::new(config);
            let registration = match client.register_environment(&BridgeEnvironmentConfig {
                bridge_id: "bridge-1".to_string(),
                ..Default::default()
            }) {
                BridgeApiResult::Ok(registration) => registration,
                other => panic!("expected registration Ok, got {other:?}"),
            };

            let work = match client.poll_for_work(&registration.environment_id, None) {
                BridgeApiResult::Ok(Some(work)) => work,
                other => panic!("expected poll work, got {other:?}"),
            };
            assert_eq!(work.id, "work-1");
            assert_eq!(work.work_type, "session");
            assert_eq!(work.session_id, "sess-1");

            assert!(matches!(
                client.acknowledge_work(&registration.environment_id, &work.id, "session-token"),
                BridgeApiResult::Ok(())
            ));

            match client.heartbeat_work(&registration.environment_id, &work.id, "session-token") {
                BridgeApiResult::Ok(heartbeat) => {
                    assert!(heartbeat.lease_extended);
                    assert_eq!(heartbeat.state, "active");
                }
                other => panic!("expected heartbeat Ok, got {other:?}"),
            }

            assert!(matches!(
                client.archive_session(&work.session_id),
                BridgeApiResult::Ok(())
            ));
            assert!(matches!(
                client.send_permission_response(
                    &work.session_id,
                    "request-1",
                    "allow",
                    "session-token"
                ),
                BridgeApiResult::Ok(())
            ));
            assert!(matches!(
                client.send_delivery_ack_batch(
                    &work.session_id,
                    Some(7),
                    &[
                        ("event-1", DeliveryStatus::Received),
                        ("event-2", DeliveryStatus::Processed),
                    ],
                    "session-token"
                ),
                BridgeApiResult::Ok(())
            ));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn bridge_api_real_client_retags_cse_and_session_ids_like_ts_compat_layer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions/session_abc/archive"))
            .and(header("authorization", "Bearer test-token"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions/session_abc/events"))
            .and(header("authorization", "Bearer session-token"))
            .and(body_json(serde_json::json!({
                "events": [{
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": "request-1",
                        "response": { "behavior": "deny" }
                    }
                }]
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/code/sessions/cse_abc/worker/events/delivery"))
            .and(header("authorization", "Bearer session-token"))
            .and(body_json(serde_json::json!({
                "worker_epoch": 9,
                "updates": [{
                    "event_id": "event-1",
                    "status": "processing"
                }]
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/env-real/bridge/reconnect"))
            .and(header("authorization", "Bearer test-token"))
            .and(body_json(serde_json::json!({ "session_id": "cse_abc" })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/v1/sessions/session_abc"))
            .and(header("authorization", "Bearer test-token"))
            .and(body_json(serde_json::json!({ "title": "Renamed Session" })))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let config = server_api_config(&server);
        tokio::task::spawn_blocking(move || {
            let mut client = BridgeApiClient::new(config);
            assert!(matches!(
                client.archive_session("cse_abc"),
                BridgeApiResult::Ok(())
            ));
            assert!(matches!(
                client.send_permission_response("cse_abc", "request-1", "deny", "session-token"),
                BridgeApiResult::Ok(())
            ));
            assert!(matches!(
                client.send_delivery_ack_batch(
                    "session_abc",
                    Some(9),
                    &[("event-1", DeliveryStatus::Processing)],
                    "session-token"
                ),
                BridgeApiResult::Ok(())
            ));
            assert!(matches!(
                client.reconnect_session("env-real", "session_abc"),
                BridgeApiResult::Ok(())
            ));
            assert!(matches!(
                client.update_session_title("cse_abc", "Renamed Session"),
                BridgeApiResult::Ok(())
            ));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn bridge_api_real_client_maps_403_expired_error_type_to_remote_control_expiry() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "error": { "type": "environment_expired" },
                "detail": "environment lease expired"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let config = server_api_config(&server);
        let result = tokio::task::spawn_blocking(move || {
            let mut client = BridgeApiClient::new(config);
            client.register_environment(&BridgeEnvironmentConfig {
                bridge_id: "bridge-1".to_string(),
                ..Default::default()
            })
        })
        .await
        .unwrap();

        match result {
            BridgeApiResult::Fatal(RemoteError::ServerError { status, message }) => {
                assert_eq!(status, 403);
                assert!(message.contains("Remote Control session has expired"));
                assert!(message.contains("poem remote-control"));
            }
            other => panic!("expected expired 403 ServerError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn bridge_api_real_client_keeps_plain_403_as_permission_denied() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/environments/bridge"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "error": { "type": "external_poll_sessions" },
                "detail": "missing external_poll_sessions"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let config = server_api_config(&server);
        let result = tokio::task::spawn_blocking(move || {
            let mut client = BridgeApiClient::new(config);
            client.register_environment(&BridgeEnvironmentConfig {
                bridge_id: "bridge-1".to_string(),
                ..Default::default()
            })
        })
        .await
        .unwrap();

        match result {
            BridgeApiResult::Fatal(error) => {
                assert!(is_suppressible_403(&error));
                match error {
                    RemoteError::ServerError { status, message } => {
                        assert_eq!(status, 403);
                        assert!(message.contains("Access denied (403)"));
                        assert!(message.contains("external_poll_sessions"));
                    }
                    other => panic!("expected 403 ServerError, got {other:?}"),
                }
            }
            other => panic!("expected plain 403 fatal error, got {other:?}"),
        }
    }

    #[test]
    fn bridge_api_suppressible_403_matches_legacy_message_substrings() {
        assert!(is_suppressible_403(&RemoteError::ServerError {
            status: 403,
            message: "StopWork: Access denied (403): missing environments:manage".to_string(),
        }));
        assert!(is_suppressible_403(&RemoteError::ServerError {
            status: 403,
            message: "Poll: Access denied (403): missing external_poll_sessions".to_string(),
        }));
        assert!(!is_suppressible_403(&RemoteError::ServerError {
            status: 403,
            message: "Registration: Access denied (403): missing something_else".to_string(),
        }));
        assert!(!is_suppressible_403(&RemoteError::ServerError {
            status: 500,
            message: "external_poll_sessions".to_string(),
        }));
        assert!(!is_suppressible_403(&RemoteError::PermissionDenied));
    }

    #[test]
    fn bridge_api_poll_empty() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let env_config = BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        };
        let reg = match client.register_environment(&env_config) {
            BridgeApiResult::Ok(r) => r,
            _ => panic!("expected Ok"),
        };
        let result = client.poll_for_work(&reg.environment_id, None);
        match result {
            BridgeApiResult::Ok(work) => assert!(work.is_none()),
            _ => panic!("expected Ok(None)"),
        }
    }

    #[test]
    fn bridge_api_poll_with_work() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let env_config = BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        };
        let reg = match client.register_environment(&env_config) {
            BridgeApiResult::Ok(r) => r,
            _ => panic!("expected Ok"),
        };
        client.enqueue_work(WorkResponse {
            id: "work-1".to_string(),
            work_type: "session".to_string(),
            environment_id: reg.environment_id.clone(),
            state: "pending".to_string(),
            session_id: "sess-1".to_string(),
            secret: "secret".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let result = client.poll_for_work(&reg.environment_id, None);
        match result {
            BridgeApiResult::Ok(Some(work)) => assert_eq!(work.id, "work-1"),
            _ => panic!("expected Ok(Some(..))"),
        }
    }

    #[test]
    fn bridge_api_acknowledge_and_heartbeat() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let env_config = BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        };
        let reg = match client.register_environment(&env_config) {
            BridgeApiResult::Ok(r) => r,
            _ => panic!("expected Ok"),
        };
        let ack_result = client.acknowledge_work(&reg.environment_id, "work-1", "token-1");
        assert!(matches!(ack_result, BridgeApiResult::Ok(())));
        assert_eq!(client.acknowledged_work(), &["work-1"]);

        let hb_result = client.heartbeat_work(&reg.environment_id, "work-1", "token-1");
        match hb_result {
            BridgeApiResult::Ok(hb) => {
                assert!(hb.lease_extended);
                assert_eq!(hb.state, "active");
            }
            _ => panic!("expected Ok"),
        }
    }

    #[test]
    fn bridge_api_stop_work() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let env_config = BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        };
        let reg = match client.register_environment(&env_config) {
            BridgeApiResult::Ok(r) => r,
            _ => panic!("expected Ok"),
        };
        let result = client.stop_work(&reg.environment_id, "work-1", false);
        assert!(matches!(result, BridgeApiResult::Ok(())));
    }

    #[test]
    fn bridge_api_deregister() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let env_config = BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        };
        let reg = match client.register_environment(&env_config) {
            BridgeApiResult::Ok(r) => r,
            _ => panic!("expected Ok"),
        };
        let result = client.deregister_environment(&reg.environment_id);
        assert!(matches!(result, BridgeApiResult::Ok(())));
        assert!(client.registered_environment_id().is_none());
    }

    #[test]
    fn bridge_api_archive_session() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        client.active_sessions.push("sess-1".to_string());
        client.archive_session("sess-1");
        assert!(client.active_sessions().is_empty());
    }

    #[test]
    fn bridge_api_reconnect_session() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let env_config = BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        };
        let reg = match client.register_environment(&env_config) {
            BridgeApiResult::Ok(r) => r,
            _ => panic!("expected Ok"),
        };
        let result = client.reconnect_session(&reg.environment_id, "sess-1");
        assert!(matches!(result, BridgeApiResult::Ok(())));
    }

    #[test]
    fn bridge_api_permission_response_records_mock_event() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let result = client.send_permission_response("sess-1", "request-1", "deny", "token-1");
        assert!(matches!(result, BridgeApiResult::Ok(())));
        assert_eq!(
            client.permission_responses(),
            &[PermissionResponseRecord {
                session_id: "sess-1".to_string(),
                request_id: "request-1".to_string(),
                behavior: "deny".to_string(),
            }]
        );
    }

    #[test]
    fn bridge_api_delivery_ack_records_mock_event() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let result =
            client.send_delivery_ack("sess-1", "event-1", DeliveryStatus::Processing, "token-1");

        assert!(matches!(result, BridgeApiResult::Ok(())));
        assert_eq!(
            client.delivery_acks(),
            &[DeliveryAckRecord {
                session_id: "sess-1".to_string(),
                event_id: "event-1".to_string(),
                status: DeliveryStatus::Processing,
                worker_epoch: None,
            }]
        );
        assert_eq!(DeliveryStatus::Processed.as_str(), "processed");
    }

    #[test]
    fn bridge_api_delivery_ack_batch_records_epoch_in_mock() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        let result = client.send_delivery_ack_batch(
            "sess-1",
            Some(7),
            &[
                ("event-1", DeliveryStatus::Received),
                ("event-2", DeliveryStatus::Processed),
            ],
            "token-1",
        );

        assert!(matches!(result, BridgeApiResult::Ok(())));
        assert_eq!(
            client.delivery_acks(),
            &[
                DeliveryAckRecord {
                    session_id: "sess-1".to_string(),
                    event_id: "event-1".to_string(),
                    status: DeliveryStatus::Received,
                    worker_epoch: Some(7),
                },
                DeliveryAckRecord {
                    session_id: "sess-1".to_string(),
                    event_id: "event-2".to_string(),
                    status: DeliveryStatus::Processed,
                    worker_epoch: Some(7),
                },
            ]
        );
    }

    #[test]
    fn bridge_api_delivery_ack_rejects_invalid_params() {
        let mut client = BridgeApiClient::new_mock(default_api_config());

        assert!(matches!(
            client.send_delivery_ack("sess 1", "event-1", DeliveryStatus::Received, "token-1"),
            BridgeApiResult::Fatal(RemoteError::InvalidInput { .. })
        ));
        assert!(matches!(
            client.send_delivery_ack("sess-1", "../event", DeliveryStatus::Received, "token-1"),
            BridgeApiResult::Fatal(RemoteError::InvalidInput { .. })
        ));
        assert!(matches!(
            client.send_delivery_ack("sess-1", "event-1", DeliveryStatus::Received, ""),
            BridgeApiResult::Fatal(RemoteError::AuthFailed { .. })
        ));
        assert!(matches!(
            client.send_delivery_ack_batch("sess-1", Some(1), &[], "token-1"),
            BridgeApiResult::Fatal(RemoteError::InvalidInput { .. })
        ));
        assert!(client.delivery_acks().is_empty());
    }

    #[test]
    fn bridge_api_permission_response_rejects_invalid_params() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        assert!(matches!(
            client.send_permission_response("sess-1", "request-1", "maybe", "token-1"),
            BridgeApiResult::Fatal(RemoteError::InvalidInput { .. })
        ));
        assert!(matches!(
            client.send_permission_response("sess-1", "request-1", "allow", ""),
            BridgeApiResult::Fatal(RemoteError::AuthFailed { .. })
        ));
        assert!(matches!(
            client.send_permission_response("sess 1", "request-1", "allow", "token-1"),
            BridgeApiResult::Fatal(RemoteError::InvalidInput { .. })
        ));
        assert!(client.permission_responses().is_empty());
    }

    #[test]
    fn bridge_api_wrong_env_id() {
        let mut client = BridgeApiClient::new_mock(default_api_config());
        client.register_environment(&BridgeEnvironmentConfig {
            bridge_id: "bridge-1".to_string(),
            ..Default::default()
        });
        let result = client.poll_for_work("wrong-env", None);
        assert!(matches!(result, BridgeApiResult::Fatal(_)));
    }

    #[test]
    fn validate_bridge_id_valid() {
        assert!(validate_bridge_id("bridge-1").is_ok());
        assert!(validate_bridge_id("my_bridge").is_ok());
        assert!(validate_bridge_id("abc123").is_ok());
    }

    #[test]
    fn validate_bridge_id_invalid() {
        assert!(validate_bridge_id("").is_err());
        assert!(validate_bridge_id("../../admin").is_err());
        assert!(validate_bridge_id("bridge with spaces").is_err());
    }

    #[test]
    fn bridge_environment_config_default() {
        let config = BridgeEnvironmentConfig::default();
        assert_eq!(config.max_sessions, 32);
        assert_eq!(config.worker_type, "poem_code");
    }

    #[test]
    fn bridge_api_config_default() {
        let config = BridgeApiConfig::default();
        assert_eq!(config.timeout, Duration::from_secs(15));
    }
}
