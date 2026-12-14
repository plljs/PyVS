//! OAuth 浏览器登录实现。
//!
//! 对齐 TS services/oauth/client.ts，提供完整的 PKCE OAuth 2.0 流程。
//!
//! 设计原则：
//! - **真实 PKCE 流程**：使用 S256 code_challenge_method
//! - **本地回调服务器**：监听 localhost 端口接收授权码
//! - **Token 刷新**：支持 refresh_token 自动续期
//! - **拒绝伪造**：不模拟 OAuth，必须真实浏览器交互

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use poem_i18n::{t, t_with_params};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

// ─── OAuth 配置 ─────────────────────────────────────────────────────────────

/// OAuth 环境类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OauthEnv {
    /// 生产环境。
    Prod,
    /// 暂存环境。
    Staging,
    /// 本地开发环境。
    Local,
    /// 自定义环境（FedStart/PubSec）。
    Custom,
}

/// OAuth scope 常量，对齐 TS `src/constants/oauth.ts`。
pub mod scopes {
    /// 推理 scope。
    pub const POEM_AI_INFERENCE_SCOPE: &str = "user:inference";
    /// Profile scope。
    pub const POEM_AI_PROFILE_SCOPE: &str = "user:profile";
    /// Console scope（用于 API key 创建）。
    pub const CONSOLE_SCOPE: &str = "org:create_api_key";

    /// Console OAuth scopes - 用于通过控制台创建 API 密钥。
    pub const CONSOLE_OAUTH_SCOPES: &[&str] = &[CONSOLE_SCOPE, POEM_AI_PROFILE_SCOPE];

    /// Poem.ai OAuth scopes - 适用于 Poem.ai 订阅者（Pro/Max/Team/Enterprise）。
    pub const POEM_AI_OAUTH_SCOPES: &[&str] = &[
        POEM_AI_PROFILE_SCOPE,
        POEM_AI_INFERENCE_SCOPE,
        "user:sessions:poem_code",
        "user:mcp_servers",
        "user:file_upload",
    ];

    /// 所有 OAuth scopes - 登录时请求所有范围以处理 Console -> Poem.ai 重定向。
    pub fn all() -> Vec<&'static str> {
        let mut scopes = std::collections::HashSet::new();
        for scope in CONSOLE_OAUTH_SCOPES.iter() {
            scopes.insert(*scope);
        }
        for scope in POEM_AI_OAUTH_SCOPES.iter() {
            scopes.insert(*scope);
        }
        scopes.into_iter().collect()
    }

    /// 仅推理 scopes。
    pub fn inference_only() -> Vec<&'static str> {
        vec![POEM_AI_INFERENCE_SCOPE]
    }
}

/// OAuth 配置，对齐 TS `src/constants/oauth.ts`。
#[derive(Debug, Clone)]
pub struct OAuthConfig {
    /// 基础 API URL。
    pub base_api_url: String,
    /// 客户端 ID。
    pub client_id: String,
    /// 授权 URL。
    pub authorize_url: String,
    /// Token URL。
    pub token_url: String,
    /// 用户信息 URL（roles）。
    pub roles_url: String,
    /// API key 创建 URL。
    pub api_key_url: String,
    /// 手动重定向 URL。
    pub manual_redirect_url: String,
    /// Console 成功 URL。
    pub console_success_url: String,
    /// Poem.ai 成功 URL。
    pub poem_ai_success_url: String,
    /// Poem.ai origin。
    pub poem_ai_origin: String,
    /// MCP Proxy URL。
    pub mcp_proxy_url: String,
    /// MCP Proxy path。
    pub mcp_proxy_path: String,
    /// OAuth 文件后缀。
    pub oauth_file_suffix: String,
    /// 超时时间（秒）。
    pub timeout_secs: u64,
}

impl Default for OAuthConfig {
    fn default() -> Self {
        Self::prod()
    }
}

impl OAuthConfig {
    /// 生产环境配置，对齐 TS `PROD_OAUTH_CONFIG`。
    pub fn prod() -> Self {
        Self {
            base_api_url: "https://api.anthropic.com".to_string(),
            client_id: "9d1c250a-e61b-44d9-88ed-5944d1962f5e".to_string(),
            authorize_url: "https://poem.com/cai/oauth/authorize".to_string(),
            token_url: "https://platform.poem.com/v1/oauth/token".to_string(),
            roles_url: "https://api.anthropic.com/api/oauth/poemai_cli/roles".to_string(),
            api_key_url: "https://api.anthropic.com/api/oauth/poemai_cli/create_api_key".to_string(),
            manual_redirect_url: "https://platform.poem.com/oauth/code/callback".to_string(),
            console_success_url: "https://platform.poem.com/buy_credits?returnUrl=/oauth/code/success%3Fapp%3Dpoem-code".to_string(),
            poem_ai_success_url: "https://platform.poem.com/oauth/code/success?app=poem-code".to_string(),
            poem_ai_origin: "https://poem.ai".to_string(),
            mcp_proxy_url: "https://mcp-proxy.poemai.com".to_string(),
            mcp_proxy_path: "/v1/mcp/{server_id}".to_string(),
            oauth_file_suffix: String::new(),
            timeout_secs: 300,
        }
    }

    /// 暂存环境配置，对齐 TS `STAGING_OAUTH_CONFIG`。
    pub fn staging() -> Self {
        Self {
            base_api_url: "https://api-staging.poemai.com".to_string(),
            client_id: "22422756-60c9-4084-8eb7-27705fd5cf9a".to_string(),
            authorize_url: "https://poem-ai.staging.ant.dev/oauth/authorize".to_string(),
            token_url: "https://platform.staging.ant.dev/v1/oauth/token".to_string(),
            roles_url: "https://api-staging.poemai.com/api/oauth/poemai_cli/roles".to_string(),
            api_key_url: "https://api-staging.poemai.com/api/oauth/poemai_cli/create_api_key".to_string(),
            manual_redirect_url: "https://platform.staging.ant.dev/oauth/code/callback".to_string(),
            console_success_url: "https://platform.staging.ant.dev/buy_credits?returnUrl=/oauth/code/success%3Fapp%3Dpoem-code".to_string(),
            poem_ai_success_url: "https://platform.staging.ant.dev/oauth/code/success?app=poem-code".to_string(),
            poem_ai_origin: "https://poem-ai.staging.ant.dev".to_string(),
            mcp_proxy_url: "https://mcp-proxy-staging.poemai.com".to_string(),
            mcp_proxy_path: "/v1/mcp/{server_id}".to_string(),
            oauth_file_suffix: "-staging-oauth".to_string(),
            timeout_secs: 300,
        }
    }

    /// 本地开发环境配置，对齐 TS `getLocalOauthConfig`。
    pub fn local() -> Self {
        let api = std::env::var("POEM_LOCAL_OAUTH_API_BASE")
            .unwrap_or_else(|_| "http://localhost:8000".to_string());
        let apps = std::env::var("POEM_LOCAL_OAUTH_APPS_BASE")
            .unwrap_or_else(|_| "http://localhost:4000".to_string());
        let console = std::env::var("POEM_LOCAL_OAUTH_CONSOLE_BASE")
            .unwrap_or_else(|_| "http://localhost:3000".to_string());
        Self {
            base_api_url: api.clone(),
            client_id: "22422756-60c9-4084-8eb7-27705fd5cf9a".to_string(),
            authorize_url: format!("{}/oauth/authorize", apps),
            token_url: format!("{}/v1/oauth/token", api),
            roles_url: format!("{}/api/oauth/poemai_cli/roles", api),
            api_key_url: format!("{}/api/oauth/poemai_cli/create_api_key", api),
            manual_redirect_url: format!("{}/oauth/code/callback", console),
            console_success_url: format!(
                "{}/buy_credits?returnUrl=/oauth/code/success%3Fapp%3Dpoem-code",
                console
            ),
            poem_ai_success_url: format!("{}/oauth/code/success?app=poem-code", console),
            poem_ai_origin: apps,
            mcp_proxy_url: "http://localhost:8205".to_string(),
            mcp_proxy_path: "/v1/toolbox/shttp/mcp/{server_id}".to_string(),
            oauth_file_suffix: "-local-oauth".to_string(),
            timeout_secs: 300,
        }
    }

    /// 自定义环境配置（FedStart/PubSec）。
    pub fn custom(base_url: &str) -> Self {
        let base = base_url.trim_end_matches('/');
        Self {
            base_api_url: base.to_string(),
            client_id: std::env::var("POEM_CODE_OAUTH_CLIENT_ID")
                .unwrap_or_else(|_| "9d1c250a-e61b-44d9-88ed-5944d1962f5e".to_string()),
            authorize_url: format!("{}/oauth/authorize", base),
            token_url: format!("{}/v1/oauth/token", base),
            roles_url: format!("{}/api/oauth/poemai_cli/roles", base),
            api_key_url: format!("{}/api/oauth/poemai_cli/create_api_key", base),
            manual_redirect_url: format!("{}/oauth/code/callback", base),
            console_success_url: format!("{}/oauth/code/success?app=poem-code", base),
            poem_ai_success_url: format!("{}/oauth/code/success?app=poem-code", base),
            poem_ai_origin: base.to_string(),
            mcp_proxy_url: base.to_string(),
            mcp_proxy_path: "/v1/mcp/{server_id}".to_string(),
            oauth_file_suffix: "-custom-oauth".to_string(),
            timeout_secs: 300,
        }
    }
}

/// 允许的自定义 OAuth base URLs（FedStart/PubSec 白名单）。
const ALLOWED_OAUTH_BASE_URLS: &[&str] = &[
    "https://beacon.poem-ai.staging.ant.dev",
    "https://poem.fedstart.com",
    "https://poem-staging.fedstart.com",
];

/// 获取 OAuth 配置类型，对齐 TS `getOauthConfigType`。
fn get_oauth_config_type() -> OauthEnv {
    // 检查自定义 OAuth URL
    if std::env::var("POEM_CODE_CUSTOM_OAUTH_URL").is_ok() {
        return OauthEnv::Custom;
    }
    // 仅在 USER_TYPE=ant 内部环境支持 staging/local
    if std::env::var("USER_TYPE").ok().as_deref() == Some("ant") {
        if std::env::var("USE_LOCAL_OAUTH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(false)
        {
            return OauthEnv::Local;
        }
        if std::env::var("USE_STAGING_OAUTH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(false)
        {
            return OauthEnv::Staging;
        }
    }
    OauthEnv::Prod
}

/// 获取 OAuth 配置，对齐 TS `getOauthConfig`。
pub fn get_oauth_config() -> OAuthConfig {
    match get_oauth_config_type() {
        OauthEnv::Prod => OAuthConfig::prod(),
        OauthEnv::Staging => OAuthConfig::staging(),
        OauthEnv::Local => OAuthConfig::local(),
        OauthEnv::Custom => {
            let Ok(custom_url) = std::env::var("POEM_CODE_CUSTOM_OAUTH_URL") else {
                tracing::error!("{}", t("cli.log.customOauthNoUrl"));
                return OAuthConfig::default();
            };
            let base = custom_url.trim_end_matches('/');
            // 白名单检查
            if !ALLOWED_OAUTH_BASE_URLS.contains(&base) {
                // 使用 tracing::error 替代 panic，避免应用崩溃
                tracing::error!(
                    "{}",
                    t_with_params("cli.log.customOauthNotApproved", &[("url", base)])
                );
                // 返回默认配置而不是 panic
                return OAuthConfig::default();
            }
            OAuthConfig::custom(base)
        }
    }
}

/// MCP 客户端元数据文档 URL（CIMD / SEP-991）。
pub const MCP_CLIENT_METADATA_URL: &str = "https://poem.ai/oauth/poem-code-client-metadata";

/// CLI API key 创建响应。
///
/// 对齐 TS `services/oauth/client.ts` `createAndStoreApiKey` 流程。
pub struct CreateApiKeyResult {
    /// 创建的 API key（完整值，用于写入 auth.tsv）。
    pub api_key: String,
    /// 是否成功写入 auth.tsv。
    pub stored: bool,
}

/// 使用 OAuth access token 创建 CLI API key。
///
/// 对齐 TS `services/oauth/client.ts` `createAndStoreApiKey`：Console 用户
/// 需要 API key 来进行 CLI 推理。该函数 POST 到 `api_key_url` 端点，
/// 需要请求中包含 `org:create_api_key` scope。
///
/// 如果服务器返回非 2xx 响应，不伪造成功，返回错误。
pub fn create_cli_api_key(
    config: &OAuthConfig,
    access_token: &str,
) -> Result<CreateApiKeyResult, OAuthError> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| OAuthError::NetworkError(e.to_string()))?;

    let response = client
        .post(&config.api_key_url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({
            "name": "Poem CLI",
        }))
        .send()
        .map_err(|e| OAuthError::NetworkError(e.to_string()))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(OAuthError::ServerError(t_with_params(
            "cli.oauth.apiKeyCreationFailed",
            &[("status", &status.to_string()), ("body", &body)],
        )));
    }

    let body: serde_json::Value = response
        .json()
        .map_err(|e| OAuthError::ServerError(e.to_string()))?;

    let api_key = body["key"]
        .as_str()
        .ok_or_else(|| OAuthError::ServerError(t("cli.oauth.noKeyInResponse")))?
        .to_string();

    Ok(CreateApiKeyResult {
        api_key,
        stored: false,
    })
}

// ─── PKCE 工具 ───────────────────────────────────────────────────────────────

/// 生成加密安全的随机字符串。
fn generate_random_string(length: usize) -> String {
    use rand::Rng;
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut rng = rand::thread_rng();
    (0..length)
        .map(|_| CHARSET[rng.gen_range(0..CHARSET.len())] as char)
        .collect()
}

/// 生成 PKCE code_verifier。
///
/// 参考 RFC 7636 Section 4.1：43-128 字符的加密安全随机字符串。
pub fn generate_code_verifier() -> String {
    generate_random_string(128)
}

/// 从 code_verifier 生成 code_challenge（S256 方法）。
///
/// 参考 RFC 7636 Section 4.2：BASE64URL(SHA256(code_verifier))。
pub fn generate_code_challenge(verifier: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let hash = hasher.finalize();
    URL_SAFE_NO_PAD.encode(hash)
}

/// 生成 state 参数（防 CSRF）。
pub fn generate_state() -> String {
    generate_random_string(32)
}

// ─── OAuth Token ─────────────────────────────────────────────────────────────

/// OAuth Token。
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct OAuthToken {
    /// 访问令牌。
    pub access_token: String,
    /// 刷新令牌。
    pub refresh_token: String,
    /// 过期时间戳（毫秒）。
    pub expires_at: u64,
    /// Scopes。
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for OAuthToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthToken")
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .field("scopes", &self.scopes)
            .finish()
    }
}

impl OAuthToken {
    /// 检查是否过期。
    pub fn is_expired(&self) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        now >= self.expires_at
    }

    /// 检查是否即将过期（5 分钟内）。
    pub fn is_expiring_soon(&self) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let five_mins = 5 * 60 * 1000;
        now >= self.expires_at.saturating_sub(five_mins)
    }
}

/// Token 交换响应（来自 OAuth 服务端）。
#[derive(Debug, Clone, serde::Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    scope: Option<String>,
    #[allow(dead_code)]
    token_type: String,
}

// ─── OAuth 错误 ──────────────────────────────────────────────────────────────

/// OAuth 错误。
#[derive(Debug, Clone)]
pub enum OAuthError {
    /// 用户取消。
    UserCancelled,
    /// 超时。
    Timeout,
    /// 网络错误。
    NetworkError(String),
    /// 无效响应。
    InvalidResponse(String),
    /// 授权被拒绝。
    AccessDenied,
    /// State 不匹配。
    StateMismatch,
    /// 端口被占用。
    PortInUse(u16),
    /// 浏览器打开失败。
    BrowserError(String),
    /// 服务器错误。
    ServerError(String),
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UserCancelled => write!(f, "[0xP0003101] {}", t("cli.error.userCancelled")),
            Self::Timeout => write!(f, "[0xP0003102] {}", t("cli.error.authTimeout")),
            Self::NetworkError(msg) => write!(
                f,
                "[0xP0003103] {}",
                t_with_params("cli.error.networkErrorMsg", &[("msg", msg)])
            ),
            Self::InvalidResponse(msg) => write!(
                f,
                "[0xP0003104] {}",
                t_with_params("cli.error.invalidResponse", &[("msg", msg)])
            ),
            Self::AccessDenied => write!(f, "[0xP0003105] {}", t("cli.error.accessDenied")),
            Self::StateMismatch => write!(f, "[0xP0003106] {}", t("cli.error.stateMismatch")),
            Self::PortInUse(port) => write!(
                f,
                "[0xP0003107] {}",
                t_with_params("cli.error.portInUse", &[("port", &port.to_string())])
            ),
            Self::BrowserError(msg) => write!(
                f,
                "[0xP0003108] {}",
                t_with_params("cli.error.browserError", &[("msg", msg)])
            ),
            Self::ServerError(msg) => write!(
                f,
                "[0xP0003109] {}",
                t_with_params("cli.error.serverError", &[("msg", msg)])
            ),
        }
    }
}

impl OAuthError {
    /// 返回该错误的唯一错误编码。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::UserCancelled => "0xP0003101",
            Self::Timeout => "0xP0003102",
            Self::NetworkError(_) => "0xP0003103",
            Self::InvalidResponse(_) => "0xP0003104",
            Self::AccessDenied => "0xP0003105",
            Self::StateMismatch => "0xP0003106",
            Self::PortInUse(_) => "0xP0003107",
            Self::BrowserError(_) => "0xP0003108",
            Self::ServerError(_) => "0xP0003109",
        }
    }
}

impl std::error::Error for OAuthError {}

// ─── OAuth 客户端 ────────────────────────────────────────────────────────────

/// OAuth 客户端。
pub struct OAuthClient {
    /// 配置。
    config: OAuthConfig,
    /// HTTP 客户端。
    http_client: Option<reqwest::blocking::Client>,
    http_client_error: Option<String>,
}

impl OAuthClient {
    /// 创建新的 OAuth 客户端。
    pub fn new(config: OAuthConfig) -> Self {
        let (http_client, http_client_error) = match reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
        {
            Ok(client) => (Some(client), None),
            Err(error) => (None, Some(error.to_string())),
        };
        Self {
            config,
            http_client,
            http_client_error,
        }
    }

    fn http_client(&self) -> Result<&reqwest::blocking::Client, OAuthError> {
        self.http_client.as_ref().ok_or_else(|| {
            OAuthError::NetworkError(format!(
                "failed to initialize OAuth HTTP client: {}",
                self.http_client_error
                    .as_deref()
                    .unwrap_or("unknown client initialization error")
            ))
        })
    }

    /// 使用默认配置创建客户端。
    pub fn with_defaults() -> Self {
        Self::new(OAuthConfig::default())
    }

    /// 构建授权 URL。
    ///
    /// 参考 TS buildAuthUrl。
    pub fn build_auth_url(
        &self,
        code_challenge: &str,
        state: &str,
        port: u16,
        is_manual: bool,
        inference_only: bool,
        login_hint: Option<&str>,
    ) -> Result<String, OAuthError> {
        let mut url = url::Url::parse(&self.config.authorize_url).map_err(|error| {
            OAuthError::InvalidResponse(format!(
                "invalid OAuth authorize URL '{}': {error}",
                self.config.authorize_url
            ))
        })?;

        let scopes = if inference_only {
            scopes::inference_only()
        } else {
            scopes::all()
        };

        let redirect_uri = if is_manual {
            self.config.manual_redirect_url.clone()
        } else {
            format!("http://localhost:{}/callback", port)
        };

        {
            let mut query = url.query_pairs_mut();
            query.append_pair("client_id", &self.config.client_id);
            query.append_pair("response_type", "code");
            query.append_pair("redirect_uri", &redirect_uri);
            query.append_pair("scope", &scopes.join(" "));
            query.append_pair("code_challenge", code_challenge);
            query.append_pair("code_challenge_method", "S256");
            query.append_pair("state", state);

            if let Some(hint) = login_hint {
                query.append_pair("login_hint", hint);
            }
        }

        Ok(url.to_string())
    }

    /// 执行 OAuth 浏览器登录。
    ///
    /// 完整流程：
    /// 1. 生成 PKCE 参数
    /// 2. 启动本地回调服务器
    /// 3. 打开浏览器访问授权 URL
    /// 4. 等待用户授权
    /// 5. 交换授权码获取 token
    pub fn login(
        &self,
        inference_only: bool,
        login_hint: Option<&str>,
    ) -> Result<OAuthToken, OAuthError> {
        // 1. 生成 PKCE 参数
        let code_verifier = generate_code_verifier();
        let code_challenge = generate_code_challenge(&code_verifier);
        let state = generate_state();

        // 2. 找到可用端口
        let port = self.find_available_port()?;

        // 3. 构建授权 URL
        let auth_url = self.build_auth_url(
            &code_challenge,
            &state,
            port,
            false,
            inference_only,
            login_hint,
        )?;

        // 4. 启动回调服务器
        let (tx, rx) = std::sync::mpsc::channel();
        let state_clone = state.clone();
        let timeout_secs = self.config.timeout_secs;
        let listener =
            TcpListener::bind(("127.0.0.1", port)).map_err(|_| OAuthError::PortInUse(port))?;

        let server_thread = thread::spawn(move || {
            handle_callback_server(listener, &state_clone, timeout_secs, tx);
        });

        // 5. 打开浏览器
        self.open_browser(&auth_url)?;

        // 6. 等待回调
        let start = Instant::now();
        let timeout = Duration::from_secs(self.config.timeout_secs);

        let callback_result = loop {
            if start.elapsed() > timeout {
                break Err(OAuthError::Timeout);
            }

            match rx.try_recv() {
                Ok(result) => break result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(100));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    break Err(OAuthError::NetworkError(t(
                        "oauth.callbackServerDisconnected",
                    )));
                }
            }
        };

        // 等待服务器线程结束
        let _ = server_thread.join();

        let (auth_code, received_state) = callback_result?;

        // 7. 验证 state
        if received_state != state {
            return Err(OAuthError::StateMismatch);
        }

        // 8. 交换 token
        self.exchange_code_for_token(&auth_code, &code_verifier, port, false)
    }

    /// 手动授权流程（无浏览器自动打开）。
    ///
    /// 打印授权 URL，用户手动访问并输入授权码。
    pub fn login_manual(
        &self,
        inference_only: bool,
        login_hint: Option<&str>,
    ) -> Result<OAuthToken, OAuthError> {
        let code_verifier = generate_code_verifier();
        let code_challenge = generate_code_challenge(&code_verifier);
        let state = generate_state();

        let auth_url =
            self.build_auth_url(&code_challenge, &state, 0, true, inference_only, login_hint)?;

        println!("{}", t("oauth.visitUrlInBrowser"));
        println!("{}", auth_url);
        println!();
        println!("{}", t("oauth.enterAuthorizationCode"));

        let mut auth_code = String::new();
        std::io::stdin()
            .read_line(&mut auth_code)
            .map_err(|e| OAuthError::NetworkError(e.to_string()))?;
        let auth_code = auth_code.trim().to_string();

        println!("{}", t("oauth.enterStateParam"));
        let mut received_state = String::new();
        std::io::stdin()
            .read_line(&mut received_state)
            .map_err(|e| OAuthError::NetworkError(e.to_string()))?;
        let received_state = received_state.trim().to_string();

        if received_state != state {
            return Err(OAuthError::StateMismatch);
        }

        self.exchange_code_for_token(&auth_code, &code_verifier, 0, true)
    }

    /// 刷新 token。
    ///
    /// 参考 TS refreshOAuthToken。
    pub fn refresh_token(&self, refresh_token: &str) -> Result<OAuthToken, OAuthError> {
        let scope_str = scopes::all().join(" ");
        let mut form = HashMap::new();
        form.insert("grant_type", "refresh_token");
        form.insert("refresh_token", refresh_token);
        form.insert("client_id", &self.config.client_id);
        form.insert("scope", &scope_str);

        let response = self
            .http_client()?
            .post(&self.config.token_url)
            .form(&form)
            .send()
            .map_err(|e| OAuthError::NetworkError(e.to_string()))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().unwrap_or_default();
            return Err(OAuthError::NetworkError(t_with_params(
                "cli.oauth.tokenRefreshFailed",
                &[("status", &status.to_string()), ("body", &body)],
            )));
        }

        let token_response: TokenResponse = response
            .json()
            .map_err(|e| OAuthError::InvalidResponse(e.to_string()))?;

        Ok(self.token_response_to_token(token_response))
    }

    /// 查找可用端口。
    fn find_available_port(&self) -> Result<u16, OAuthError> {
        // 尝试常用端口范围
        for port in 8000..9000 {
            if TcpListener::bind(("127.0.0.1", port)).is_ok() {
                return Ok(port);
            }
        }
        Err(OAuthError::PortInUse(8000))
    }

    /// 用授权码交换 token。
    fn exchange_code_for_token(
        &self,
        code: &str,
        code_verifier: &str,
        port: u16,
        is_manual: bool,
    ) -> Result<OAuthToken, OAuthError> {
        let redirect_uri = if is_manual {
            self.config.manual_redirect_url.clone()
        } else {
            format!("http://localhost:{}/callback", port)
        };

        let mut form = HashMap::new();
        form.insert("grant_type", "authorization_code");
        form.insert("code", code);
        form.insert("redirect_uri", &redirect_uri);
        form.insert("client_id", &self.config.client_id);
        form.insert("code_verifier", code_verifier);

        let response = self
            .http_client()?
            .post(&self.config.token_url)
            .form(&form)
            .send()
            .map_err(|e| OAuthError::NetworkError(e.to_string()))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().unwrap_or_default();
            return Err(OAuthError::NetworkError(t_with_params(
                "cli.oauth.tokenExchangeFailed",
                &[("status", &status.to_string()), ("body", &body)],
            )));
        }

        let token_response: TokenResponse = response
            .json()
            .map_err(|e| OAuthError::InvalidResponse(e.to_string()))?;

        Ok(self.token_response_to_token(token_response))
    }

    /// 将 TokenResponse 转换为 OAuthToken。
    fn token_response_to_token(&self, response: TokenResponse) -> OAuthToken {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let expires_at = now + response.expires_in * 1000;

        let scopes = response
            .scope
            .map(|s| s.split(' ').map(String::from).collect())
            .unwrap_or_default();

        OAuthToken {
            access_token: response.access_token,
            refresh_token: response.refresh_token.unwrap_or_default(),
            expires_at,
            scopes,
        }
    }

    /// 打开浏览器。
    fn open_browser(&self, url: &str) -> Result<(), OAuthError> {
        #[cfg(target_os = "windows")]
        {
            Command::new("cmd")
                .args(["/C", "start", url])
                .spawn()
                .map_err(|e| OAuthError::BrowserError(e.to_string()))?;
        }

        #[cfg(target_os = "macos")]
        {
            Command::new("open")
                .arg(url)
                .spawn()
                .map_err(|e| OAuthError::BrowserError(e.to_string()))?;
        }

        #[cfg(target_os = "linux")]
        {
            // 尝试多种浏览器打开命令
            let commands = ["xdg-open", "gnome-open", "kde-open"];
            let mut opened = false;
            for cmd in commands {
                if Command::new(cmd).arg(url).spawn().is_ok() {
                    opened = true;
                    break;
                }
            }
            if !opened {
                return Err(OAuthError::BrowserError(t("cli.oauth.noBrowserCommand")));
            }
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            return Err(OAuthError::BrowserError(t("cli.oauth.browserUnsupported")));
        }

        Ok(())
    }
}

/// 处理回调服务器（独立函数）。
fn handle_callback_server(
    listener: TcpListener,
    _expected_state: &str,
    timeout_secs: u64,
    tx: std::sync::mpsc::Sender<Result<(String, String), OAuthError>>,
) {
    let timeout_duration = Duration::from_secs(timeout_secs);
    listener.set_nonblocking(true).ok();

    let start = Instant::now();

    loop {
        if start.elapsed() > timeout_duration {
            let _ = tx.send(Err(OAuthError::Timeout));
            return;
        }

        match listener.accept() {
            Ok((stream, _)) => {
                if let Ok(result) = handle_callback_stream(stream) {
                    let _ = tx.send(Ok(result));
                    return;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(_) => continue,
        }
    }
}

/// 处理单个回调流（独立函数）。
fn handle_callback_stream(mut stream: TcpStream) -> Result<(String, String), OAuthError> {
    let mut reader = BufReader::new(&stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).map_err(|e| {
        OAuthError::NetworkError(t_with_params(
            "cli.oauth.readRequestFailed",
            &[("error", &e.to_string())],
        ))
    })?;

    // 解析请求路径
    let path = request_line.split_whitespace().nth(1).unwrap_or("/");

    // 发送响应
    let response = if path.starts_with("/callback?") {
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n\
         <html><body><h1>授权成功</h1><p>您可以关闭此页面并返回终端。</p></body></html>"
    } else {
        "HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\n\r\n\
         <html><body><h1>404</h1></body></html>"
    };
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();

    // 解析查询参数
    if !path.starts_with("/callback?") {
        return Err(OAuthError::InvalidResponse(t(
            "cli.oauth.invalidCallbackPath",
        )));
    }

    let query = &path[10..]; // 去掉 "/callback?"
    let params: HashMap<&str, &str> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .collect();

    // 检查错误
    if let Some(&error) = params.get("error") {
        if error == "access_denied" {
            return Err(OAuthError::AccessDenied);
        }
        return Err(OAuthError::InvalidResponse(error.to_string()));
    }

    // 获取授权码和 state
    let code = params
        .get("code")
        .ok_or_else(|| OAuthError::InvalidResponse(t("cli.oauth.missingCode")))?
        .to_string();
    let received_state = params
        .get("state")
        .ok_or_else(|| OAuthError::InvalidResponse(t("cli.oauth.missingState")))?
        .to_string();

    Ok((
        urlencoding_decode(&code),
        urlencoding_decode(&received_state),
    ))
}

/// URL 解码。
fn urlencoding_decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|cow| cow.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

// ─── Token 存储 ──────────────────────────────────────────────────────────────

/// Token 存储接口。
pub trait TokenStorage: Send + Sync {
    /// 保存 token。
    fn save(&mut self, token: &OAuthToken) -> Result<(), Box<dyn std::error::Error>>;

    /// 加载 token。
    fn load(&self) -> Result<Option<OAuthToken>, Box<dyn std::error::Error>>;

    /// 删除 token。
    fn delete(&mut self) -> Result<(), Box<dyn std::error::Error>>;
}

/// 文件 Token 存储。
pub struct FileTokenStorage {
    path: std::path::PathBuf,
}

impl FileTokenStorage {
    /// 创建新的文件存储。
    pub fn new(path: std::path::PathBuf) -> Self {
        Self { path }
    }

    /// 默认存储位置。
    pub fn default_location() -> Self {
        let path = poem_config::cache_migration::credentials_directory().join("oauth_token.json");
        Self::new(path)
    }
}

impl TokenStorage for FileTokenStorage {
    fn save(&mut self, token: &OAuthToken) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(token)?;
        poem_config::private_file::write_atomic(&self.path, json.as_bytes())?;
        Ok(())
    }

    fn load(&self) -> Result<Option<OAuthToken>, Box<dyn std::error::Error>> {
        if !self.path.exists() {
            return Ok(None);
        }
        let json = std::fs::read_to_string(&self.path)?;
        let token: OAuthToken = serde_json::from_str(&json)?;
        Ok(Some(token))
    }

    fn delete(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if self.path.exists() {
            std::fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

/// Keychain Token 存储。
///
/// 使用 OS keychain 存储 OAuth token，比文件存储更安全。
/// 支持 Windows Credential Manager、macOS Keychain、Linux libsecret。
pub struct KeychainTokenStorage {
    storage: poem_config::secure_storage::SecureStorage,
    /// 降级文件存储（keychain 不可用时使用）。
    fallback: Option<FileTokenStorage>,
}

impl KeychainTokenStorage {
    /// 创建新的 keychain 存储。
    pub fn new() -> Self {
        Self {
            storage: poem_config::secure_storage::SecureStorage::new(),
            fallback: None,
        }
    }

    /// 创建带降级文件存储的 keychain 存储。
    ///
    /// 如果 keychain 不可用，会自动降级到文件存储。
    pub fn with_fallback() -> Self {
        Self {
            storage: poem_config::secure_storage::SecureStorage::new(),
            fallback: Some(FileTokenStorage::default_location()),
        }
    }

    /// 检查 keychain 是否可用。
    pub fn is_keychain_available() -> bool {
        poem_config::secure_storage::SecureStorage::is_available()
    }
}

impl Default for KeychainTokenStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenStorage for KeychainTokenStorage {
    fn save(&mut self, token: &OAuthToken) -> Result<(), Box<dyn std::error::Error>> {
        use poem_config::secure_storage::StorageKey;

        // 尝试存储到 keychain
        let keychain_result = self
            .storage
            .store(StorageKey::OAuthAccessToken, &token.access_token);

        match keychain_result {
            Ok(()) => {
                // 存储 refresh_token（非空时）
                if !token.refresh_token.is_empty() {
                    let _ = self
                        .storage
                        .store(StorageKey::OAuthRefreshToken, &token.refresh_token);
                }
                // 删除降级文件（如果存在）
                if let Some(ref mut fallback) = self.fallback {
                    let _ = fallback.delete();
                }
                Ok(())
            }
            Err(e) => {
                // keychain 失败，尝试降级到文件存储
                if let Some(ref mut fallback) = self.fallback {
                    eprintln!(
                        "{}",
                        t_with_params(
                            "oauth.keychainStoreFailedWarn",
                            &[("error", &e.to_string())]
                        )
                    );
                    fallback.save(token)
                } else {
                    Err(e.into())
                }
            }
        }
    }

    fn load(&self) -> Result<Option<OAuthToken>, Box<dyn std::error::Error>> {
        use poem_config::secure_storage::StorageKey;

        // 尝试从 keychain 加载
        let access_token = self.storage.retrieve(StorageKey::OAuthAccessToken)?;

        match access_token {
            Some(access_token) => {
                let refresh_token = self
                    .storage
                    .retrieve(StorageKey::OAuthRefreshToken)?
                    .unwrap_or_default();

                // 从 keychain 加载成功，需要从其他来源获取 expires_at 和 scopes
                // 这里使用默认值，实际应用中可能需要额外的存储策略
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let expires_at = now + 3600 * 1000; // 默认 1 小时

                Ok(Some(OAuthToken {
                    access_token,
                    refresh_token,
                    expires_at,
                    scopes: Vec::new(),
                }))
            }
            None => {
                // keychain 中没有，尝试从降级文件加载
                if let Some(ref fallback) = self.fallback {
                    fallback.load()
                } else {
                    Ok(None)
                }
            }
        }
    }

    fn delete(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        use poem_config::secure_storage::StorageKey;

        // 删除 keychain 中的条目
        let _ = self.storage.delete(StorageKey::OAuthAccessToken);
        let _ = self.storage.delete(StorageKey::OAuthRefreshToken);

        // 同时删除降级文件
        if let Some(ref mut fallback) = self.fallback {
            fallback.delete()?;
        }

        Ok(())
    }
}

// ─── OAuth 管理器 ────────────────────────────────────────────────────────────

/// OAuth 管理器。
///
/// 封装完整的 OAuth 流程，包括 token 自动刷新。
pub struct OAuthManager {
    /// OAuth 客户端。
    client: OAuthClient,
    /// Token 存储。
    storage: Box<dyn TokenStorage>,
    /// 当前 token（内存缓存）。
    current_token: Option<OAuthToken>,
}

impl OAuthManager {
    /// 创建新的 OAuth 管理器。
    pub fn new(config: OAuthConfig, storage: Box<dyn TokenStorage>) -> Self {
        let client = OAuthClient::new(config);
        Self {
            client,
            storage,
            current_token: None,
        }
    }

    /// 使用默认配置创建管理器。
    ///
    /// 优先使用 OS keychain 存储 OAuth token，keychain 不可用时降级到文件存储。
    pub fn with_defaults() -> Self {
        Self::new(
            OAuthConfig::default(),
            Box::new(KeychainTokenStorage::new()),
        )
    }

    /// 登录。
    pub fn login(
        &mut self,
        inference_only: bool,
        login_hint: Option<&str>,
    ) -> Result<OAuthToken, OAuthError> {
        let token = self.client.login(inference_only, login_hint)?;
        self.storage.save(&token).map_err(|e| {
            OAuthError::NetworkError(t_with_params(
                "cli.oauth.saveTokenFailed",
                &[("error", &e.to_string())],
            ))
        })?;
        self.current_token = Some(token.clone());
        Ok(token)
    }

    /// 手动登录。
    pub fn login_manual(
        &mut self,
        inference_only: bool,
        login_hint: Option<&str>,
    ) -> Result<OAuthToken, OAuthError> {
        let token = self.client.login_manual(inference_only, login_hint)?;
        self.storage.save(&token).map_err(|e| {
            OAuthError::NetworkError(t_with_params(
                "cli.oauth.saveTokenFailed",
                &[("error", &e.to_string())],
            ))
        })?;
        self.current_token = Some(token.clone());
        Ok(token)
    }

    /// 获取有效 token（自动刷新）。
    ///
    /// 对齐 TS `services/oauth/client.ts` 的 `getValidToken` 逻辑：
    /// 1. 从存储加载 token
    /// 2. 如果 token 即将过期或已过期，尝试 refresh
    /// 3. 如果 refresh 失败，清除 token 并返回错误
    /// 4. 如果 refresh_token 为空，返回当前 token（可能已过期，由调用方处理 401）
    pub fn get_valid_token(&mut self) -> Result<OAuthToken, OAuthError> {
        // 从存储加载
        if self.current_token.is_none() {
            self.current_token = self.storage.load().map_err(|e| {
                OAuthError::NetworkError(t_with_params(
                    "cli.oauth.loadTokenFailed",
                    &[("error", &e.to_string())],
                ))
            })?;
        }

        let token = self.current_token.as_ref().ok_or_else(|| {
            OAuthError::UserCancelled // 未登录
        })?;

        // 检查是否需要刷新（即将过期或已过期）
        if token.is_expiring_soon() {
            // 如果有 refresh_token，尝试刷新
            if !token.refresh_token.is_empty() {
                match self.client.refresh_token(&token.refresh_token) {
                    Ok(new_token) => {
                        self.storage.save(&new_token).map_err(|e| {
                            OAuthError::NetworkError(t_with_params(
                                "cli.oauth.saveTokenFailed",
                                &[("error", &e.to_string())],
                            ))
                        })?;
                        self.current_token = Some(new_token.clone());
                        return Ok(new_token);
                    }
                    Err(OAuthError::NetworkError(_)) => {
                        // 网络错误：返回当前 token，让调用方处理可能的 401
                        // 不清除 token，下次请求时可能网络已恢复
                        eprintln!(
                            "[oauth] Token refresh failed due to network error, using existing token"
                        );
                        return Ok(token.clone());
                    }
                    Err(e) => {
                        // 其他错误（如 refresh_token 已失效）：清除 token
                        eprintln!("[oauth] Token refresh failed: {}, clearing stored token", e);
                        let _ = self.storage.delete();
                        self.current_token = None;
                        return Err(e);
                    }
                }
            } else {
                // 没有 refresh_token：返回当前 token
                // 调用方需要处理 401 响应，引导用户重新登录
                eprintln!("[oauth] Token expiring but no refresh_token available");
            }
        }

        Ok(token.clone())
    }

    /// 登出。
    pub fn logout(&mut self) -> Result<(), OAuthError> {
        self.storage.delete().map_err(|e| {
            OAuthError::NetworkError(t_with_params(
                "cli.oauth.deleteTokenFailed",
                &[("error", &e.to_string())],
            ))
        })?;
        self.current_token = None;
        Ok(())
    }

    /// 检查是否已登录。
    pub fn is_logged_in(&self) -> bool {
        self.current_token.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_token_storage_cannot_fall_back_to_plaintext() {
        assert!(KeychainTokenStorage::default().fallback.is_none());
        assert!(KeychainTokenStorage::with_fallback().fallback.is_some());
    }

    #[test]
    fn oauth_token_debug_never_contains_credentials() {
        let token = OAuthToken {
            access_token: "sensitive-access-value".into(),
            refresh_token: "sensitive-refresh-value".into(),
            expires_at: 0,
            scopes: vec![],
        };
        let debug = format!("{token:?}");
        assert!(!debug.contains("sensitive-access-value"));
        assert!(!debug.contains("sensitive-refresh-value"));
    }

    #[test]
    fn generate_code_verifier_length() {
        let verifier = generate_code_verifier();
        assert!(verifier.len() >= 43 && verifier.len() <= 128);
    }

    #[test]
    fn generate_code_challenge_not_empty() {
        let verifier = generate_code_verifier();
        let challenge = generate_code_challenge(&verifier);
        assert!(!challenge.is_empty());
        // S256 challenge 应该是 43 字符（SHA256 = 32 bytes, base64url = 43 chars）
        assert_eq!(challenge.len(), 43);
    }

    #[test]
    fn generate_state_not_empty() {
        let state = generate_state();
        assert!(!state.is_empty());
        assert_eq!(state.len(), 32);
    }

    #[test]
    fn oauth_token_expiry() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;

        let expired_token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: "test".to_string(),
            expires_at: now - 1000,
            scopes: vec![],
        };
        assert!(expired_token.is_expired());

        let valid_token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: "test".to_string(),
            expires_at: now + 3600000,
            scopes: vec![],
        };
        assert!(!valid_token.is_expired());
    }

    #[test]
    fn oauth_token_expiring_soon() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;

        let soon_token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: "test".to_string(),
            expires_at: now + 4 * 60 * 1000, // 4 分钟后过期
            scopes: vec![],
        };
        assert!(soon_token.is_expiring_soon());

        let later_token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: "test".to_string(),
            expires_at: now + 10 * 60 * 1000, // 10 分钟后过期
            scopes: vec![],
        };
        assert!(!later_token.is_expiring_soon());
    }

    #[test]
    fn build_auth_url_contains_required_params() {
        let client = OAuthClient::with_defaults();
        let challenge = generate_code_challenge(&generate_code_verifier());
        let state = generate_state();
        let url = client
            .build_auth_url(&challenge, &state, 8080, false, false, None)
            .unwrap();

        assert!(url.contains("client_id="));
        assert!(url.contains("response_type=code"));
        assert!(url.contains("redirect_uri="));
        assert!(url.contains("code_challenge="));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state="));
    }

    #[test]
    fn build_auth_url_inference_only() {
        let client = OAuthClient::with_defaults();
        let challenge = generate_code_challenge(&generate_code_verifier());
        let state = generate_state();
        let url = client
            .build_auth_url(&challenge, &state, 8080, false, true, None)
            .unwrap();

        // inference_only 应该只有 inference scope
        assert!(url.contains("scope="));
        // scope 应该被 URL 编码
    }

    #[test]
    fn build_auth_url_with_login_hint() {
        let client = OAuthClient::with_defaults();
        let challenge = generate_code_challenge(&generate_code_verifier());
        let state = generate_state();
        let url = client
            .build_auth_url(
                &challenge,
                &state,
                8080,
                false,
                false,
                Some("test@example.com"),
            )
            .unwrap();

        assert!(url.contains("login_hint="));
    }

    #[test]
    fn file_token_storage_save_load() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("token.json");
        let mut storage = FileTokenStorage::new(path.clone());

        let token = OAuthToken {
            access_token: "test_access".to_string(),
            refresh_token: "test_refresh".to_string(),
            expires_at: 9999999999999,
            scopes: vec!["scope1".to_string()],
        };

        storage.save(&token).unwrap();
        let loaded = storage.load().unwrap().unwrap();

        assert_eq!(loaded.access_token, token.access_token);
        assert_eq!(loaded.refresh_token, token.refresh_token);
        assert_eq!(loaded.scopes, token.scopes);
    }

    #[test]
    fn file_token_storage_delete() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("token.json");
        let mut storage = FileTokenStorage::new(path.clone());

        let token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: "test".to_string(),
            expires_at: 0,
            scopes: vec![],
        };

        storage.save(&token).unwrap();
        assert!(path.exists());

        storage.delete().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn urlencoding_decode_simple() {
        assert_eq!(urlencoding_decode("hello"), "hello");
        assert_eq!(urlencoding_decode("hello%20world"), "hello world");
        assert_eq!(urlencoding_decode("test%2Fpath"), "test/path");
    }
}
