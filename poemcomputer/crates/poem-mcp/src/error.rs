//! MCP error types with unique error codes.
//!
//! Error code format: [0xP000XXXX]
//! Error codes for poem-mcp: 0xP000F001 - 0xP000F999

use poem_i18n::{t, t_with_params};
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io;

/// MCP error with unique error codes.
///
/// Error codes:
/// - 0xP000F001: InvalidInput
/// - 0xP000F002: Unauthorized
/// - 0xP000F003: Cancelled
/// - 0xP000F004: TimedOut
/// - 0xP000F005: NotConnected
/// - 0xP000F006: SessionExpired
/// - 0xP000F007: Parse
/// - 0xP000F008: Io
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpError {
    /// [0xP000F009] A side-effecting request was sent but its result is unknown.
    OutcomeUnknown { method: String, reason: String },
    /// [0xP000F001] Invalid input.
    InvalidInput {
        /// Error reason.
        reason: String,
    },

    /// [0xP000F002] Unauthorized.
    Unauthorized,

    /// [0xP000F003] Request cancelled.
    Cancelled,

    /// [0xP000F004] Request timed out.
    TimedOut,

    /// [0xP000F005] Not connected.
    NotConnected,

    /// [0xP000F006] Session expired.
    SessionExpired {
        /// Server message.
        message: String,
    },

    /// [0xP000F007] Parse error.
    Parse {
        /// Error reason.
        reason: String,
    },

    /// [0xP000F008] IO error.
    Io {
        /// Error context.
        context: String,
        /// Error description.
        description: String,
    },
}

impl Display for McpError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            McpError::OutcomeUnknown { method, reason } => write!(
                formatter,
                "[0xP000F009] outcome_unknown: {method}; automatic replay disabled; {}",
                redact_diagnostic(reason)
            ),
            McpError::InvalidInput { reason } => {
                let reason = redact_diagnostic(reason);
                write!(
                    formatter,
                    "{}",
                    t_with_params("mcp.error.invalidInput", &[("reason", &reason)])
                )
            }
            McpError::Unauthorized => write!(formatter, "{}", t("mcp.error.unauthorized")),
            McpError::Cancelled => write!(formatter, "{}", t("mcp.error.cancelled")),
            McpError::TimedOut => write!(formatter, "{}", t("mcp.error.timedOut")),
            McpError::NotConnected => write!(formatter, "{}", t("mcp.error.notConnected")),
            McpError::SessionExpired { message } => {
                let message = redact_diagnostic(message);
                write!(
                    formatter,
                    "{}",
                    t_with_params("mcp.error.sessionExpired", &[("message", &message)])
                )
            }
            McpError::Parse { reason } => {
                let reason = redact_diagnostic(reason);
                write!(
                    formatter,
                    "{}",
                    t_with_params("mcp.error.parse", &[("reason", &reason)])
                )
            }
            McpError::Io {
                context,
                description,
            } => {
                let context = redact_diagnostic(context);
                let description = redact_diagnostic(description);
                write!(
                    formatter,
                    "{}",
                    t_with_params(
                        "mcp.error.io",
                        &[("context", &context), ("description", &description)]
                    )
                )
            }
        }
    }
}

impl Error for McpError {}

impl From<io::Error> for McpError {
    fn from(error: io::Error) -> Self {
        McpError::Io {
            context: t("mcp.error.ioOperation"),
            description: error.to_string(),
        }
    }
}

impl McpError {
    /// Get error code.
    pub fn error_code(&self) -> &'static str {
        match self {
            McpError::OutcomeUnknown { .. } => "0xP000F009",
            McpError::InvalidInput { .. } => "0xP000F001",
            McpError::Unauthorized => "0xP000F002",
            McpError::Cancelled => "0xP000F003",
            McpError::TimedOut => "0xP000F004",
            McpError::NotConnected => "0xP000F005",
            McpError::SessionExpired { .. } => "0xP000F006",
            McpError::Parse { .. } => "0xP000F007",
            McpError::Io { .. } => "0xP000F008",
        }
    }
}

/// Remove credentials before exporting transport diagnostics or plugin logs.
/// 脱敏文本中 URL 的查询参数值、fragment 与 userinfo 密码。
///
/// - `?token=abc&x=1` 变为 `?token=<redacted>&x=<redacted>`（保留参数名）。
/// - `https://user:pw@host/` 变为 `https://user@host/`（去掉密码）。
/// - fragment 整体替换为 `#<redacted>`（OAuth implicit 流程可能把 token 放在 fragment）。
pub fn redact_url_query(value: &str) -> String {
    static URL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    URL.get_or_init(|| regex::Regex::new(r#"[A-Za-z][A-Za-z0-9+.\-]*://[^\s"'<>\]\)]*"#).unwrap())
        .replace_all(value, |caps: &regex::Captures| redact_single_url(&caps[0]))
        .into_owned()
}

fn redact_single_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let authority = match authority.rsplit_once('@') {
        Some((userinfo, host)) => {
            let user = userinfo.split_once(':').map_or(userinfo, |(user, _)| user);
            format!("{user}@{host}")
        }
        None => authority.to_string(),
    };
    let (before_fragment, has_fragment) = match tail.split_once('#') {
        Some((before, _)) => (before, true),
        None => (tail, false),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (before_fragment, None),
    };
    let mut out = format!("{scheme}://{authority}{path}");
    if let Some(query) = query {
        let params = query
            .split('&')
            .map(|param| match param.split_once('=') {
                Some((key, _)) => format!("{key}=<redacted>"),
                None if param.is_empty() => String::new(),
                None => "<redacted>".to_string(),
            })
            .collect::<Vec<_>>();
        out.push('?');
        out.push_str(&params.join("&"));
    }
    if has_fragment {
        out.push_str("#<redacted>");
    }
    out
}

pub fn redact_diagnostic(value: &str) -> String {
    static SECRETS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let regex = SECRETS.get_or_init(|| regex::Regex::new(r#"(?i)((?:api[-_]?key|access[-_]?token|refresh[-_]?token|token|password|passwd|secret|authorization)(?:["']?\s*[:=]\s*["']?|\s+)|bearer\s+)[^\s"'&,;}]+"#).unwrap());
    let text = regex.replace_all(value, "${1}<redacted>");
    let text = redact_url_query(&text);
    static USERINFO: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    USERINFO
        .get_or_init(|| regex::Regex::new(r"(?i)(https?://)[^/@\s]+@").unwrap())
        .replace_all(&text, "${1}<redacted>@")
        .into_owned()
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    #[test]
    fn credentials_are_redacted_in_flags_json_headers_and_urls() {
        for value in [
            "--api-key=synthetic",
            "--password synthetic",
            r#"{"access_token":"synthetic"}"#,
            "Bearer synthetic",
            "https://user:synthetic@example.test/path?token=synthetic",
        ] {
            assert!(
                !redact_diagnostic(value).contains("synthetic"),
                "{}",
                redact_diagnostic(value)
            );
        }
        assert_eq!(
            redact_diagnostic("missing entry main.py"),
            "missing entry main.py"
        );
    }
}

#[cfg(test)]
mod url_redaction_tests {
    use super::*;

    #[test]
    fn redact_url_query_masks_query_values_and_keeps_keys() {
        assert_eq!(
            redact_url_query("GET https://h.test/mcp?token=abc&x=1 failed"),
            "GET https://h.test/mcp?token=<redacted>&x=<redacted> failed"
        );
        assert!(!redact_url_query("http://h/?token=abc&x=1").contains("abc"));
    }

    #[test]
    fn redact_url_query_strips_userinfo_password() {
        let out = redact_url_query("connect https://user:pw@host/path failed");
        assert_eq!(out, "connect https://user@host/path failed");
        assert!(!out.contains("pw"));
    }

    #[test]
    fn redact_url_query_masks_fragment_and_leaves_plain_text() {
        assert_eq!(
            redact_url_query("https://h/cb#access_token=zzz"),
            "https://h/cb#<redacted>"
        );
        assert_eq!(redact_url_query("no url here: x=1"), "no url here: x=1");
    }

    #[test]
    fn mcp_error_display_redacts_url_query() {
        let error = McpError::Io {
            context: "MCP SSE".into(),
            description: "error sending request for url (https://h.test/sse?token=abc)".into(),
        };
        assert!(!error.to_string().contains("abc"));
    }
}
