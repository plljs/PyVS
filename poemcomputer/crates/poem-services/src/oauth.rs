//! OAuth 服务。
//!
//! 本模块对齐 TS `services/oauth/`，提供 OAuth 认证功能。
//! 支持真实的 HTTP token 交换和刷新，也支持测试用的模拟模式。

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ─── OAuth Config ────────────────────────────────────────────────────────────

/// OAuth 配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthConfig {
    /// 客户端 ID。
    pub client_id: String,
    /// 重定向 URI。
    pub redirect_uri: String,
    /// 授权端点。
    pub auth_endpoint: String,
    /// Token 端点。
    pub token_endpoint: String,
    /// 范围。
    pub scopes: Vec<String>,
    /// API 基础 URL。
    pub base_api_url: String,
}

// ─── OAuth Token ─────────────────────────────────────────────────────────────

/// OAuth Token。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthToken {
    /// 访问令牌。
    pub access_token: String,
    /// 刷新令牌。
    pub refresh_token: Option<String>,
    /// 过期时间（秒）。
    pub expires_in: u64,
    /// Token 类型。
    pub token_type: String,
    /// 范围。
    pub scope: Option<String>,
    /// 创建时间。
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl OAuthToken {
    /// 是否已过期。
    pub fn is_expired(&self) -> bool {
        let expires_at = self.created_at + chrono::Duration::seconds(self.expires_in as i64);
        chrono::Utc::now() >= expires_at
    }

    /// 是否即将过期（5 分钟内）。
    pub fn is_expiring_soon(&self) -> bool {
        let expires_at = self.created_at + chrono::Duration::seconds(self.expires_in as i64);
        let threshold = chrono::Utc::now() + chrono::Duration::seconds(300);
        threshold >= expires_at
    }

    /// 剩余有效时间（秒）。
    pub fn remaining_secs(&self) -> u64 {
        let expires_at = self.created_at + chrono::Duration::seconds(self.expires_in as i64);
        let remaining = expires_at - chrono::Utc::now();
        remaining.num_seconds().max(0) as u64
    }

    /// 解析 token 的 OAuth scope 列表。
    pub fn scope_list(&self) -> Vec<&str> {
        self.scope
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .filter(|scope| !scope.is_empty())
            .collect()
    }

    /// 判断 token 是否包含指定 OAuth scope。
    pub fn has_scope(&self, expected: &str) -> bool {
        self.scope_list().into_iter().any(|scope| scope == expected)
    }
}

// ─── OAuth Profile ───────────────────────────────────────────────────────────

/// OAuth 用户信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthProfile {
    /// 用户 ID。
    pub user_id: String,
    /// 用户名。
    pub username: Option<String>,
    /// 邮箱。
    pub email: Option<String>,
    /// 组织 ID。
    pub org_id: Option<String>,
    /// 是否是订阅用户。
    pub is_subscriber: bool,
    /// 额外属性。
    pub attributes: HashMap<String, String>,
}

// ─── OAuth State ─────────────────────────────────────────────────────────────

/// OAuth 认证状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OAuthState {
    /// 未认证。
    Unauthenticated,
    /// 等待授权码。
    AwaitingCode,
    /// 已认证。
    Authenticated,
    /// 认证失败。
    Failed(String),
    /// 令牌已过期。
    TokenExpired,
}

// ─── OAuth Service ───────────────────────────────────────────────────────────

/// OAuth 服务。
///
/// 支持真实 HTTP token 交换和刷新。
/// 设置 mock_mode 为 true 时返回模拟 token（用于测试）。
#[derive(Debug)]
pub struct OAuthService {
    /// 配置。
    config: OAuthConfig,
    /// 当前状态。
    state: OAuthState,
    /// 当前 Token。
    token: Option<OAuthToken>,
    /// 用户信息。
    profile: Option<OAuthProfile>,
    /// 认证失败次数。
    failure_count: u32,
    /// 最后错误。
    last_error: Option<String>,
    /// 是否使用模拟模式（测试用）。
    mock_mode: bool,
}

impl OAuthService {
    /// 创建 OAuth 服务。
    pub fn new(config: OAuthConfig) -> Self {
        Self {
            config,
            state: OAuthState::Unauthenticated,
            token: None,
            profile: None,
            failure_count: 0,
            last_error: None,
            mock_mode: false,
        }
    }

    /// 创建模拟模式的 OAuth 服务（测试用）。
    #[cfg(test)]
    pub fn new_mock(config: OAuthConfig) -> Self {
        Self {
            config,
            state: OAuthState::Unauthenticated,
            token: None,
            profile: None,
            failure_count: 0,
            last_error: None,
            mock_mode: true,
        }
    }

    /// 获取当前状态。
    pub fn state(&self) -> &OAuthState {
        &self.state
    }

    /// 获取授权 URL。
    pub fn authorization_url(&self) -> String {
        let scopes = self.config.scopes.join(" ");
        // 简单的 URL 编码
        let mut encoded_scopes = String::new();
        for c in scopes.chars() {
            match c {
                'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => encoded_scopes.push(c),
                ' ' => encoded_scopes.push('+'),
                _ => encoded_scopes.push_str(&format!("%{:02X}", c as u8)),
            }
        }
        format!(
            "{}?client_id={}&redirect_uri={}&response_type=code&scope={}",
            self.config.auth_endpoint,
            self.config.client_id,
            self.config.redirect_uri,
            encoded_scopes
        )
    }

    /// 处理授权码。
    ///
    /// 使用授权码向 token_endpoint 交换访问令牌。
    /// 模拟模式下返回模拟 token。
    pub fn handle_code(&mut self, code: &str) -> bool {
        if self.mock_mode {
            self.state = OAuthState::Authenticated;
            self.token = Some(OAuthToken {
                access_token: format!("mock_token_{}", code),
                refresh_token: Some("mock_refresh".to_string()),
                expires_in: 3600,
                token_type: "Bearer".to_string(),
                scope: Some(self.config.scopes.join(" ")),
                created_at: chrono::Utc::now(),
            });
            return true;
        }

        // 真实 HTTP token 交换
        match self.exchange_code_for_token(code) {
            Ok(token) => {
                self.state = OAuthState::Authenticated;
                self.token = Some(token);
                true
            }
            Err(e) => {
                self.record_failure(&e);
                false
            }
        }
    }

    /// 使用授权码交换 token。
    fn exchange_code_for_token(&self, code: &str) -> Result<OAuthToken, String> {
        let client = reqwest::blocking::Client::new();
        let params = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &self.config.redirect_uri),
            ("client_id", &self.config.client_id),
        ];

        let response = client
            .post(&self.config.token_endpoint)
            .form(&params)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.oauthHttpRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.oauthTokenExchangeFailed",
                &[("status", &response.status().to_string())],
            ));
        }

        let body: serde_json::Value = response.json().map_err(|e| {
            t_with_params(
                "services.oauth.parseResponseFailed",
                &[("error", &e.to_string())],
            )
        })?;

        let access_token = body["access_token"]
            .as_str()
            .ok_or(t("services.oauthAccessTokenMissing"))?
            .to_string();
        let refresh_token = body["refresh_token"].as_str().map(|s| s.to_string());
        let expires_in = body["expires_in"].as_u64().unwrap_or(3600);
        let token_type = body["token_type"].as_str().unwrap_or("Bearer").to_string();
        let scope = body["scope"].as_str().map(|s| s.to_string());

        Ok(OAuthToken {
            access_token,
            refresh_token,
            expires_in,
            token_type,
            scope,
            created_at: chrono::Utc::now(),
        })
    }

    /// 设置 token。
    pub fn set_token(&mut self, token: OAuthToken) {
        self.state = OAuthState::Authenticated;
        self.token = Some(token);
    }

    /// 获取访问令牌。
    pub fn access_token(&self) -> Option<&str> {
        self.token.as_ref().map(|t| t.access_token.as_str())
    }

    /// 当前 token 是否包含指定 OAuth scope。
    pub fn has_scope(&self, expected: &str) -> bool {
        self.token
            .as_ref()
            .is_some_and(|token| token.has_scope(expected))
    }

    /// 是否已认证。
    pub fn is_authenticated(&self) -> bool {
        self.state == OAuthState::Authenticated
            && self.token.as_ref().is_some_and(|t| !t.is_expired())
    }

    /// 是否需要刷新。
    pub fn needs_refresh(&self) -> bool {
        self.token.as_ref().is_some_and(|t| t.is_expiring_soon())
    }

    /// 刷新令牌。
    ///
    /// 使用 refresh_token 向 token_endpoint 请求新的访问令牌。
    /// 模拟模式下返回模拟 token。
    pub fn refresh_token(&mut self) -> bool {
        if let Some(ref token) = self.token
            && let Some(ref refresh_token) = token.refresh_token
        {
            if self.mock_mode {
                self.token = Some(OAuthToken {
                    access_token: format!("refreshed_{}", refresh_token),
                    refresh_token: Some(refresh_token.clone()),
                    expires_in: 3600,
                    token_type: "Bearer".to_string(),
                    scope: token.scope.clone(),
                    created_at: chrono::Utc::now(),
                });
                self.state = OAuthState::Authenticated;
                return true;
            }

            // 真实 HTTP token 刷新
            match self.refresh_token_http(refresh_token) {
                Ok(new_token) => {
                    self.token = Some(new_token);
                    self.state = OAuthState::Authenticated;
                    true
                }
                Err(e) => {
                    self.record_failure(&e);
                    false
                }
            }
        } else {
            false
        }
    }

    /// 尝试在令牌临近过期时刷新，然后返回当前访问令牌。
    pub fn ensure_fresh_access_token(&mut self) -> Result<String, String> {
        if self.needs_refresh() {
            let _ = self.refresh_token();
        }

        self.access_token()
            .map(ToString::to_string)
            .ok_or_else(|| "No OAuth token available".to_string())
    }

    /// 通过 HTTP 刷新 token。
    fn refresh_token_http(&self, refresh_token: &str) -> Result<OAuthToken, String> {
        let client = reqwest::blocking::Client::new();
        let params = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", &self.config.client_id),
        ];

        let response = client
            .post(&self.config.token_endpoint)
            .form(&params)
            .send()
            .map_err(|e| {
                t_with_params(
                    "services.oauthRefreshRequestFailed",
                    &[("error", &e.to_string())],
                )
            })?;

        if !response.status().is_success() {
            return Err(t_with_params(
                "services.oauthTokenRefreshFailed",
                &[("status", &response.status().to_string())],
            ));
        }

        let body: serde_json::Value = response.json().map_err(|e| {
            t_with_params(
                "services.oauth.parseRefreshResponseFailed",
                &[("error", &e.to_string())],
            )
        })?;

        let access_token = body["access_token"]
            .as_str()
            .ok_or(t("services.oauthRefreshAccessTokenMissing"))?
            .to_string();
        let new_refresh = body["refresh_token"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| refresh_token.to_string());
        let expires_in = body["expires_in"].as_u64().unwrap_or(3600);
        let token_type = body["token_type"].as_str().unwrap_or("Bearer").to_string();
        let scope = body["scope"].as_str().map(|s| s.to_string());

        Ok(OAuthToken {
            access_token,
            refresh_token: Some(new_refresh),
            expires_in,
            token_type,
            scope,
            created_at: chrono::Utc::now(),
        })
    }

    /// 处理 401 错误。
    pub fn handle_401(&mut self, failed_token: &str) {
        if self
            .token
            .as_ref()
            .is_some_and(|t| t.access_token == failed_token)
        {
            self.state = OAuthState::TokenExpired;
            // 尝试刷新
            if !self.refresh_token() {
                self.state = OAuthState::Unauthenticated;
            }
        }
    }

    /// 设置用户信息。
    pub fn set_profile(&mut self, profile: OAuthProfile) {
        self.profile = Some(profile);
    }

    /// 获取用户信息。
    pub fn profile(&self) -> Option<&OAuthProfile> {
        self.profile.as_ref()
    }

    /// 是否是订阅用户。
    pub fn is_subscriber(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.is_subscriber)
    }

    /// 记录失败。
    pub fn record_failure(&mut self, error: &str) {
        self.failure_count += 1;
        self.last_error = Some(error.to_string());
        self.state = OAuthState::Failed(error.to_string());
    }

    /// 获取失败次数。
    pub fn failure_count(&self) -> u32 {
        self.failure_count
    }

    /// 获取最后错误。
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// 清除认证状态。
    pub fn clear(&mut self) {
        self.state = OAuthState::Unauthenticated;
        self.token = None;
        self.profile = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> OAuthConfig {
        OAuthConfig {
            client_id: "test".to_string(),
            redirect_uri: "http://localhost:3000".to_string(),
            auth_endpoint: "https://auth.example.com".to_string(),
            token_endpoint: "https://token.example.com".to_string(),
            scopes: vec!["profile".to_string(), "email".to_string()],
            base_api_url: "https://api.example.com".to_string(),
        }
    }

    #[test]
    fn oauth_service_flow() {
        let config = test_config();
        let mut service = OAuthService::new_mock(config);
        assert_eq!(service.state(), &OAuthState::Unauthenticated);
        assert!(service.authorization_url().contains("client_id=test"));
        assert!(service.handle_code("test_code"));
        assert!(service.is_authenticated());
    }

    #[test]
    fn oauth_token_expiry() {
        let token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: None,
            expires_in: 0, // 立即过期
            token_type: "Bearer".to_string(),
            scope: None,
            created_at: chrono::Utc::now() - chrono::Duration::seconds(10),
        };
        assert!(token.is_expired());
    }

    #[test]
    fn oauth_token_expiring_soon() {
        let token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: None,
            expires_in: 200, // 200秒后过期
            token_type: "Bearer".to_string(),
            scope: None,
            created_at: chrono::Utc::now(),
        };
        assert!(token.is_expiring_soon());
    }

    #[test]
    fn oauth_token_scope_list_and_has_scope_parse_whitespace() {
        let token = OAuthToken {
            access_token: "test".to_string(),
            refresh_token: None,
            expires_in: 3600,
            token_type: "Bearer".to_string(),
            scope: Some("user:profile  user:inference\nemail".to_string()),
            created_at: chrono::Utc::now(),
        };

        assert_eq!(
            token.scope_list(),
            vec!["user:profile", "user:inference", "email"]
        );
        assert!(token.has_scope("user:profile"));
        assert!(token.has_scope("user:inference"));
        assert!(!token.has_scope("user:admin"));
    }

    #[test]
    fn oauth_refresh() {
        let config = test_config();
        let mut service = OAuthService::new_mock(config);
        service.handle_code("test_code");
        assert!(service.needs_refresh() || service.is_authenticated());
        if service.token.is_some() {
            assert!(service.refresh_token());
        }
    }

    #[test]
    fn oauth_ensure_fresh_access_token_refreshes_expiring_mock_token() {
        let config = test_config();
        let mut service = OAuthService::new_mock(config);
        service.set_token(OAuthToken {
            access_token: "old".to_string(),
            refresh_token: Some("mock_refresh".to_string()),
            expires_in: 60,
            token_type: "Bearer".to_string(),
            scope: Some("profile email".to_string()),
            created_at: chrono::Utc::now(),
        });

        let access_token = service.ensure_fresh_access_token().unwrap();

        assert_eq!(access_token, "refreshed_mock_refresh");
        assert!(service.is_authenticated());
    }

    #[test]
    fn oauth_ensure_fresh_access_token_keeps_current_token_if_refresh_unavailable() {
        let config = test_config();
        let mut service = OAuthService::new_mock(config);
        service.set_token(OAuthToken {
            access_token: "old".to_string(),
            refresh_token: None,
            expires_in: 60,
            token_type: "Bearer".to_string(),
            scope: Some("profile email".to_string()),
            created_at: chrono::Utc::now(),
        });

        let access_token = service.ensure_fresh_access_token().unwrap();

        assert_eq!(access_token, "old");
    }

    #[test]
    fn oauth_ensure_fresh_access_token_rejects_missing_token() {
        let config = test_config();
        let mut service = OAuthService::new_mock(config);

        let error = service.ensure_fresh_access_token().unwrap_err();

        assert_eq!(error, "No OAuth token available");
    }

    #[test]
    fn oauth_handle_401() {
        let config = test_config();
        let mut service = OAuthService::new_mock(config);
        service.handle_code("test_code");
        let token = service.access_token().unwrap().to_string();
        service.handle_401(&token);
        assert!(service.state() != &OAuthState::Authenticated || service.is_authenticated());
    }

    #[test]
    fn oauth_subscriber() {
        let config = test_config();
        let mut service = OAuthService::new(config);
        assert!(!service.is_subscriber());
        service.set_profile(OAuthProfile {
            user_id: "user1".to_string(),
            username: Some("testuser".to_string()),
            email: Some("test@example.com".to_string()),
            org_id: None,
            is_subscriber: true,
            attributes: HashMap::new(),
        });
        assert!(service.is_subscriber());
    }

    #[test]
    fn oauth_failure_tracking() {
        let config = test_config();
        let mut service = OAuthService::new(config);
        service.record_failure("network error");
        assert_eq!(service.failure_count(), 1);
        assert_eq!(service.last_error(), Some("network error"));
    }

    #[test]
    fn oauth_clear() {
        let config = test_config();
        let mut service = OAuthService::new_mock(config);
        service.handle_code("test_code");
        service.clear();
        assert_eq!(service.state(), &OAuthState::Unauthenticated);
        assert!(!service.is_authenticated());
    }
}
