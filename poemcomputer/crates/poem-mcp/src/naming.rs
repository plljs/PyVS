//! MCP 名称规范化和字符串解析。
//!
//! 对齐 TS `services/mcp/normalization.ts` 与 `mcpStringUtils.ts`。

/// Poem.ai 托管 server 名称前缀。
const POEMAI_SERVER_PREFIX: &str = "poem.ai ";

/// MCP 工具/服务器信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpNameInfo {
    /// server 名称。
    pub server_name: String,
    /// 可选 tool 名称。
    pub tool_name: Option<String>,
}

/// 工具权限检查输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPermissionToolName {
    /// 工具展示名。
    pub name: String,
    /// MCP server/tool 信息。
    pub mcp_info: Option<McpToolIdentity>,
}

/// MCP tool identity。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolIdentity {
    /// server 名称。
    pub server_name: String,
    /// tool 名称。
    pub tool_name: String,
}

/// 规范化 MCP 名称。
///
/// MCP API 只接受 `^[a-zA-Z0-9_-]{1,64}$` 风格名称；旧版把其它字符替换为 `_`。
/// 对 `poem.ai ` 开头的托管 server，会额外折叠连续 `_` 并去掉首尾 `_`，避免干扰
/// `mcp__server__tool` 分隔符。
pub fn normalize_name_for_mcp(name: &str) -> String {
    let mut normalized = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();

    if name.starts_with(POEMAI_SERVER_PREFIX) {
        let mut collapsed = String::with_capacity(normalized.len());
        let mut previous_underscore = false;
        for ch in normalized.chars() {
            if ch == '_' {
                if !previous_underscore {
                    collapsed.push(ch);
                }
                previous_underscore = true;
            } else {
                collapsed.push(ch);
                previous_underscore = false;
            }
        }
        normalized = collapsed.trim_matches('_').to_string();
    }

    normalized
}

/// 从 MCP 工具字符串解析 server/tool 信息。
pub fn mcp_info_from_string(tool_string: &str) -> Option<McpNameInfo> {
    let mut parts = tool_string.split("__");
    let mcp_part = parts.next()?;
    let server_name = parts.next()?;
    if mcp_part != "mcp" || server_name.is_empty() {
        return None;
    }
    let rest = parts.collect::<Vec<_>>();
    let tool_name = if rest.is_empty() {
        None
    } else {
        Some(rest.join("__"))
    };
    Some(McpNameInfo {
        server_name: server_name.to_string(),
        tool_name,
    })
}

/// 生成 MCP server 工具名前缀。
pub fn get_mcp_prefix(server_name: &str) -> String {
    format!("mcp__{}__", normalize_name_for_mcp(server_name))
}

/// 构建完整 MCP 工具名。
pub fn build_mcp_tool_name(server_name: &str, tool_name: &str) -> String {
    let full = format!(
        "{}{}",
        get_mcp_prefix(server_name),
        normalize_name_for_mcp(tool_name)
    );
    if full.len() <= 64 {
        return full;
    }
    use sha2::{Digest, Sha256};
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{server_name}\0{tool_name}").as_bytes())
    );
    // Normalized names are ASCII. Preserve a readable prefix and stable identity.
    format!("{}_{}", &full[..47], &digest[..16])
}

/// 返回用于权限规则匹配的工具名。
pub fn get_tool_name_for_permission_check(tool: &McpPermissionToolName) -> String {
    match &tool.mcp_info {
        Some(info) => build_mcp_tool_name(&info.server_name, &info.tool_name),
        None => tool.name.clone(),
    }
}

/// 从完整 MCP 名称中移除 server 前缀。
pub fn get_mcp_display_name(full_name: &str, server_name: &str) -> String {
    full_name
        .strip_prefix(&get_mcp_prefix(server_name))
        .unwrap_or(full_name)
        .to_string()
}

/// 从用户可见 MCP 名称中提取 tool display name。
pub fn extract_mcp_tool_display_name(user_facing_name: &str) -> String {
    let trimmed = user_facing_name.trim();
    let without_suffix = trimmed
        .strip_suffix("(MCP)")
        .map(str::trim_end)
        .unwrap_or(trimmed)
        .trim()
        .to_string();
    if let Some(index) = without_suffix.find(" - ") {
        without_suffix[index + 3..].trim().to_string()
    } else {
        without_suffix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_mcp_names_are_bounded_stable_and_distinct() {
        let name = "long_tool_name_".repeat(8);
        let a = build_mcp_tool_name("kicad", &name);
        assert_eq!(a.len(), 64);
        assert_eq!(a, build_mcp_tool_name("kicad", &name));
        assert_ne!(a, build_mcp_tool_name("kicad", &(name + "x")));
    }

    #[test]
    fn normalizes_names_like_ts() {
        assert_eq!(normalize_name_for_mcp("server.name one"), "server_name_one");
        assert_eq!(
            normalize_name_for_mcp("poem.ai github.server "),
            "poem_ai_github_server"
        );
        assert_eq!(normalize_name_for_mcp("already_ok-1"), "already_ok-1");
    }

    #[test]
    fn parses_mcp_info_and_preserves_tool_double_underscores() {
        assert_eq!(
            mcp_info_from_string("mcp__github__issue__create"),
            Some(McpNameInfo {
                server_name: "github".to_string(),
                tool_name: Some("issue__create".to_string())
            })
        );
        assert_eq!(
            mcp_info_from_string("mcp__github"),
            Some(McpNameInfo {
                server_name: "github".to_string(),
                tool_name: None
            })
        );
        assert!(mcp_info_from_string("Read").is_none());
    }

    #[test]
    fn builds_permission_names() {
        let tool = McpPermissionToolName {
            name: "Write".to_string(),
            mcp_info: Some(McpToolIdentity {
                server_name: "server.one".to_string(),
                tool_name: "Write".to_string(),
            }),
        };
        assert_eq!(
            get_tool_name_for_permission_check(&tool),
            "mcp__server_one__Write"
        );
    }

    #[test]
    fn extracts_display_names() {
        assert_eq!(
            get_mcp_display_name("mcp__github__create_issue", "github"),
            "create_issue"
        );
        assert_eq!(
            extract_mcp_tool_display_name("github - Add comment (MCP)"),
            "Add comment"
        );
        assert_eq!(extract_mcp_tool_display_name("Plain (MCP)"), "Plain");
    }
}

#[cfg(test)]
mod plugin_server_name_tests {
    use super::*;

    /// The plugin's MCP server is registered as `plugin:<id>:<server>`. Its tool names must
    /// round-trip through `mcp__<server>__<tool>` so permission rules and the UI can find them.
    #[test]
    fn plugin_server_tool_names_are_stable_and_parseable() {
        let name = build_mcp_tool_name("plugin:computer-use:computer-use-host", "screenshot");
        assert_eq!(
            name,
            "mcp__plugin_computer-use_computer-use-host__screenshot"
        );
        let info = mcp_info_from_string(&name).expect("parseable");
        assert_eq!(info.server_name, "plugin_computer-use_computer-use-host");
        assert_eq!(info.tool_name.as_deref(), Some("screenshot"));
    }
}
