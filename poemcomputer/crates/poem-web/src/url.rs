use crate::WebError;
use poem_i18n::{t, t_with_params};

/// WebFetch 允许的最大 URL 长度。
///
/// 该值对齐 TS `WebFetchTool/utils.ts` 中的 `MAX_URL_LENGTH`。
const MAX_URL_LENGTH: usize = 2000;

/// 解析后的 URL。
///
/// 当前支持解析 `http://host[:port]/path` 和 `https://host[:port]/path`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    /// 协议。
    pub scheme: String,
    /// 主机。
    pub host: String,
    /// 端口。
    pub port: u16,
    /// 路径和查询。
    pub path: String,
}

impl ParsedUrl {
    /// 解析 URL。
    ///
    /// `url` 是原始 URL；返回值用于 HTTP 请求构造。
    pub fn parse(url: &str) -> Result<Self, WebError> {
        if url
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
        {
            return Err(WebError::InvalidInput {
                reason: "URL cannot contain raw whitespace or control characters".into(),
            });
        }
        if url.len() > MAX_URL_LENGTH {
            return Err(WebError::InvalidInput {
                reason: t_with_params(
                    "web.urlTooLong",
                    &[("maxLength", &MAX_URL_LENGTH.to_string())],
                ),
            });
        }
        let (scheme, rest, default_port) = if let Some(rest) = url.strip_prefix("http://") {
            ("http", rest, 80)
        } else if let Some(rest) = url.strip_prefix("https://") {
            ("https", rest, 443)
        } else {
            return Err(WebError::InvalidInput {
                reason: t("web.urlMustStartWithHttp").to_string(),
            });
        };
        let (host_port, path) = rest.split_once('/').unwrap_or((rest, ""));
        if host_port.is_empty() {
            return Err(WebError::InvalidInput {
                reason: t("web.urlHostCannotBeEmpty").to_string(),
            });
        }
        if host_port.contains('@') {
            return Err(WebError::InvalidInput {
                reason: t("web.urlCannotContainUsernameOrPassword").to_string(),
            });
        }
        let (host, port) = match host_port.split_once(':') {
            Some((host, port)) => (
                host.to_string(),
                port.parse::<u16>().map_err(|_| WebError::InvalidInput {
                    reason: t("web.urlPortInvalid").to_string(),
                })?,
            ),
            None => (host_port.to_string(), default_port),
        };
        let public_host = host.trim_matches(['[', ']']);
        if public_host.split('.').count() < 2 {
            return Err(WebError::InvalidInput {
                reason: t("web.urlHostMustBePublicDomainOrIp").to_string(),
            });
        }
        Ok(Self {
            scheme: scheme.to_string(),
            host,
            port,
            path: format!("/{path}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::ParsedUrl;
    use crate::WebError;

    #[test]
    fn rejects_http_request_injection_before_resolution() {
        for value in [
            "http://example.com/a\r\nX-Injected: yes",
            "http://exam\nple.com/a",
            "http://example.com/a b",
        ] {
            assert!(ParsedUrl::parse(value).is_err());
        }
        assert!(ParsedUrl::parse("http://example.com/a%20b").is_ok());
    }

    /// 校验 WebFetch URL 解析拒绝 TS `validateURL` 也拒绝的危险输入。
    #[test]
    fn parse_rejects_ts_webfetch_validate_url_failures() {
        let credential_result = ParsedUrl::parse("https://user@example.com/path");
        assert!(matches!(
            credential_result,
            Err(WebError::InvalidInput { reason }) if reason.contains("用户名或密码")
        ));

        let local_result = ParsedUrl::parse("https://localhost/path");
        assert!(matches!(
            local_result,
            Err(WebError::InvalidInput { reason }) if reason.contains("可公开解析")
        ));

        let long_url = format!("https://example.com/{}", "a".repeat(2001));
        let length_result = ParsedUrl::parse(&long_url);
        assert!(matches!(
            length_result,
            Err(WebError::InvalidInput { reason }) if reason.contains("2000")
        ));
    }
}
