//! 桥接 API 客户端。
//!
//! 实现与 PoemAI 后端的 HTTP/REST 通信。

use crate::error::{BridgeError, BridgeResult};
use crate::types::{BridgeSession, ControlResponse, RemoteCredentials, WorkResponse, WorkSecret};
use async_trait::async_trait;
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::info;

/// 桥接客户端的 API 依赖项。
#[derive(Clone)]
pub struct BridgeApiDeps {
    /// HTTP 客户端。
    pub client: Client,
    /// API 的基础 URL。
    pub base_url: String,
    /// 访问令牌获取器。
    pub get_access_token: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    /// OAuth 刷新回调。
    pub on_auth_401: Option<Arc<dyn Fn() -> futures::future::BoxFuture<'static, ()> + Send + Sync>>,
    /// 组织 UUID。
    pub org_uuid: Option<String>,
}

impl BridgeApiDeps {
    /// 创建新的 API 依赖。
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            client: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| Client::new()),
            base_url: base_url.into(),
            get_access_token: Arc::new(|| None),
            on_auth_401: None,
            org_uuid: None,
        }
    }

    /// 设置访问令牌获取器。
    pub fn with_access_token_getter<F>(mut self, f: F) -> Self
    where
        F: Fn() -> Option<String> + Send + Sync + 'static,
    {
        self.get_access_token = Arc::new(f);
        self
    }

    /// 设置 OAuth 刷新回调。
    pub fn with_oauth_refresh<F>(mut self, f: F) -> Self
    where
        F: Fn() -> futures::future::BoxFuture<'static, ()> + Send + Sync + 'static,
    {
        self.on_auth_401 = Some(Arc::new(f));
        self
    }

    /// 设置组织 UUID。
    pub fn with_org_uuid(mut self, uuid: impl Into<String>) -> Self {
        self.org_uuid = Some(uuid.into());
        self
    }
}

/// 桥接 API 客户端 trait。
#[async_trait]
pub trait BridgeApi: Send + Sync {
    /// 注册桥接环境。
    async fn register_bridge_environment(
        &self,
        machine_name: &str,
        worker_type: &str,
    ) -> BridgeResult<String>;

    /// 轮询工作。
    async fn poll_for_work(&self, environment_id: &str) -> BridgeResult<Option<WorkResponse>>;

    /// 确认工作。
    async fn acknowledge_work(
        &self,
        environment_id: &str,
        work_id: &str,
    ) -> BridgeResult<WorkSecret>;

    /// 停止工作。
    async fn stop_work(&self, environment_id: &str, work_id: &str) -> BridgeResult<()>;

    /// 发送心跳。
    async fn heartbeat_work(&self, environment_id: &str, work_id: &str) -> BridgeResult<()>;

    /// 注销环境。
    async fn deregister_environment(&self, environment_id: &str) -> BridgeResult<()>;

    /// 创建桥接会话。
    async fn create_bridge_session(
        &self,
        title: Option<&str>,
        git_repo_url: Option<&str>,
        branch: Option<&str>,
    ) -> BridgeResult<BridgeSession>;

    /// 获取桥接会话。
    async fn get_bridge_session(&self, session_id: &str) -> BridgeResult<Option<BridgeSession>>;

    /// 归档桥接会话。
    async fn archive_bridge_session(&self, session_id: &str) -> BridgeResult<()>;

    /// 重新连接会话。
    async fn reconnect_session(
        &self,
        environment_id: &str,
        session_id: &str,
    ) -> BridgeResult<RemoteCredentials>;

    /// 发送权限响应。
    async fn send_permission_response(
        &self,
        session_id: &str,
        response: ControlResponse,
    ) -> BridgeResult<()>;

    /// 创建代码会话（V2）。
    async fn create_code_session(&self, title: Option<&str>) -> BridgeResult<BridgeSession>;

    /// 获取远程凭据（V2）。
    async fn fetch_remote_credentials(&self, session_id: &str) -> BridgeResult<RemoteCredentials>;
}

/// 桥接 API 客户端实现。
pub struct BridgeApiClient {
    deps: BridgeApiDeps,
    state: Arc<RwLock<ApiClientState>>,
}

struct ApiClientState {
    access_token: Option<String>,
}

impl BridgeApiClient {
    /// 创建新的桥接 API 客户端。
    pub fn new(deps: BridgeApiDeps) -> Self {
        Self {
            deps,
            state: Arc::new(RwLock::new(ApiClientState { access_token: None })),
        }
    }

    /// 更新访问令牌。
    pub async fn update_access_token(&self, token: impl Into<String>) {
        let mut state = self.state.write().await;
        state.access_token = Some(token.into());
    }

    /// 获取当前访问令牌。
    pub async fn get_access_token(&self) -> Option<String> {
        let state = self.state.read().await;
        state
            .access_token
            .clone()
            .or_else(|| (self.deps.get_access_token)())
    }

    /// 发起 GET 请求。
    async fn get<T: DeserializeOwned>(&self, path: &str) -> BridgeResult<T> {
        let url = format!("{}{}", self.deps.base_url, path);
        self.request_with_retry(|| self.deps.client.get(&url)).await
    }

    /// 发起 POST 请求。
    async fn post<T: DeserializeOwned, B: Serialize + Send>(
        &self,
        path: &str,
        body: B,
    ) -> BridgeResult<T> {
        let url = format!("{}{}", self.deps.base_url, path);
        self.request_with_retry(|| self.deps.client.post(&url).json(&body))
            .await
    }

    /// 发起 DELETE 请求。
    async fn delete<T: DeserializeOwned>(&self, path: &str) -> BridgeResult<T> {
        let url = format!("{}{}", self.deps.base_url, path);
        self.request_with_retry(|| self.deps.client.delete(&url))
            .await
    }

    /// 发起带 OAuth 重试的请求。
    async fn request_with_retry<T, F>(&self, request_builder: F) -> BridgeResult<T>
    where
        T: DeserializeOwned,
        F: Fn() -> reqwest::RequestBuilder,
    {
        let mut attempts = 0;
        const MAX_ATTEMPTS: usize = 2;

        loop {
            attempts += 1;
            let token = self.get_access_token().await;

            let response = request_builder()
                .bearer_auth(token.as_deref().unwrap_or(""))
                .header("Content-Type", "application/json")
                .send()
                .await;

            match response {
                Ok(resp) => {
                    let status = resp.status();

                    if status.is_success() {
                        return resp.json::<T>().await.map_err(|e| {
                            BridgeError::Serialization(format!("Failed to parse response: {}", e))
                        });
                    }

                    // 处理 401 并重试
                    if status.as_u16() == 401 && attempts < MAX_ATTEMPTS {
                        if let Some(ref callback) = self.deps.on_auth_401 {
                            info!("Received 401, attempting OAuth refresh");
                            callback().await;
                            continue;
                        }
                    }

                    // 解析错误响应
                    let error_body = resp.text().await.unwrap_or_default();
                    let error_type = parse_error_type(&error_body);
                    let message = parse_error_message(&error_body);

                    return Err(BridgeError::from_status(
                        status.as_u16(),
                        message,
                        error_type,
                    ));
                }
                Err(e) => {
                    if e.is_timeout() {
                        return Err(BridgeError::Timeout(30000));
                    }
                    if e.is_connect() {
                        return Err(BridgeError::Network(format!("Connection failed: {}", e)));
                    }
                    return Err(BridgeError::Network(format!("Request failed: {}", e)));
                }
            }
        }
    }
}

#[async_trait]
impl BridgeApi for BridgeApiClient {
    async fn register_bridge_environment(
        &self,
        machine_name: &str,
        worker_type: &str,
    ) -> BridgeResult<String> {
        #[derive(Serialize)]
        struct Request {
            machine_name: String,
            worker_type: String,
        }

        #[derive(Deserialize)]
        struct Response {
            id: String,
        }

        let resp: Response = self
            .post(
                "/v1/environments/bridge",
                Request {
                    machine_name: machine_name.to_string(),
                    worker_type: worker_type.to_string(),
                },
            )
            .await?;

        Ok(resp.id)
    }

    async fn poll_for_work(&self, environment_id: &str) -> BridgeResult<Option<WorkResponse>> {
        // 验证 environment_id 以防止路径遍历
        if !is_valid_id(environment_id) {
            return Err(BridgeError::InvalidInput(
                "Invalid environment ID".to_string(),
            ));
        }

        let path = format!("/v1/environments/{}/work/poll", environment_id);

        // 带超时的长轮询
        let result: Option<WorkResponse> = self.get(&path).await?;
        Ok(result)
    }

    async fn acknowledge_work(
        &self,
        environment_id: &str,
        work_id: &str,
    ) -> BridgeResult<WorkSecret> {
        if !is_valid_id(environment_id) || !is_valid_id(work_id) {
            return Err(BridgeError::InvalidInput("Invalid ID".to_string()));
        }

        let path = format!("/v1/environments/{}/work/{}/ack", environment_id, work_id);

        #[derive(Deserialize)]
        struct Response {
            secret: WorkSecret,
        }

        let resp: Response = self.post(&path, serde_json::json!({})).await?;
        Ok(resp.secret)
    }

    async fn stop_work(&self, environment_id: &str, work_id: &str) -> BridgeResult<()> {
        if !is_valid_id(environment_id) || !is_valid_id(work_id) {
            return Err(BridgeError::InvalidInput("Invalid ID".to_string()));
        }

        let path = format!("/v1/environments/{}/work/{}/stop", environment_id, work_id);

        self.post(&path, serde_json::json!({})).await
    }

    async fn heartbeat_work(&self, environment_id: &str, work_id: &str) -> BridgeResult<()> {
        if !is_valid_id(environment_id) || !is_valid_id(work_id) {
            return Err(BridgeError::InvalidInput("Invalid ID".to_string()));
        }

        let path = format!(
            "/v1/environments/{}/work/{}/heartbeat",
            environment_id, work_id
        );

        self.post(&path, serde_json::json!({})).await
    }

    async fn deregister_environment(&self, environment_id: &str) -> BridgeResult<()> {
        if !is_valid_id(environment_id) {
            return Err(BridgeError::InvalidInput(
                "Invalid environment ID".to_string(),
            ));
        }

        let path = format!("/v1/environments/bridge/{}", environment_id);
        self.delete(&path).await
    }

    async fn create_bridge_session(
        &self,
        title: Option<&str>,
        git_repo_url: Option<&str>,
        branch: Option<&str>,
    ) -> BridgeResult<BridgeSession> {
        #[derive(Serialize)]
        struct Request {
            #[serde(skip_serializing_if = "Option::is_none")]
            title: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            git_source: Option<GitSource>,
        }

        #[derive(Serialize)]
        struct GitSource {
            url: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            branch: Option<String>,
        }

        let git_source = git_repo_url.map(|url| GitSource {
            url: url.to_string(),
            branch: branch.map(|b| b.to_string()),
        });

        let resp: BridgeSession = self
            .post(
                "/v1/sessions",
                Request {
                    title: title.map(|t| t.to_string()),
                    git_source,
                },
            )
            .await?;

        Ok(resp)
    }

    async fn get_bridge_session(&self, session_id: &str) -> BridgeResult<Option<BridgeSession>> {
        if !is_valid_id(session_id) {
            return Err(BridgeError::InvalidInput("Invalid session ID".to_string()));
        }

        let path = format!("/v1/sessions/{}", session_id);
        let session: BridgeSession = self.get(&path).await?;
        Ok(Some(session))
    }

    async fn archive_bridge_session(&self, session_id: &str) -> BridgeResult<()> {
        if !is_valid_id(session_id) {
            return Err(BridgeError::InvalidInput("Invalid session ID".to_string()));
        }

        let path = format!("/v1/sessions/{}/archive", session_id);

        // 409（已归档）视为成功
        match self
            .post::<serde_json::Value, serde_json::Value>(&path, serde_json::json!({}))
            .await
        {
            Ok(_) => Ok(()),
            Err(BridgeError::Fatal(ref e)) if e.status == 409 => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn reconnect_session(
        &self,
        environment_id: &str,
        session_id: &str,
    ) -> BridgeResult<RemoteCredentials> {
        if !is_valid_id(environment_id) || !is_valid_id(session_id) {
            return Err(BridgeError::InvalidInput("Invalid ID".to_string()));
        }

        let path = format!("/v1/environments/{}/bridge/reconnect", environment_id);

        #[derive(Serialize)]
        struct Request {
            session_id: String,
        }

        let resp: RemoteCredentials = self
            .post(
                &path,
                Request {
                    session_id: session_id.to_string(),
                },
            )
            .await?;

        Ok(resp)
    }

    async fn send_permission_response(
        &self,
        session_id: &str,
        response: ControlResponse,
    ) -> BridgeResult<()> {
        if !is_valid_id(session_id) {
            return Err(BridgeError::InvalidInput("Invalid session ID".to_string()));
        }

        let path = format!("/v1/sessions/{}/events", session_id);
        self.post(&path, response).await
    }

    async fn create_code_session(&self, title: Option<&str>) -> BridgeResult<BridgeSession> {
        #[derive(Serialize)]
        struct Request {
            #[serde(skip_serializing_if = "Option::is_none")]
            title: Option<String>,
        }

        let resp: BridgeSession = self
            .post(
                "/v1/code/sessions",
                Request {
                    title: title.map(|t| t.to_string()),
                },
            )
            .await?;

        Ok(resp)
    }

    async fn fetch_remote_credentials(&self, session_id: &str) -> BridgeResult<RemoteCredentials> {
        if !is_valid_id(session_id) {
            return Err(BridgeError::InvalidInput("Invalid session ID".to_string()));
        }

        let path = format!("/v1/code/sessions/{}/bridge", session_id);
        let resp: RemoteCredentials = self.post(&path, serde_json::json!({})).await?;
        Ok(resp)
    }
}

/// 验证 ID 以防止路径遍历。
fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

/// 从响应正文解析错误类型。
fn parse_error_type(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("error")?
        .get("type")?
        .as_str()
        .map(|s| s.to_string())
}

/// 从响应正文解析错误消息。
fn parse_error_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_valid_id() {
        assert!(is_valid_id("abc123"));
        assert!(is_valid_id("test-session-id"));
        assert!(is_valid_id("test_session_id"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("test/session"));
        assert!(!is_valid_id("test?query"));
    }
}
