//! MCP 认证模块。
//!
//! 本模块提供 MCP 协议的认证支持，包括简单 token 认证和 OAuth 2.0 认证。
//! OAuth 支持授权码流程、Token 刷新和自动续期。

use poem_i18n::{t, t_with_params};
use poem_protocol::{OutboundAuditChannel, OutboundAuditEvent, record_outbound_audit};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// OAuth Token 交换/刷新操作的整体超时（秒）。
///
/// HTTP 客户端自身有 30s 请求超时（见 `OAuthAuthenticator::new`），
/// 此常量作为端到端预算上限，覆盖请求 + 响应读取 + JSON 解析全流程，
/// 防止慢速服务器拖死 OAuth 调用方。
const OAUTH_OPERATION_TIMEOUT_SECS: u64 = 60;

/// 旧 TS `normalizeOAuthErrorBody` 会把 Slack 等服务返回的非标准 invalid-grant
/// 错误码归一化，保证刷新失败能进入 token invalidation 语义。
const NONSTANDARD_INVALID_GRANT_ALIASES: &[&str] = &[
    "invalid_refresh_token",
    "expired_refresh_token",
    "token_expired",
];

/// 旧 TS `MCP_AUTH_CACHE_TTL_MS`：MCP server 进入 needs-auth 后 15 分钟内不重复探测。
pub const MCP_AUTH_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// 鉴权决策。
///
/// 决策表达 MCP 请求是否允许继续。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthDecision {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
}

/// 鉴权策略。
///
/// 当前支持可选固定 token；无 token 时允许本地离线测试。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthPolicy {
    /// 期望 token。
    pub expected_token: Option<String>,
}

impl AuthPolicy {
    /// 校验 token。
    ///
    /// `token` 是请求 token；返回值是鉴权决策。
    pub fn authorize(&self, token: Option<&str>) -> AuthDecision {
        match (&self.expected_token, token) {
            (None, _) => AuthDecision::Allow,
            (Some(expected), Some(actual)) if expected == actual => AuthDecision::Allow,
            _ => AuthDecision::Deny,
        }
    }

    /// 脱敏 token。
    ///
    /// `token` 是原始 token；返回值只保留长度和首尾少量字符。
    pub fn redact(token: &str) -> String {
        let chars = token.chars().collect::<Vec<_>>();
        if chars.len() <= 4 {
            return "****".to_string();
        }
        let prefix = chars[..2].iter().collect::<String>();
        let suffix = chars[chars.len() - 2..].iter().collect::<String>();
        format!("{prefix}****{suffix}")
    }
}

// =============================================================================
// OAuth 2.0 认证
// =============================================================================

/// OAuth 认证错误。
///
/// 该错误覆盖 OAuth 流程中的各类错误场景。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// 配置错误。
    InvalidConfig {
        /// 错误原因。
        reason: String,
    },
    /// 网络请求失败。
    NetworkError {
        /// 错误原因。
        reason: String,
    },
    /// Token 交换失败。
    TokenExchangeFailed {
        /// 错误原因。
        reason: String,
    },
    /// Token 刷新失败。
    RefreshFailed {
        /// 错误原因。
        reason: String,
    },
    /// Token 已过期且无法刷新。
    TokenExpired,
    /// 授权被拒绝。
    AuthorizationDenied {
        /// 错误原因。
        reason: String,
    },
    /// 操作超时。
    TimedOut {
        /// 操作名称。
        operation: String,
        /// 超时秒数。
        timeout_secs: u64,
    },
}

impl Display for AuthError {
    /// 将认证错误转换为用户可见文案。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            AuthError::InvalidConfig { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("mcp.oauthConfigError", &[("reason", reason)])
                )
            }
            AuthError::NetworkError { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("mcp.oauthNetworkRequestFailed", &[("reason", reason)])
                )
            }
            AuthError::TokenExchangeFailed { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("mcp.oauthTokenExchangeFailed", &[("reason", reason)])
                )
            }
            AuthError::RefreshFailed { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("mcp.oauthTokenRefreshFailed", &[("reason", reason)])
                )
            }
            AuthError::TokenExpired => write!(formatter, "[{code}] {}", t("mcp.oauthTokenExpired")),
            AuthError::AuthorizationDenied { reason } => {
                write!(
                    formatter,
                    "[{code}] {}",
                    t_with_params("mcp.oauthAuthorizationDenied", &[("reason", reason)])
                )
            }
            AuthError::TimedOut {
                operation,
                timeout_secs,
            } => {
                write!(
                    formatter,
                    "[{code}] OAuth 操作 {operation} 超时（{timeout_secs}s）"
                )
            }
        }
    }
}

impl AuthError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-mcp OAuth 子范围 0xP000F101–0xP000F107（主 `McpError`
    /// 占用 0xP000F001–F999 的低段）。
    pub fn error_code(&self) -> &'static str {
        match self {
            AuthError::InvalidConfig { .. } => "0xP000F101",
            AuthError::NetworkError { .. } => "0xP000F102",
            AuthError::TokenExchangeFailed { .. } => "0xP000F103",
            AuthError::RefreshFailed { .. } => "0xP000F104",
            AuthError::TokenExpired => "0xP000F105",
            AuthError::AuthorizationDenied { .. } => "0xP000F106",
            AuthError::TimedOut { .. } => "0xP000F107",
        }
    }
}

impl Error for AuthError {}

/// OAuth 配置。
///
/// 该结构保存 OAuth 2.0 授权码流程所需的配置参数。
#[derive(Debug, Clone)]
pub struct OAuthConfig {
    /// 客户端 ID。
    pub client_id: String,
    /// 客户端密钥。
    pub client_secret: String,
    /// 授权端点 URL。
    pub auth_endpoint: String,
    /// Token 端点 URL。
    pub token_endpoint: String,
    /// 重定向 URI。
    pub redirect_uri: String,
    /// 请求的权限范围列表。
    pub scopes: Vec<String>,
}

impl OAuthConfig {
    /// 创建 OAuth 配置。
    ///
    /// `client_id` 是 OAuth 客户端 ID；`client_secret` 是客户端密钥；
    /// `auth_endpoint` 是授权端点；`token_endpoint` 是 Token 端点；
    /// `redirect_uri` 是重定向 URI。
    /// 返回值校验所有字段非空，空字段返回 `AuthError::InvalidConfig`。
    pub fn new(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        auth_endpoint: impl Into<String>,
        token_endpoint: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Result<Self, AuthError> {
        let client_id = client_id.into();
        let client_secret = client_secret.into();
        let auth_endpoint = auth_endpoint.into();
        let token_endpoint = token_endpoint.into();
        let redirect_uri = redirect_uri.into();

        if client_id.trim().is_empty() {
            return Err(AuthError::InvalidConfig {
                reason: t("mcp.clientIdEmpty").to_string(),
            });
        }
        if auth_endpoint.trim().is_empty() {
            return Err(AuthError::InvalidConfig {
                reason: t("mcp.authEndpointEmpty").to_string(),
            });
        }
        if token_endpoint.trim().is_empty() {
            return Err(AuthError::InvalidConfig {
                reason: t("mcp.tokenEndpointEmpty").to_string(),
            });
        }

        Ok(Self {
            client_id,
            client_secret,
            auth_endpoint,
            token_endpoint,
            redirect_uri,
            scopes: Vec::new(),
        })
    }

    /// 设置权限范围。
    ///
    /// `scopes` 是权限范围列表；返回值是更新后的配置。
    pub fn with_scopes(mut self, scopes: Vec<String>) -> Self {
        self.scopes = scopes;
        self
    }
}

/// OAuth Token。
///
/// 该结构保存 OAuth 认证获取的访问令牌和相关信息。
#[derive(Debug, Clone)]
pub struct OAuthToken {
    /// 访问令牌。
    pub access_token: String,
    /// 刷新令牌（可选）。
    pub refresh_token: Option<String>,
    /// Token 过期时间点。
    pub expires_at: Instant,
    /// Token 权限范围。
    pub scopes: Vec<String>,
}

impl OAuthToken {
    /// 创建 OAuth Token。
    ///
    /// `access_token` 是访问令牌；`expires_in_secs` 是过期秒数；
    /// `refresh_token` 是可选的刷新令牌。
    pub fn new(access_token: String, expires_in_secs: u64, refresh_token: Option<String>) -> Self {
        Self {
            access_token,
            refresh_token,
            expires_at: Instant::now() + Duration::from_secs(expires_in_secs),
            scopes: Vec::new(),
        }
    }

    /// 判断 Token 是否已过期。
    ///
    /// 返回值为 true 表示 Token 已过期，需要刷新或重新获取。
    /// 提前 30 秒判定为过期，以留出网络请求的缓冲时间。
    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at - Duration::from_secs(30)
    }

    /// 判断是否有刷新令牌。
    ///
    /// 返回值为 true 表示可以尝试刷新 Token。
    pub fn has_refresh_token(&self) -> bool {
        self.refresh_token.is_some()
    }
}

/// OAuth 认证器。
///
/// 该结构管理 OAuth 2.0 授权码流程，支持获取授权 URL、
/// 用授权码换取 Token、刷新 Token 和获取有效的访问令牌。
#[derive(Debug)]
pub struct OAuthAuthenticator {
    /// OAuth 配置。
    config: OAuthConfig,
    /// 当前 Token。
    token: Option<OAuthToken>,
    /// HTTP 客户端。
    client: reqwest::Client,
    /// OAuth 网络请求使用的统一 Sandbox 门控。
    network_guard: Option<poem_sandbox::NetworkGuard>,
}

impl OAuthAuthenticator {
    /// 创建 OAuth 认证器。
    ///
    /// `config` 是 OAuth 配置；返回值是未认证的认证器实例。
    /// 该函数不发起网络请求。
    pub fn new(config: OAuthConfig) -> Result<Self, AuthError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| AuthError::NetworkError {
                reason: t_with_params(
                    "mcp.auth.createHttpClientFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

        Ok(Self {
            config,
            token: None,
            client,
            network_guard: None,
        })
    }

    /// 使用已有的 HTTP 客户端创建认证器。
    ///
    /// `config` 是 OAuth 配置；`client` 是预配置的 HTTP 客户端。
    pub fn with_client(config: OAuthConfig, client: reqwest::Client) -> Self {
        Self {
            config,
            token: None,
            client,
            network_guard: None,
        }
    }

    /// 设置 OAuth Token 请求的统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: poem_sandbox::NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    fn check_network_access(&self, url: &str) -> Result<(), AuthError> {
        let Some(network_guard) = self.network_guard.as_ref() else {
            return Ok(());
        };
        network_guard
            .check_url(url)
            .map_err(|error| AuthError::NetworkError {
                reason: t_with_params(
                    "mcp.oauthNetworkBlockedBySandbox",
                    &[("error", &error.to_string())],
                ),
            })
    }

    /// 获取授权 URL。
    ///
    /// `state` 是防 CSRF 的随机状态参数；返回值是用户需要访问的授权 URL。
    /// 用户在浏览器中访问该 URL 并授权后，会被重定向到 redirect_uri 并携带授权码。
    pub fn get_auth_url(&self, state: &str) -> String {
        let scope = if self.config.scopes.is_empty() {
            String::new()
        } else {
            format!(
                "&scope={}",
                urlencoding::encode(&self.config.scopes.join(" "))
            )
        };

        format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&state={}{scope}",
            self.config.auth_endpoint,
            urlencoding::encode(&self.config.client_id),
            urlencoding::encode(&self.config.redirect_uri),
            urlencoding::encode(state),
        )
    }

    /// 用授权码换取 Token。
    ///
    /// `code` 是授权码；该函数发起 HTTP POST 请求到 token_endpoint。
    /// 成功后内部保存 Token；失败返回 `AuthError`。
    ///
    /// 注意：此方法为 async，直接 await 异步请求，不再创建额外的 tokio Runtime。
    /// 如果从非 async 上下文调用，需通过 `tokio::runtime::Handle::current()` 或
    /// `spawn_blocking` 进入异步上下文后再调用。
    pub async fn exchange_code(&mut self, code: &str) -> Result<(), AuthError> {
        self.check_network_access(&self.config.token_endpoint)?;
        let client_id = self.config.client_id.clone();
        let client_secret = self.config.client_secret.clone();
        let redirect_uri = self.config.redirect_uri.clone();
        let token_endpoint = self.config.token_endpoint.clone();
        let client = self.client.clone();
        let code = code.to_string();

        // 整体超时包裹：覆盖请求发送 + 响应读取 + JSON 解析全流程
        let result =
            tokio::time::timeout(Duration::from_secs(OAUTH_OPERATION_TIMEOUT_SECS), async {
                let response = client
                    .post(&token_endpoint)
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .form(&[
                        ("grant_type", "authorization_code"),
                        ("code", &code),
                        ("redirect_uri", &redirect_uri),
                        ("client_id", &client_id),
                        ("client_secret", &client_secret),
                    ])
                    .send()
                    .await
                    .map_err(|e| AuthError::NetworkError {
                        reason: t_with_params(
                            "mcp.auth.sendTokenExchangeFailed",
                            &[("error", &e.to_string())],
                        ),
                    })?;

                record_outbound_audit(
                    OutboundAuditEvent::new(
                        OutboundAuditChannel::OAuth,
                        "exchange_code",
                        token_endpoint.clone(),
                        if response.status().is_success() {
                            "response"
                        } else {
                            "error"
                        },
                    )
                    .with_transport("https"),
                );

                if !response.status().is_success() {
                    let status = response.status().as_u16();
                    let body = response.text().await.unwrap_or_default();
                    return Err(AuthError::TokenExchangeFailed {
                        reason: format!("HTTP {status}: {body}"),
                    });
                }

                let body = response.text().await.map_err(|e| AuthError::NetworkError {
                    reason: t_with_params(
                        "mcp.auth.readTokenResponseFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;
                if let Some(error) = normalized_oauth_error_body(&body) {
                    return Err(AuthError::TokenExchangeFailed {
                        reason: error.stable_reason(),
                    });
                }

                let token_response: serde_json::Value =
                    serde_json::from_str(&body).map_err(|e| AuthError::TokenExchangeFailed {
                        reason: t_with_params(
                            "mcp.auth.parseTokenResponseFailed",
                            &[("error", &e.to_string())],
                        ),
                    })?;

                let access_token = token_response
                    .get("access_token")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AuthError::TokenExchangeFailed {
                        reason: t("mcp.responseMissingAccessToken").to_string(),
                    })?
                    .to_string();

                let expires_in = token_response
                    .get("expires_in")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(3600);

                let refresh_token = token_response
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());

                Ok(OAuthToken::new(access_token, expires_in, refresh_token))
            })
            .await
            .map_err(|_| AuthError::TimedOut {
                operation: "exchange_code".to_string(),
                timeout_secs: OAUTH_OPERATION_TIMEOUT_SECS,
            })??;

        self.token = Some(result);
        Ok(())
    }

    /// 刷新 Token。
    ///
    /// 使用保存的 refresh_token 刷新访问令牌。
    /// 成功后更新内部 Token；失败返回 `AuthError`。
    ///
    /// 注意：此方法为 async，直接 await 异步请求，不再创建额外的 tokio Runtime。
    /// 如果从非 async 上下文调用，需通过 `tokio::runtime::Handle::current()` 或
    /// `spawn_blocking` 进入异步上下文后再调用。
    pub async fn refresh_token(&mut self) -> Result<(), AuthError> {
        self.check_network_access(&self.config.token_endpoint)?;
        let refresh_token = self
            .token
            .as_ref()
            .and_then(|t| t.refresh_token.clone())
            .ok_or_else(|| AuthError::RefreshFailed {
                reason: t("mcp.noRefreshTokenAvailable").to_string(),
            })?;

        let client_id = self.config.client_id.clone();
        let client_secret = self.config.client_secret.clone();
        let token_endpoint = self.config.token_endpoint.clone();
        let client = self.client.clone();

        // 整体超时包裹：覆盖请求发送 + 响应读取 + JSON 解析全流程
        let result =
            tokio::time::timeout(Duration::from_secs(OAUTH_OPERATION_TIMEOUT_SECS), async {
                let response = client
                    .post(&token_endpoint)
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .form(&[
                        ("grant_type", "refresh_token"),
                        ("refresh_token", &refresh_token),
                        ("client_id", &client_id),
                        ("client_secret", &client_secret),
                    ])
                    .send()
                    .await
                    .map_err(|e| AuthError::NetworkError {
                        reason: t_with_params(
                            "mcp.auth.sendTokenRefreshFailed",
                            &[("error", &e.to_string())],
                        ),
                    })?;

                record_outbound_audit(
                    OutboundAuditEvent::new(
                        OutboundAuditChannel::OAuth,
                        "refresh_token",
                        token_endpoint.clone(),
                        if response.status().is_success() {
                            "response"
                        } else {
                            "error"
                        },
                    )
                    .with_transport("https"),
                );

                if !response.status().is_success() {
                    let status = response.status().as_u16();
                    let body = response.text().await.unwrap_or_default();
                    return Err(AuthError::RefreshFailed {
                        reason: format!("HTTP {status}: {body}"),
                    });
                }

                let body = response.text().await.map_err(|e| AuthError::NetworkError {
                    reason: t_with_params(
                        "mcp.auth.readRefreshResponseFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;
                if let Some(error) = normalized_oauth_error_body(&body) {
                    return Err(AuthError::RefreshFailed {
                        reason: error.stable_reason(),
                    });
                }

                let token_response: serde_json::Value =
                    serde_json::from_str(&body).map_err(|e| AuthError::RefreshFailed {
                        reason: t_with_params(
                            "mcp.auth.parseRefreshResponseFailed",
                            &[("error", &e.to_string())],
                        ),
                    })?;

                let access_token = token_response
                    .get("access_token")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AuthError::RefreshFailed {
                        reason: t("mcp.responseMissingAccessToken").to_string(),
                    })?
                    .to_string();

                let expires_in = token_response
                    .get("expires_in")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(3600);

                let new_refresh_token = token_response
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or(Some(refresh_token));

                Ok(OAuthToken::new(access_token, expires_in, new_refresh_token))
            })
            .await
            .map_err(|_| AuthError::TimedOut {
                operation: "refresh_token".to_string(),
                timeout_secs: OAUTH_OPERATION_TIMEOUT_SECS,
            })??;

        self.token = Some(result);
        Ok(())
    }

    /// 获取有效的访问令牌。
    ///
    /// 返回值是有效的访问令牌字符串。
    /// 如果 Token 已过期，会尝试自动刷新；刷新失败或无刷新令牌时返回错误。
    pub async fn get_valid_token(&mut self) -> Result<String, AuthError> {
        // 检查是否有 Token
        let token = self.token.as_ref().ok_or(AuthError::TokenExpired)?;

        // 如果 Token 未过期，直接返回
        if !token.is_expired() {
            return Ok(token.access_token.clone());
        }

        // 尝试刷新 Token
        if token.has_refresh_token() {
            self.refresh_token().await?;
            return Ok(self
                .token
                .as_ref()
                .ok_or(AuthError::TokenExpired)?
                .access_token
                .clone());
        }

        Err(AuthError::TokenExpired)
    }

    /// 判断是否已认证。
    ///
    /// 返回值为 true 表示已持有 Token（无论是否过期）。
    pub fn is_authenticated(&self) -> bool {
        self.token.is_some()
    }

    /// 清除 Token。
    ///
    /// 该函数用于登出操作，清除内部保存的 Token。
    pub fn logout(&mut self) {
        self.token = None;
    }

    /// 获取当前 Token 的脱敏摘要。
    ///
    /// 返回值用于诊断，不包含 Token 明文。
    pub fn token_summary(&self) -> String {
        match &self.token {
            Some(token) => {
                let masked = AuthPolicy::redact(&token.access_token);
                let expired = token.is_expired();
                let has_refresh = token.has_refresh_token();
                format!("token={masked}:expired={expired}:has_refresh={has_refresh}")
            }
            None => "no_token".to_string(),
        }
    }
}

/// OAuth error body。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthErrorBody {
    /// RFC 6749 error code。
    pub error: String,
    /// 可选错误描述。
    pub error_description: Option<String>,
}

impl OAuthErrorBody {
    /// 稳定错误文本。
    fn stable_reason(&self) -> String {
        match &self.error_description {
            Some(description) if !description.is_empty() => {
                format!("{}: {}", self.error, description)
            }
            _ => self.error.clone(),
        }
    }
}

/// 解析并归一化 2xx OAuth error body。
///
/// 对齐旧 TS `normalizeOAuthErrorBody`：当 token/DCR POST 返回 HTTP 200 但 body 是
/// OAuth error object 且不是 OAuth token object 时，将非标准 invalid grant 别名归一化
/// 为 `invalid_grant`。返回 None 表示 body 不是 OAuth error object 或是合法 token 响应。
pub fn normalized_oauth_error_body(body: &str) -> Option<OAuthErrorBody> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    if looks_like_oauth_token_response(&value) {
        return None;
    }
    let error = value.get("error")?.as_str()?;
    let error_description = value
        .get("error_description")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string);
    if NONSTANDARD_INVALID_GRANT_ALIASES.contains(&error) {
        return Some(OAuthErrorBody {
            error: "invalid_grant".to_string(),
            error_description: error_description
                .or_else(|| Some(format!("Server returned non-standard error code: {error}"))),
        });
    }
    Some(OAuthErrorBody {
        error: error.to_string(),
        error_description,
    })
}

/// 判断 body 是否像 OAuth token 成功响应。
fn looks_like_oauth_token_response(value: &serde_json::Value) -> bool {
    value
        .get("access_token")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty())
        .is_some()
}

/// MCP needs-auth cache entry。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct McpNeedsAuthCacheEntry {
    /// Unix epoch milliseconds，对齐 TS `Date.now()`。
    timestamp: u64,
}

/// MCP needs-auth 文件缓存。
///
/// 对齐旧 TS `mcp-needs-auth-cache.json`：server 最近返回 401 后写入缓存，
/// TTL 内连接层可直接暴露 `needs-auth`，避免批量连接时反复发起注定 401 的网络探测。
#[derive(Debug, Clone)]
pub struct McpNeedsAuthCache {
    path: PathBuf,
    ttl: Duration,
}

impl McpNeedsAuthCache {
    /// 使用旧版默认 TTL 创建缓存。
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_ttl(path, MCP_AUTH_CACHE_TTL)
    }

    /// 使用显式 TTL 创建缓存。
    pub fn with_ttl(path: impl Into<PathBuf>, ttl: Duration) -> Self {
        Self {
            path: path.into(),
            ttl,
        }
    }

    /// 返回缓存文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 判断 server 是否仍在 needs-auth TTL 内。
    pub fn is_cached(&self, server_id: &str) -> bool {
        self.is_cached_at(server_id, current_epoch_millis())
    }

    /// 写入或更新 server 的 needs-auth 缓存项。
    pub fn set_entry(&self, server_id: &str) -> std::io::Result<()> {
        self.set_entry_at(server_id, current_epoch_millis())
    }

    /// 清空 needs-auth 缓存文件。
    pub fn clear(&self) -> std::io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// 测试入口：按指定时间判断缓存。
    fn is_cached_at(&self, server_id: &str, now_millis: u64) -> bool {
        let cache = self.read_cache();
        let Some(entry) = cache.get(server_id) else {
            return false;
        };
        let age = now_millis.saturating_sub(entry.timestamp);
        age < duration_millis(self.ttl)
    }

    /// 测试入口：按指定时间写入缓存。
    fn set_entry_at(&self, server_id: &str, now_millis: u64) -> std::io::Result<()> {
        let mut cache = self.read_cache();
        cache.insert(
            server_id.to_string(),
            McpNeedsAuthCacheEntry {
                timestamp: now_millis,
            },
        );
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string(&cache).map_err(std::io::Error::other)?;
        std::fs::write(&self.path, json)
    }

    /// 读取缓存；文件缺失、损坏或结构不匹配时对齐 TS catch(() => ({}))。
    fn read_cache(&self) -> BTreeMap<String, McpNeedsAuthCacheEntry> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return BTreeMap::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }
}

/// 当前 Unix epoch milliseconds。
fn current_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Duration 转毫秒。
fn duration_millis(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

/// MCP 远程 OAuth 配置摘要。
///
/// 该结构承接旧 TS `McpSSEServerConfig | McpHTTPServerConfig` 中用于
/// `hasMcpDiscoveryButNoToken` 的 OAuth 字段。完整 server config 仍由上层配置层维护。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpOAuthServerConfig {
    /// 是否启用 XAA。旧版 XAA server 即使没有 access/refresh token，也可能通过 id_token 静默恢复。
    pub xaa: bool,
}

impl McpOAuthServerConfig {
    /// 创建 OAuth server config 摘要。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置 XAA 标志。
    pub fn with_xaa(mut self, xaa: bool) -> Self {
        self.xaa = xaa;
        self
    }
}

/// secure storage 中单个 MCP OAuth discovery/token 条目摘要。
///
/// 旧版 `hasMcpDiscoveryButNoToken` 只需要知道条目是否存在，以及是否持有
/// `accessToken` 或 `refreshToken`；其它 discovery metadata 由 OAuth flow 使用。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct McpOAuthStorageEntry {
    /// access token 是否存在。
    pub access_token: Option<String>,
    /// refresh token 是否存在。
    pub refresh_token: Option<String>,
}

impl McpOAuthStorageEntry {
    /// 创建无 token 的 discovery 条目。
    pub fn discovery_only() -> Self {
        Self::default()
    }

    /// 创建 access token 条目。
    pub fn with_access_token(token: impl Into<String>) -> Self {
        Self {
            access_token: Some(token.into()),
            refresh_token: None,
        }
    }

    /// 创建 refresh token 条目。
    pub fn with_refresh_token(token: impl Into<String>) -> Self {
        Self {
            access_token: None,
            refresh_token: Some(token.into()),
        }
    }
}

/// 旧版 MCP OAuth server key 所需的远程 server 配置摘要。
///
/// TS `getServerKey(serverName, serverConfig)` 只纳入 `type`、`url` 和
/// `headers || {}`；命令、环境变量等 stdio 字段不参与 OAuth 凭据隔离。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpOAuthServerKeyConfig {
    /// 传输类型，旧版通常为 `sse` 或 `http` / `streamable_http`。
    pub server_type: String,
    /// 远程 server URL。
    pub url: String,
    /// HTTP headers；序列化时按 key 排序，稳定对齐 JSON.stringify 普通对象插入顺序。
    pub headers: BTreeMap<String, String>,
}

impl McpOAuthServerKeyConfig {
    /// 创建不带 headers 的 server key config。
    pub fn new(server_type: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            server_type: server_type.into(),
            url: url.into(),
            headers: BTreeMap::new(),
        }
    }

    /// 添加 header。
    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(key.into(), value.into());
        self
    }
}

/// 生成旧版 secure storage 使用的 MCP OAuth server key。
///
/// 对齐 TS：
/// `jsonStringify({ type, url, headers: headers || {} })` ->
/// `sha256(...).hex().substring(0, 16)` -> `${serverName}|${hash}`。
pub fn get_server_key(server_name: &str, server_config: &McpOAuthServerKeyConfig) -> String {
    #[derive(Serialize)]
    struct LegacyServerKeyConfig<'a> {
        #[serde(rename = "type")]
        server_type: &'a str,
        url: &'a str,
        headers: &'a BTreeMap<String, String>,
    }

    let config_json = serde_json::to_string(&LegacyServerKeyConfig {
        server_type: &server_config.server_type,
        url: &server_config.url,
        headers: &server_config.headers,
    })
    .expect("serializing MCP OAuth server key config should not fail");
    let digest = Sha256::digest(config_json.as_bytes());
    let digest_hex = format!("{digest:x}");
    format!("{server_name}|{}", &digest_hex[..16])
}

/// 判断是否已经有 OAuth discovery 但没有 token。
///
/// 对齐旧 TS `hasMcpDiscoveryButNoToken`：当 secure storage 有该 server 的 discovery
/// 条目但没有 access/refresh token 时，连接探测必然 401，应直接进入 needs-auth。
/// XAA server 在 XAA 启用时例外，因为可以通过 cached id_token 静默恢复。
pub fn has_mcp_discovery_but_no_token(
    server_config: &McpOAuthServerConfig,
    storage_entry: Option<&McpOAuthStorageEntry>,
    xaa_enabled: bool,
) -> bool {
    if xaa_enabled && server_config.xaa {
        return false;
    }
    let Some(entry) = storage_entry else {
        return false;
    };
    entry.access_token.is_none() && entry.refresh_token.is_none()
}

/// 从 `WWW-Authenticate` header 中提取 MCP OAuth step-up scope。
///
/// 对齐旧 TS `wrapFetchWithStepUpDetection`：仅当响应状态为 403 且 header
/// 包含 `insufficient_scope` 时，才匹配 `scope=(?:"([^"]+)"|([^\s,]+))`。
/// 返回值用于让 auth provider 跳过 refresh-token 路径，进入可提升 scope 的 PKCE flow。
pub fn detect_step_up_scope(status: u16, www_authenticate: Option<&str>) -> Option<String> {
    if status != 403 {
        return None;
    }
    let header = www_authenticate?;
    if !header.contains("insufficient_scope") {
        return None;
    }
    extract_www_auth_scope(header)
}

fn extract_www_auth_scope(header: &str) -> Option<String> {
    let scope_index = header.find("scope=")?;
    let rest = &header[scope_index + "scope=".len()..];
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find('"')?;
        let scope = &quoted[..end];
        if scope.is_empty() {
            None
        } else {
            Some(scope.to_string())
        }
    } else {
        let end = rest.find(|ch: char| ch.is_whitespace() || ch == ',');
        let scope = match end {
            Some(index) => &rest[..index],
            None => rest,
        };
        if scope.is_empty() {
            None
        } else {
            Some(scope.to_string())
        }
    }
}

/// 从 OAuth/OIDC authorization server metadata 中提取 scope。
///
/// 对齐旧 TS `getScopeFromMetadata`：
/// 1. 非标准 `scope` 字符串优先；
/// 2. 其次使用非标准 `default_scope` 字符串；
/// 3. 最后将标准 `scopes_supported` 数组用空格连接。
pub fn get_scope_from_metadata(metadata: Option<&serde_json::Value>) -> Option<String> {
    let metadata = metadata?;
    if let Some(scope) = metadata.get("scope").and_then(serde_json::Value::as_str) {
        return Some(scope.to_string());
    }
    if let Some(default_scope) = metadata
        .get("default_scope")
        .and_then(serde_json::Value::as_str)
    {
        return Some(default_scope.to_string());
    }
    let scopes = metadata
        .get("scopes_supported")
        .and_then(serde_json::Value::as_array)?;
    Some(
        scopes
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// OAuth authorization server metadata discovery 的下一步动作。
///
/// 该枚举只表达旧 TS `fetchAuthServerMetadata` 中可纯函数化的决策，不执行网络请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthServerMetadataDiscoveryStep {
    /// 使用用户显式配置的 `authServerMetadataUrl`。
    ConfiguredMetadataUrl(String),
    /// 先走 SDK/RFC 9728 -> RFC 8414 discovery，失败后可对带 path 的 MCP URL 做 path-aware fallback。
    SdkDiscoveryWithPathAwareFallback(String),
    /// 只走 SDK/RFC 9728 -> RFC 8414 discovery；root URL 不重复做 path-aware fallback。
    SdkDiscoveryOnly,
}

/// 计算 OAuth AS metadata discovery 的旧版决策。
///
/// 对齐 TS `fetchAuthServerMetadata` 的非网络部分：
/// - 显式 `authServerMetadataUrl` 必须使用 `https://`；
/// - 没有显式 URL 时先由 SDK 执行 RFC 9728 -> RFC 8414；
/// - SDK 链失败后，只有 MCP server URL 有 path 组件时才做 path-aware fallback。
pub fn auth_server_metadata_discovery_step(
    server_url: &str,
    configured_metadata_url: Option<&str>,
) -> Result<AuthServerMetadataDiscoveryStep, AuthError> {
    if let Some(configured) = configured_metadata_url {
        if !configured.starts_with("https://") {
            return Err(AuthError::InvalidConfig {
                reason: format!("authServerMetadataUrl must use https:// (got: {configured})"),
            });
        }
        return Ok(AuthServerMetadataDiscoveryStep::ConfiguredMetadataUrl(
            configured.to_string(),
        ));
    }

    let parsed = url::Url::parse(server_url).map_err(|error| AuthError::InvalidConfig {
        reason: format!("Invalid MCP server URL for OAuth metadata discovery: {error}"),
    })?;

    if parsed.path() == "/" {
        Ok(AuthServerMetadataDiscoveryStep::SdkDiscoveryOnly)
    } else {
        Ok(AuthServerMetadataDiscoveryStep::SdkDiscoveryWithPathAwareFallback(parsed.to_string()))
    }
}

/// URL 编码工具。
///
/// 提供简单的 URL 编码功能，用于构造 OAuth 授权 URL。
pub mod urlencoding {
    /// URL 编码字符串。
    ///
    /// `input` 是待编码字符串；返回值是编码后的字符串。
    /// 该函数只编码非 ASCII 字符和特殊字符。
    pub fn encode(input: &str) -> String {
        let mut encoded = String::with_capacity(input.len() * 3);
        for byte in input.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    encoded.push(byte as char);
                }
                b' ' => {
                    encoded.push('+');
                }
                _ => {
                    encoded.push_str(&format!("%{byte:02X}"));
                }
            }
        }
        encoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- AuthPolicy 测试 ----

    /// 校验无 token 策略允许所有请求。
    #[test]
    fn auth_policy_no_token_allows_all() {
        let policy = AuthPolicy::default();
        assert_eq!(policy.authorize(None), AuthDecision::Allow);
        assert_eq!(policy.authorize(Some("any")), AuthDecision::Allow);
    }

    /// 校验有 token 策略只允许匹配的 token。
    #[test]
    fn auth_policy_with_token_requires_match() {
        let policy = AuthPolicy {
            expected_token: Some("secret".to_string()),
        };
        assert_eq!(policy.authorize(Some("secret")), AuthDecision::Allow);
        assert_eq!(policy.authorize(Some("wrong")), AuthDecision::Deny);
        assert_eq!(policy.authorize(None), AuthDecision::Deny);
    }

    /// 校验 token 脱敏。
    #[test]
    fn auth_policy_redact_token() {
        assert_eq!(AuthPolicy::redact("ab"), "****");
        assert_eq!(AuthPolicy::redact("abcd"), "****");
        assert_eq!(AuthPolicy::redact("abcdefgh"), "ab****gh");
        assert_eq!(AuthPolicy::redact("sk-1234567890"), "sk****90");
    }

    // ---- OAuthConfig 测试 ----

    /// 校验 OAuth 配置创建成功。
    #[test]
    fn oauth_config_creation() {
        let config = OAuthConfig::new(
            "client-id",
            "client-secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        );
        assert!(config.is_ok());
    }

    /// 校验空 client_id 被拒绝。
    #[test]
    fn oauth_config_empty_client_id_fails() {
        let config = OAuthConfig::new(
            "",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        );
        assert!(matches!(config, Err(AuthError::InvalidConfig { .. })));
    }

    /// 校验空 auth_endpoint 被拒绝。
    #[test]
    fn oauth_config_empty_auth_endpoint_fails() {
        let config = OAuthConfig::new(
            "client-id",
            "secret",
            "",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        );
        assert!(matches!(config, Err(AuthError::InvalidConfig { .. })));
    }

    /// 校验空 token_endpoint 被拒绝。
    #[test]
    fn oauth_config_empty_token_endpoint_fails() {
        let config = OAuthConfig::new(
            "client-id",
            "secret",
            "https://auth.example.com/authorize",
            "",
            "http://localhost:8080/callback",
        );
        assert!(matches!(config, Err(AuthError::InvalidConfig { .. })));
    }

    /// 校验 with_scopes 设置权限范围。
    #[test]
    fn oauth_config_with_scopes() {
        let config = OAuthConfig::new(
            "client-id",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap()
        .with_scopes(vec!["read".to_string(), "write".to_string()]);

        assert_eq!(config.scopes, vec!["read", "write"]);
    }

    // ---- OAuthToken 测试 ----

    /// 校验 Token 未过期。
    #[test]
    fn oauth_token_not_expired() {
        let token = OAuthToken::new("access-token".to_string(), 3600, None);
        assert!(!token.is_expired());
        assert!(!token.has_refresh_token());
    }

    /// 校验 Token 已过期。
    #[test]
    fn oauth_token_expired() {
        let token = OAuthToken {
            access_token: "expired".to_string(),
            refresh_token: None,
            expires_at: Instant::now() - Duration::from_secs(100),
            scopes: Vec::new(),
        };
        assert!(token.is_expired());
    }

    /// 校验 Token 有刷新令牌。
    #[test]
    fn oauth_token_with_refresh() {
        let token = OAuthToken::new("access".to_string(), 3600, Some("refresh".to_string()));
        assert!(token.has_refresh_token());
    }

    // ---- OAuthAuthenticator 测试 ----

    /// 校验认证器创建成功。
    #[test]
    fn oauth_authenticator_creation() {
        let config = OAuthConfig::new(
            "client-id",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap();
        let auth = OAuthAuthenticator::new(config);
        assert!(auth.is_ok());
        assert!(!auth.unwrap().is_authenticated());
    }

    /// 校验授权 URL 格式正确。
    #[test]
    fn oauth_authenticator_auth_url() {
        let config = OAuthConfig::new(
            "my-client",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap();
        let auth = OAuthAuthenticator::new(config).unwrap();
        let url = auth.get_auth_url("random-state");

        assert!(url.contains("response_type=code"));
        assert!(url.contains("client_id=my-client"));
        assert!(url.contains("state=random-state"));
        assert!(url.contains("redirect_uri="));
    }

    /// 校验授权 URL 包含权限范围。
    #[test]
    fn oauth_authenticator_auth_url_with_scopes() {
        let config = OAuthConfig::new(
            "client",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap()
        .with_scopes(vec!["read".to_string(), "write".to_string()]);
        let auth = OAuthAuthenticator::new(config).unwrap();
        let url = auth.get_auth_url("state");

        assert!(url.contains("scope=read"));
    }

    /// 校验未认证时获取 token 失败。
    #[test]
    fn oauth_authenticator_no_token_fails() {
        let config = OAuthConfig::new(
            "client",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap();
        let mut auth = OAuthAuthenticator::new(config).unwrap();

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let result = runtime.block_on(auth.get_valid_token());
        assert!(matches!(result, Err(AuthError::TokenExpired)));
    }

    #[test]
    fn oauth_exchange_obeys_network_guard_before_request() {
        let config = OAuthConfig::new(
            "client",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap();
        let mut auth = OAuthAuthenticator::new(config).unwrap().with_network_guard(
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
                .with_enforcement(true),
        );

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let error = runtime.block_on(auth.exchange_code("code")).unwrap_err();
        assert!(
            matches!(error, AuthError::NetworkError { ref reason } if reason.contains("Sandbox") && reason.contains("denies all network access"))
        );
    }

    #[test]
    fn oauth_refresh_obeys_network_guard_before_request() {
        let config = OAuthConfig::new(
            "client",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap();
        let mut auth = OAuthAuthenticator::new(config).unwrap().with_network_guard(
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
                .with_enforcement(true),
        );
        auth.token = Some(OAuthToken::new(
            "expired".to_string(),
            0,
            Some("refresh".to_string()),
        ));

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let error = runtime.block_on(auth.refresh_token()).unwrap_err();
        assert!(
            matches!(error, AuthError::NetworkError { ref reason } if reason.contains("Sandbox") && reason.contains("denies all network access"))
        );
    }

    /// 校验登出清除 Token。
    #[test]
    fn oauth_authenticator_logout() {
        let config = OAuthConfig::new(
            "client",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap();
        let mut auth = OAuthAuthenticator::new(config).unwrap();
        assert!(!auth.is_authenticated());

        // 手动设置 token
        auth.token = Some(OAuthToken::new("test".to_string(), 3600, None));
        assert!(auth.is_authenticated());

        auth.logout();
        assert!(!auth.is_authenticated());
    }

    /// 校验 token_summary 脱敏。
    #[test]
    fn oauth_authenticator_token_summary() {
        let config = OAuthConfig::new(
            "client",
            "secret",
            "https://auth.example.com/authorize",
            "https://auth.example.com/token",
            "http://localhost:8080/callback",
        )
        .unwrap();
        let mut auth = OAuthAuthenticator::new(config).unwrap();

        // 无 token
        assert_eq!(auth.token_summary(), "no_token");

        // 有 token
        auth.token = Some(OAuthToken::new("sk-1234567890".to_string(), 3600, None));
        let summary = auth.token_summary();
        assert!(summary.contains("token="));
        assert!(!summary.contains("sk-1234567890"));
    }

    /// 校验 2xx OAuth error body 会被识别，避免被当作缺少 access_token 的普通解析失败。
    #[test]
    fn normalized_oauth_error_body_detects_standard_error() {
        let error = normalized_oauth_error_body(
            r#"{"error":"invalid_client","error_description":"bad client"}"#,
        )
        .unwrap();

        assert_eq!(error.error, "invalid_client");
        assert_eq!(error.error_description.as_deref(), Some("bad client"));
        assert_eq!(error.stable_reason(), "invalid_client: bad client");
    }

    /// 校验 Slack 等非标准 refresh-token 错误码归一化为 invalid_grant。
    #[test]
    fn normalized_oauth_error_body_normalizes_invalid_grant_aliases() {
        for alias in [
            "invalid_refresh_token",
            "expired_refresh_token",
            "token_expired",
        ] {
            let body = format!(r#"{{"error":"{alias}"}}"#);
            let error = normalized_oauth_error_body(&body).unwrap();
            assert_eq!(error.error, "invalid_grant");
            assert!(error.error_description.as_deref().unwrap().contains(alias));
        }
    }

    /// 校验合法 token 响应不会被 error 字段误伤。
    #[test]
    fn normalized_oauth_error_body_ignores_token_success_response() {
        let error = normalized_oauth_error_body(
            r#"{"access_token":"access","token_type":"Bearer","error":"ignored"}"#,
        );

        assert!(error.is_none());
    }

    /// 校验非 OAuth JSON body 不触发归一化。
    #[test]
    fn normalized_oauth_error_body_ignores_non_oauth_json() {
        assert!(normalized_oauth_error_body(r#"{"message":"not oauth"}"#).is_none());
        assert!(normalized_oauth_error_body("not-json").is_none());
    }

    /// 校验 needs-auth cache 文件缺失时按空缓存处理。
    #[test]
    fn needs_auth_cache_missing_file_is_empty() {
        let path = temp_auth_cache_path("missing");
        let cache = McpNeedsAuthCache::with_ttl(&path, Duration::from_millis(1_000));

        assert!(!cache.is_cached_at("github", 1_000));
        assert!(cache.clear().is_ok());
    }

    /// 校验 needs-auth cache 写入后 TTL 内命中，过期后不命中。
    #[test]
    fn needs_auth_cache_entry_respects_ttl() {
        let path = temp_auth_cache_path("ttl");
        let cache = McpNeedsAuthCache::with_ttl(&path, Duration::from_millis(1_000));

        cache.set_entry_at("github", 10_000).unwrap();

        assert!(cache.is_cached_at("github", 10_999));
        assert!(!cache.is_cached_at("github", 11_000));
        assert!(!cache.is_cached_at("slack", 10_999));
        cache.clear().unwrap();
    }

    /// 校验写入时会创建父目录并保留旧 server 项。
    #[test]
    fn needs_auth_cache_set_entry_creates_parent_and_preserves_existing_entries() {
        let path = temp_auth_cache_path("preserve").join("nested/cache.json");
        let cache = McpNeedsAuthCache::with_ttl(&path, Duration::from_millis(1_000));

        cache.set_entry_at("github", 1_000).unwrap();
        cache.set_entry_at("slack", 1_500).unwrap();

        assert!(cache.is_cached_at("github", 1_999));
        assert!(cache.is_cached_at("slack", 1_999));
        cache.clear().unwrap();
    }

    /// 校验损坏 JSON 对齐 TS catch(() => ({}))，按空缓存处理。
    #[test]
    fn needs_auth_cache_malformed_json_is_empty() {
        let path = temp_auth_cache_path("malformed");
        std::fs::write(&path, "{not-json").unwrap();
        let cache = McpNeedsAuthCache::with_ttl(&path, Duration::from_millis(1_000));

        assert!(!cache.is_cached_at("github", 1_000));
        cache.clear().unwrap();
    }

    /// 校验已有 discovery 但没有 access/refresh token 时进入 needs-auth。
    #[test]
    fn discovery_but_no_token_returns_true() {
        let config = McpOAuthServerConfig::new();
        let entry = McpOAuthStorageEntry::discovery_only();

        assert!(has_mcp_discovery_but_no_token(&config, Some(&entry), false));
    }

    /// 校验没有 discovery storage entry 时不会跳过连接探测。
    #[test]
    fn no_discovery_entry_returns_false() {
        let config = McpOAuthServerConfig::new();

        assert!(!has_mcp_discovery_but_no_token(&config, None, false));
    }

    /// 校验已有任一 token 时不会按 needs-auth cache 处理。
    #[test]
    fn discovery_with_any_token_returns_false() {
        let config = McpOAuthServerConfig::new();
        let access = McpOAuthStorageEntry::with_access_token("access");
        let refresh = McpOAuthStorageEntry::with_refresh_token("refresh");

        assert!(!has_mcp_discovery_but_no_token(
            &config,
            Some(&access),
            false
        ));
        assert!(!has_mcp_discovery_but_no_token(
            &config,
            Some(&refresh),
            false
        ));
    }

    /// 校验 XAA 启用时保留静默恢复路径，不直接进入 needs-auth。
    #[test]
    fn xaa_enabled_server_with_discovery_but_no_token_returns_false() {
        let config = McpOAuthServerConfig::new().with_xaa(true);
        let entry = McpOAuthStorageEntry::discovery_only();

        assert!(!has_mcp_discovery_but_no_token(&config, Some(&entry), true));
        assert!(has_mcp_discovery_but_no_token(&config, Some(&entry), false));
    }

    /// 校验 server key 与旧 TS JSON.stringify + sha256 前 16 位一致。
    #[test]
    fn server_key_matches_legacy_json_hash_without_headers() {
        let config = McpOAuthServerKeyConfig::new("sse", "https://mcp.example.com/sse");

        assert_eq!(
            get_server_key("example", &config),
            "example|104dd90618050857"
        );
    }

    /// 校验带 headers 的 server key 与旧 TS 兼容。
    #[test]
    fn server_key_matches_legacy_json_hash_with_headers() {
        let config = McpOAuthServerKeyConfig::new("http", "https://mcp.example.com/mcp")
            .with_header("Authorization", "Bearer test")
            .with_header("X-Team", "poem");

        assert_eq!(
            get_server_key("example", &config),
            "example|97a042174c5b6e15"
        );
    }

    /// 校验 403 insufficient_scope 可提取带引号的 step-up scope。
    #[test]
    fn detects_quoted_step_up_scope() {
        let header = r#"Bearer error="insufficient_scope", scope="repo read:user""#;

        assert_eq!(
            detect_step_up_scope(403, Some(header)).as_deref(),
            Some("repo read:user")
        );
    }

    /// 校验 403 insufficient_scope 可提取未加引号的 step-up scope。
    #[test]
    fn detects_unquoted_step_up_scope() {
        let header = r#"Bearer error="insufficient_scope", scope=read:org, realm="mcp""#;

        assert_eq!(
            detect_step_up_scope(403, Some(header)).as_deref(),
            Some("read:org")
        );
    }

    /// 校验非 403 不会触发 step-up。
    #[test]
    fn step_up_scope_requires_403() {
        let header = r#"Bearer error="insufficient_scope", scope="repo""#;

        assert!(detect_step_up_scope(401, Some(header)).is_none());
    }

    /// 校验没有 insufficient_scope 时不会误提取 scope。
    #[test]
    fn step_up_scope_requires_insufficient_scope_marker() {
        let header = r#"Bearer error="invalid_token", scope="repo""#;

        assert!(detect_step_up_scope(403, Some(header)).is_none());
    }

    /// 校验空 scope 不会标记 step-up pending。
    #[test]
    fn step_up_scope_ignores_empty_scope() {
        assert!(detect_step_up_scope(403, Some(r#"Bearer insufficient_scope scope="""#)).is_none());
        assert!(detect_step_up_scope(403, Some("Bearer insufficient_scope scope=,")).is_none());
    }

    /// 校验 metadata scope 字段优先级对齐旧 TS。
    #[test]
    fn scope_from_metadata_prefers_scope_then_default_scope() {
        let metadata = serde_json::json!({
            "scope": "repo user",
            "default_scope": "default",
            "scopes_supported": ["fallback"]
        });

        assert_eq!(
            get_scope_from_metadata(Some(&metadata)).as_deref(),
            Some("repo user")
        );

        let metadata = serde_json::json!({
            "scope": 42,
            "default_scope": "default read",
            "scopes_supported": ["fallback"]
        });

        assert_eq!(
            get_scope_from_metadata(Some(&metadata)).as_deref(),
            Some("default read")
        );
    }

    /// 校验 metadata scopes_supported 回退用空格连接。
    #[test]
    fn scope_from_metadata_joins_scopes_supported() {
        let metadata = serde_json::json!({
            "scopes_supported": ["read", "write", "admin"]
        });

        assert_eq!(
            get_scope_from_metadata(Some(&metadata)).as_deref(),
            Some("read write admin")
        );
    }

    /// 校验无可用 scope metadata 时返回 None。
    #[test]
    fn scope_from_metadata_returns_none_without_scope_fields() {
        let metadata = serde_json::json!({
            "scope": ["not", "string"],
            "default_scope": false,
            "scopes_supported": "read write"
        });

        assert!(get_scope_from_metadata(Some(&metadata)).is_none());
        assert!(get_scope_from_metadata(None).is_none());
    }

    /// 校验显式 authServerMetadataUrl 必须是 https。
    #[test]
    fn metadata_discovery_accepts_only_https_configured_url() {
        assert_eq!(
            auth_server_metadata_discovery_step(
                "https://mcp.example.com/mcp",
                Some("https://auth.example.com/.well-known/oauth-authorization-server")
            )
            .unwrap(),
            AuthServerMetadataDiscoveryStep::ConfiguredMetadataUrl(
                "https://auth.example.com/.well-known/oauth-authorization-server".to_string()
            )
        );

        let error = auth_server_metadata_discovery_step(
            "https://mcp.example.com/mcp",
            Some("http://auth.example.com/.well-known/oauth-authorization-server"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("must use https://"));
    }

    /// 校验 root URL 不重复执行 path-aware fallback。
    #[test]
    fn metadata_discovery_root_url_uses_sdk_discovery_only() {
        assert_eq!(
            auth_server_metadata_discovery_step("https://mcp.example.com/", None).unwrap(),
            AuthServerMetadataDiscoveryStep::SdkDiscoveryOnly
        );
    }

    /// 校验带 path 的 MCP URL 保留旧版 path-aware metadata fallback。
    #[test]
    fn metadata_discovery_path_url_uses_path_aware_fallback() {
        assert_eq!(
            auth_server_metadata_discovery_step("https://mcp.example.com/team/mcp", None).unwrap(),
            AuthServerMetadataDiscoveryStep::SdkDiscoveryWithPathAwareFallback(
                "https://mcp.example.com/team/mcp".to_string()
            )
        );
    }

    /// 生成测试用 needs-auth cache 路径。
    fn temp_auth_cache_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "poem-mcp-needs-auth-cache-{name}-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    // ---- URL 编码测试 ----

    /// 校验 URL 编码基本功能。
    #[test]
    fn url_encoding_basic() {
        assert_eq!(urlencoding::encode("hello"), "hello");
        assert_eq!(urlencoding::encode("hello world"), "hello+world");
        assert_eq!(urlencoding::encode("hello&world"), "hello%26world");
    }

    /// 校验 URL 编码特殊字符。
    #[test]
    fn url_encoding_special_chars() {
        assert_eq!(urlencoding::encode("a=b"), "a%3Db");
        assert_eq!(urlencoding::encode("a/b"), "a%2Fb");
        assert_eq!(urlencoding::encode("a?b"), "a%3Fb");
    }

    /// 校验 URL 编码中文。
    #[test]
    fn url_encoding_chinese() {
        let encoded = urlencoding::encode("你好");
        assert!(encoded.contains("%"));
    }

    // ---- AuthError 测试 ----

    /// 校验 AuthError Display。
    #[test]
    fn auth_error_display() {
        let err = AuthError::InvalidConfig {
            reason: "test".to_string(),
        };
        let display = err.to_string();
        assert!(display.starts_with("[0xP000F101]"));
        assert!(display.contains("test"));

        let err = AuthError::TokenExpired;
        assert!(err.to_string().starts_with("[0xP000F105]"));
    }
}
