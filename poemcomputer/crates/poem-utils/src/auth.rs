//! 认证工具函数。
//!
//! 本模块对齐 TS `utils/auth.ts`，提供认证操作工具。

use serde::{Deserialize, Serialize};

/// 认证状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthState {
    /// 未认证。
    Unauthenticated,
    /// 已认证。
    Authenticated,
    /// 认证过期。
    Expired,
    /// 认证错误。
    Error(String),
}

/// 认证信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthInfo {
    /// 访问令牌。
    pub access_token: Option<String>,
    /// 刷新令牌。
    pub refresh_token: Option<String>,
    /// 过期时间。
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 用户 ID。
    pub user_id: Option<String>,
    /// 组织 ID。
    pub org_id: Option<String>,
}

/// 认证配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    /// API 密钥。
    pub api_key: Option<String>,
    /// OAuth 客户端 ID。
    pub oauth_client_id: Option<String>,
    /// OAuth 重定向 URI。
    pub oauth_redirect_uri: Option<String>,
}

/// 判断是否已认证。
pub fn is_authenticated(info: &AuthInfo) -> bool {
    info.access_token.is_some()
}

/// 判断认证是否过期。
pub fn is_expired(info: &AuthInfo) -> bool {
    if let Some(expires_at) = info.expires_at {
        chrono::Utc::now() > expires_at
    } else {
        false
    }
}

/// 获取认证状态。
pub fn get_auth_state(info: &AuthInfo) -> AuthState {
    if info.access_token.is_none() {
        AuthState::Unauthenticated
    } else if is_expired(info) {
        AuthState::Expired
    } else {
        AuthState::Authenticated
    }
}

/// 从环境变量获取 API 密钥。
pub fn get_api_key_from_env() -> Option<String> {
    std::env::var("ANTHROPIC_API_KEY").ok()
}

/// 从配置文件获取 API 密钥。
///
/// 按优先级检查以下位置：
/// 1. `~/.poemai/config.json` 中的 `api_key` 字段
/// 2. `~/.poemai/credentials.json` 中的 `api_key` 字段
pub fn get_api_key_from_config() -> Option<String> {
    // 尝试 ~/.poemai/config.json
    let config_path = poem_config::cache_migration::credentials_directory().join("config.json");
    if let Ok(content) = std::fs::read_to_string(&config_path)
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&content)
        && let Some(key) = json.get("api_key").and_then(|v| v.as_str())
        && !key.is_empty()
    {
        return Some(key.to_string());
    }

    // 尝试 ~/.poemai/credentials.json
    let cred_path = poem_config::cache_migration::credentials_directory().join("credentials.json");
    if let Ok(content) = std::fs::read_to_string(&cred_path)
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&content)
        && let Some(key) = json.get("api_key").and_then(|v| v.as_str())
        && !key.is_empty()
    {
        return Some(key.to_string());
    }

    None
}

/// 获取 API 密钥。
pub fn get_api_key() -> Option<String> {
    get_api_key_from_env().or_else(get_api_key_from_config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_auth_state() {
        let info = AuthInfo {
            access_token: Some("token".to_string()),
            refresh_token: None,
            expires_at: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            user_id: None,
            org_id: None,
        };
        assert_eq!(get_auth_state(&info), AuthState::Authenticated);
    }

    #[test]
    fn test_auth_expired() {
        let info = AuthInfo {
            access_token: Some("token".to_string()),
            refresh_token: None,
            expires_at: Some(chrono::Utc::now() - chrono::Duration::hours(1)),
            user_id: None,
            org_id: None,
        };
        assert_eq!(get_auth_state(&info), AuthState::Expired);
    }
}
