//! MCP server headers 处理。
//!
//! 对齐 TS `headersHelper.ts` 中的纯合并和校验逻辑。执行外部 helper
//! 涉及 workspace trust 和 shell 运行，由上层受控 runtime 注入。

use crate::McpError;
use poem_i18n::t_with_params;
use std::collections::BTreeMap;

/// MCP headers。
pub type McpHeaders = BTreeMap<String, String>;

/// 解析 headers helper 输出。
pub fn parse_headers_helper_output(
    server_name: &str,
    stdout: &str,
) -> Result<McpHeaders, McpError> {
    let value: serde_json::Value =
        serde_json::from_str(stdout.trim()).map_err(|error| McpError::Parse {
            reason: t_with_params(
                "mcp.headers.parseHeadersOutputFailed",
                &[("server", server_name), ("error", &error.to_string())],
            ),
        })?;
    let object = value.as_object().ok_or_else(|| McpError::InvalidInput {
        reason: format!(
            "headersHelper for MCP server '{server_name}' must return a JSON object with string key-value pairs"
        ),
    })?;

    let mut headers = McpHeaders::new();
    for (key, value) in object {
        let Some(value) = value.as_str() else {
            return Err(McpError::InvalidInput {
                reason: format!(
                    "headersHelper for MCP server '{server_name}' returned non-string value for key \"{key}\""
                ),
            });
        };
        headers.insert(key.clone(), value.to_string());
    }
    Ok(headers)
}

/// 合并静态和动态 headers；动态 headers 覆盖静态 headers。
pub fn merge_mcp_server_headers(
    static_headers: &McpHeaders,
    dynamic_headers: &McpHeaders,
) -> McpHeaders {
    let mut merged = static_headers.clone();
    for (key, value) in dynamic_headers {
        merged.insert(key.clone(), value.clone());
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_string_headers() {
        let headers = parse_headers_helper_output("github", r#"{"A":"1","B":"2"}"#).unwrap();
        assert_eq!(headers.get("A").unwrap(), "1");
    }

    #[test]
    fn rejects_non_object_or_non_string_headers() {
        assert!(parse_headers_helper_output("github", "[]").is_err());
        assert!(parse_headers_helper_output("github", r#"{"A":1}"#).is_err());
    }

    #[test]
    fn dynamic_headers_override_static_headers() {
        let static_headers = McpHeaders::from([
            ("Authorization".to_string(), "old".to_string()),
            ("A".to_string(), "1".to_string()),
        ]);
        let dynamic_headers = McpHeaders::from([("Authorization".to_string(), "new".to_string())]);
        let merged = merge_mcp_server_headers(&static_headers, &dynamic_headers);
        assert_eq!(merged.get("Authorization").unwrap(), "new");
        assert_eq!(merged.get("A").unwrap(), "1");
    }
}
