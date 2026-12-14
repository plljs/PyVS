//! CCR work secret URL 辅助函数。
//!
//! 这些纯辅助函数镜像了 TypeScript `bridge/workSecret.ts` 中的 URL 和带标签的
//! session-id 语义。它们不打开网络连接也不解码 secret。

use crate::RemoteError;
use poem_i18n::t_with_params;

/// 构建旧版 session-ingress WebSocket SDK URL。
///
/// TypeScript 在 localhost 时使用 `ws://.../v2/session_ingress/ws/{sessionId}`，
/// 生产环境使用 `wss://.../v1/session_ingress/ws/{sessionId}`，以便 Envoy 可以将
/// `/v1` 重写为 session-ingress 的 `/v2`。
pub fn build_sdk_url(api_base_url: &str, session_id: &str) -> Result<String, RemoteError> {
    let api_base_url = api_base_url.trim();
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

    let is_localhost = api_base_url.contains("localhost") || api_base_url.contains("127.0.0.1");
    let protocol = if is_localhost { "ws" } else { "wss" };
    let version = if is_localhost { "v2" } else { "v1" };
    let host = strip_http_scheme(api_base_url).trim_end_matches('/');
    Ok(format!(
        "{protocol}://{host}/{version}/session_ingress/ws/{session_id}"
    ))
}

/// 构建 worker 注册使用的 CCR v2 HTTP session URL。
pub fn build_ccr_v2_sdk_url(api_base_url: &str, session_id: &str) -> Result<String, RemoteError> {
    let api_base_url = api_base_url.trim();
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
    Ok(format!(
        "{}/v1/code/sessions/{}",
        api_base_url.trim_end_matches('/'),
        session_id
    ))
}

/// 通过 body 后缀比较带标签的 CCR session ID。
///
/// 带标签的 ID 形如 `session_<body>` 和 `cse_staging_<body>`。最后一个下划线后的
/// body 至少需要四个字节，以避免对格式错误的短后缀进行意外匹配。
pub fn same_session_id(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let a_body = a.rsplit_once('_').map(|(_, body)| body).unwrap_or(a);
    let b_body = b.rsplit_once('_').map(|(_, body)| body).unwrap_or(b);
    a_body.len() >= 4 && a_body == b_body
}

fn strip_http_scheme(value: &str) -> &str {
    value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
        .unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_sdk_url_matches_ts_localhost_and_production_paths() {
        assert_eq!(
            build_sdk_url("http://localhost:8787/", "session_abc123").unwrap(),
            "ws://localhost:8787/v2/session_ingress/ws/session_abc123"
        );
        assert_eq!(
            build_sdk_url("https://api.poem.ai///", "session_abc123").unwrap(),
            "wss://api.poem.ai/v1/session_ingress/ws/session_abc123"
        );
        assert_eq!(
            build_sdk_url("http://127.0.0.1:3000", "cse_abc123").unwrap(),
            "ws://127.0.0.1:3000/v2/session_ingress/ws/cse_abc123"
        );
    }

    #[test]
    fn build_ccr_v2_sdk_url_matches_ts_worker_session_path() {
        assert_eq!(
            build_ccr_v2_sdk_url("https://api.poem.ai/", "cse_abc123").unwrap(),
            "https://api.poem.ai/v1/code/sessions/cse_abc123"
        );
    }

    #[test]
    fn same_session_id_ignores_tag_prefix_like_ts() {
        assert!(same_session_id("session_abcdef", "cse_abcdef"));
        assert!(same_session_id("session_staging_abcdef", "cse_abcdef"));
        assert!(same_session_id("bare-session", "bare-session"));
        assert!(!same_session_id("session_abc", "cse_abc"));
        assert!(!same_session_id("session_abcdef", "cse_ghijkl"));
    }

    #[test]
    fn url_helpers_reject_empty_inputs() {
        assert!(build_sdk_url("", "session_abc").is_err());
        assert!(build_sdk_url("https://api.poem.ai", "").is_err());
        assert!(build_ccr_v2_sdk_url("", "session_abc").is_err());
        assert!(build_ccr_v2_sdk_url("https://api.poem.ai", "").is_err());
    }
}
