//! CCR v2 code-session API 客户端。
//!
//! 本模块迁移旧 `src/bridge/codeSessionApi.ts` 的瘦 HTTP 包装器，
//! 只覆盖协议字段已经明确的 `/v1/code/sessions` 和 `/bridge` 端点。
//! 调用方必须显式传入 access token 和 base URL，本模块不读取环境变量或全局配置。

use crate::{RemoteError, network_guard};
use poem_i18n::t_with_params;
use poem_sandbox::NetworkGuard;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// 旧 API 使用的固定版本头。
///
/// 该值对齐旧 TypeScript `POEMAI_VERSION` 常量。
const POEMAI_VERSION: &str = "2023-06-01";
const JS_MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991;

/// CCR v2 code-session API 客户端。
///
/// 客户端只保存 HTTP client 和基础 URL；认证 token 由每次调用显式传入，避免长期
/// 持有 secret，也避免在 Debug 输出里泄漏。
#[derive(Debug, Clone)]
pub struct CodeSessionApiClient {
    /// HTTP 客户端。
    client: Client,
    /// API 基础 URL，末尾斜杠会在构造时裁剪，避免拼接出双斜杠路径。
    base_url: String,
    /// 请求超时。
    timeout: Duration,
    network_guard: Option<NetworkGuard>,
}

impl CodeSessionApiClient {
    /// 创建 CCR v2 code-session API 客户端。
    ///
    /// `base_url` 是旧 `baseUrl` 参数；`timeout` 是每个 HTTP 请求的超时时间。
    /// 返回值只保存配置，不发起网络请求。
    pub fn new(base_url: impl Into<String>, timeout: Duration) -> Result<Self, RemoteError> {
        let base_url = base_url.into();
        let trimmed = base_url.trim().trim_end_matches('/').to_string();
        if trimmed.is_empty() {
            return Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.codeSessionApiBaseUrlCannotBeEmpty", &[]),
            });
        }

        let mut builder = Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback_base_url(&trimmed) {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|error| RemoteError::ConnectionFailed {
                reason: t_with_params(
                    "remote.createHttpClientFailed",
                    &[("error", &error.to_string())],
                ),
            })?;

        Ok(Self {
            client,
            base_url: trimmed,
            timeout,
            network_guard: None,
        })
    }

    /// 注入远程 API 使用的统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    /// 创建远程 code session。
    ///
    /// `access_token` 是 OAuth bearer token；`title` 是远程会话标题；`tags` 是旧接口
    /// 允许的自由标签列表。成功时返回以 `cse_` 开头的 session ID。
    /// 网络错误、非 2xx 响应或响应结构不符合旧 TS 校验时返回 `RemoteError`。
    pub fn create_code_session(
        &self,
        access_token: &str,
        title: &str,
        tags: &[String],
    ) -> Result<String, RemoteError> {
        ensure_non_empty_token(access_token)?;

        let url = format!("{}/v1/code/sessions", self.base_url);
        network_guard::check_url(self.network_guard.as_ref(), &url, "创建 code session")?;
        let request = CreateCodeSessionRequest {
            title,
            bridge: serde_json::json!({}),
            tags: if tags.is_empty() { None } else { Some(tags) },
        };
        let response = self
            .client
            .post(url)
            .headers(oauth_headers(access_token)?)
            .timeout(self.timeout)
            .json(&request)
            .send()
            .map_err(|error| RemoteError::ConnectionFailed {
                reason: t_with_params(
                    "remote.createCodeSessionRequestFailed",
                    &[("error", &error.to_string())],
                ),
            })?;

        let status = response.status().as_u16();
        if status != 200 && status != 201 {
            return Err(remote_http_error(status, "CreateCodeSession"));
        }

        let body: CreateCodeSessionResponse =
            response
                .json()
                .map_err(|error| RemoteError::ConnectionFailed {
                    reason: t_with_params(
                        "remote.parseCodeSessionResponseFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
        if !body.session.id.starts_with("cse_") {
            return Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.codeSessionResponseMissingCseSessionId", &[]),
            });
        }

        Ok(body.session.id)
    }

    /// 获取远程 bridge worker 凭证。
    ///
    /// `session_id` 是 `create_code_session` 返回的 `cse_*`；`access_token` 是 OAuth
    /// bearer token；`trusted_device_token` 存在时会写入旧接口要求的可信设备头。
    /// 返回值包含不透明 worker JWT、worker API base URL、过期秒数和 worker epoch。
    pub fn fetch_remote_credentials(
        &self,
        session_id: &str,
        access_token: &str,
        trusted_device_token: Option<&str>,
    ) -> Result<RemoteCredentials, RemoteError> {
        ensure_non_empty_token(access_token)?;
        validate_code_session_id(session_id)?;

        let url = format!("{}/v1/code/sessions/{session_id}/bridge", self.base_url);
        network_guard::check_url(self.network_guard.as_ref(), &url, "获取远程凭证")?;
        let mut headers = oauth_headers(access_token)?;
        if let Some(token) = trusted_device_token.and_then(non_empty_trimmed) {
            headers.insert(
                reqwest::header::HeaderName::from_static("x-trusted-device-token"),
                reqwest::header::HeaderValue::from_str(token).map_err(|_| {
                    RemoteError::InvalidInput {
                        reason: t_with_params(
                            "remote.trustedDeviceTokenContainsIllegalHeaderChar",
                            &[],
                        ),
                    }
                })?,
            );
        }

        let response = self
            .client
            .post(url)
            .headers(headers)
            .timeout(self.timeout)
            .json(&serde_json::json!({}))
            .send()
            .map_err(|error| RemoteError::ConnectionFailed {
                reason: t_with_params(
                    "remote.fetchRemoteBridgeCredentialsRequestFailed",
                    &[("error", &error.to_string())],
                ),
            })?;

        let status = response.status().as_u16();
        if status != 200 {
            return Err(remote_http_error(status, "FetchRemoteCredentials"));
        }

        response
            .json()
            .map_err(|error| RemoteError::ConnectionFailed {
                reason: t_with_params(
                    "remote.parseRemoteBridgeCredentialsFailed",
                    &[("error", &error.to_string())],
                ),
            })
    }
}

/// 创建 code session 的请求体。
#[derive(Debug, Serialize)]
struct CreateCodeSessionRequest<'a> {
    /// 会话标题。
    title: &'a str,
    /// 旧接口要求携带的 bridge 对象。
    bridge: serde_json::Value,
    /// 可选标签。
    #[serde(skip_serializing_if = "Option::is_none")]
    tags: Option<&'a [String]>,
}

/// 创建 code session 的响应体。
#[derive(Debug, Deserialize)]
struct CreateCodeSessionResponse {
    /// 响应中的 session 外壳。
    session: CreatedCodeSession,
}

/// 创建成功后的 session 结构。
#[derive(Debug, Deserialize)]
struct CreatedCodeSession {
    /// 远程 code session ID。
    id: String,
}

/// 远程 bridge worker 凭证。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteCredentials {
    /// 不透明 worker JWT，不应解码或写入日志。
    pub worker_jwt: String,
    /// CCR worker API base URL。
    pub api_base_url: String,
    /// 凭证过期秒数。
    pub expires_in: u64,
    /// Worker epoch；旧 TS 接受 JSON number 或 string，这里通过自定义反序列化兼容。
    #[serde(deserialize_with = "deserialize_worker_epoch")]
    pub worker_epoch: u64,
}

/// 解析 JSON 中 number/string 两种 worker epoch 表达。
fn deserialize_worker_epoch<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let epoch = match value {
        serde_json::Value::Number(number) => number
            .as_u64()
            .ok_or_else(|| serde::de::Error::custom("worker_epoch must be safe positive integer")),
        serde_json::Value::String(text) => text
            .parse::<u64>()
            .map_err(|_| serde::de::Error::custom("worker_epoch string cannot parse to integer")),
        _ => Err(serde::de::Error::custom(
            "worker_epoch must be number or string",
        )),
    }?;
    if epoch > JS_MAX_SAFE_INTEGER_U64 {
        return Err(serde::de::Error::custom(
            "worker_epoch must be safe integer",
        ));
    }
    Ok(epoch)
}

/// 构造 OAuth 认证请求头。
fn oauth_headers(access_token: &str) -> Result<reqwest::header::HeaderMap, RemoteError> {
    let mut headers = reqwest::header::HeaderMap::new();
    let auth = format!("Bearer {access_token}");
    headers.insert(
        reqwest::header::AUTHORIZATION,
        reqwest::header::HeaderValue::from_str(&auth).map_err(|_| RemoteError::InvalidInput {
            reason: t_with_params("remote.accessTokenContainsIllegalHeaderChar", &[]),
        })?,
    );
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_static("application/json"),
    );
    headers.insert(
        reqwest::header::HeaderName::from_static("poemai-version"),
        reqwest::header::HeaderValue::from_static(POEMAI_VERSION),
    );
    Ok(headers)
}

/// 校验 access token 为空时的错误。
fn ensure_non_empty_token(access_token: &str) -> Result<(), RemoteError> {
    if access_token.trim().is_empty() {
        return Err(RemoteError::AuthFailed {
            reason: t_with_params("remote.accessTokenCannotBeEmpty", &[]),
        });
    }
    Ok(())
}

fn is_loopback_base_url(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

/// 校验 code session ID，避免把不安全路径片段拼进 URL。
fn validate_code_session_id(session_id: &str) -> Result<(), RemoteError> {
    if !session_id.starts_with("cse_") {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.codeSessionIdMustStartWithCse", &[]),
        });
    }
    if !session_id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(RemoteError::InvalidInput {
            reason: t_with_params("remote.codeSessionIdContainsUnsafeChars", &[]),
        });
    }
    Ok(())
}

/// 过滤空白字符串。
fn non_empty_trimmed(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// 将 HTTP 状态映射为远程错误。
fn remote_http_error(status: u16, context: &str) -> RemoteError {
    match status {
        401 => RemoteError::AuthFailed {
            reason: format!("{context}: Authentication failed (401)"),
        },
        403 => RemoteError::PermissionDenied,
        404 => RemoteError::SessionNotFound {
            session_id: context.to_string(),
        },
        408 | 504 => RemoteError::TimedOut,
        _ => RemoteError::ServerError {
            status,
            message: format!("{context}: HTTP {status}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_sandbox::{NetworkGuard, NetworkPermission};
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn code_session_network_guard_denies_before_request() {
        let client =
            CodeSessionApiClient::new("https://blocked.example", Duration::from_millis(50))
                .unwrap()
                .with_network_guard(
                    NetworkGuard::new(NetworkPermission::DenyAll).with_enforcement(true),
                );
        assert!(matches!(
            client.create_code_session("token", "demo", &[]),
            Err(RemoteError::NetworkDenied { ref domain }) if domain == "blocked.example"
        ));
    }

    #[test]
    fn remote_credentials_accepts_string_epoch() {
        let json = r#"{
            "worker_jwt": "jwt",
            "api_base_url": "https://worker.example",
            "expires_in": 3600,
            "worker_epoch": "42"
        }"#;

        let credentials: RemoteCredentials = serde_json::from_str(json).unwrap();

        assert_eq!(credentials.worker_epoch, 42);
        assert_eq!(credentials.worker_jwt, "jwt");
    }

    #[test]
    fn remote_credentials_rejects_epoch_above_js_safe_integer() {
        let json = r#"{
            "worker_jwt": "jwt",
            "api_base_url": "https://worker.example",
            "expires_in": 3600,
            "worker_epoch": "9007199254740992"
        }"#;

        let error = serde_json::from_str::<RemoteCredentials>(json).unwrap_err();

        assert!(error.to_string().contains("worker_epoch"));
    }

    #[tokio::test]
    async fn create_code_session_posts_legacy_shape() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/code/sessions"))
            .and(header("poemai-version", POEMAI_VERSION))
            .and(header("authorization", "Bearer token"))
            .and(body_json(serde_json::json!({
                "title": "demo",
                "bridge": {},
                "tags": ["rust"]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "session": { "id": "cse_demo" }
            })))
            .mount(&server)
            .await;
        let server_uri = server.uri();
        let id = tokio::task::spawn_blocking(move || {
            let client = CodeSessionApiClient::new(server_uri, Duration::from_secs(2)).unwrap();
            client
                .create_code_session("token", "demo", &["rust".to_string()])
                .unwrap()
        })
        .await
        .unwrap();

        assert_eq!(id, "cse_demo");
    }

    #[tokio::test]
    async fn fetch_remote_credentials_posts_legacy_bridge_shape() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/code/sessions/cse_demo/bridge"))
            .and(header("authorization", "Bearer token"))
            .and(header("x-trusted-device-token", "device"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "worker_jwt": "jwt",
                "api_base_url": "https://worker.example",
                "expires_in": 120,
                "worker_epoch": 7
            })))
            .mount(&server)
            .await;
        let server_uri = server.uri();
        let credentials = tokio::task::spawn_blocking(move || {
            let client = CodeSessionApiClient::new(server_uri, Duration::from_secs(2)).unwrap();
            client
                .fetch_remote_credentials("cse_demo", "token", Some("device"))
                .unwrap()
        })
        .await
        .unwrap();

        assert_eq!(credentials.worker_epoch, 7);
        assert_eq!(credentials.api_base_url, "https://worker.example");
    }
}
