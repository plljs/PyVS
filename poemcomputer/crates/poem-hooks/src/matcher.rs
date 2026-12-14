//! 工具名称模式匹配。
//!
//! 对齐 TS `utils/permissions/shellRuleMatching.ts` 和 `permissions.ts` 中的
//! `toolMatchesRule()` 逻辑，支持精确匹配、通配符和 MCP 服务器级前缀匹配。

/// 判断工具名称是否匹配模式。
///
/// 支持以下匹配方式：
/// - 空字符串或 `*` 匹配全部
/// - 精确匹配：`"Bash"` 匹配 `"Bash"`
/// - 管道分隔精确匹配：`"Bash|Write"` 匹配 `"Bash"` 或 `"Write"`
/// - 正则匹配：`"^Bash.*"` 匹配 `"BashTool"` 等
/// - MCP 服务器级匹配：`"mcp__server1"` 匹配 `"mcp__server1__tool1"`
pub fn matches_tool_pattern(pattern: &str, tool_name: &str) -> bool {
    let pattern = pattern.trim();
    let canonical_tool_name = normalize_legacy_tool_name(tool_name);
    if pattern.is_empty() || pattern == "*" {
        return true;
    }

    // 精确匹配
    if normalize_legacy_tool_name(pattern) == canonical_tool_name {
        return true;
    }

    // MCP 服务器级匹配
    if let Some(server_pattern) = parse_mcp_pattern(pattern)
        && let Some(server_tool) = parse_mcp_name(tool_name)
    {
        // 服务器名称必须匹配
        if server_pattern.server_name != server_tool.server_name {
            return false;
        }
        return match (&server_pattern.tool_name, &server_tool.tool_name) {
            (Some(tn), Some(tt)) if tn == "*" || tn == tt => true,
            (None, _) => true,
            _ => false,
        };
    }

    // TS `matchesPattern` 中只含字母数字下划线和管道符的 matcher
    // 被视为简单名称或管道分隔名称列表，而不是正则。
    if pattern
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '|')
    {
        return pattern
            .split('|')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .any(|item| normalize_legacy_tool_name(item) == canonical_tool_name);
    }

    // 其余模式按 TS 语义视为正则表达式。无效正则默认不匹配。
    match_regex_pattern(pattern, canonical_tool_name)
}

/// 规范化旧工具名。
fn normalize_legacy_tool_name(name: &str) -> &str {
    match name {
        "Task" => "Agent",
        "KillShell" => "TaskStop",
        "AgentOutputTool" | "BashOutputTool" => "TaskOutput",
        _ => name,
    }
}

/// 返回某个规范工具名对应的旧工具名。
fn legacy_tool_names(canonical_name: &str) -> &'static [&'static str] {
    match canonical_name {
        "Agent" => &["Task"],
        "TaskStop" => &["KillShell"],
        "TaskOutput" => &["AgentOutputTool", "BashOutputTool"],
        _ => &[],
    }
}

/// MCP 名称结构。
#[derive(Debug, Clone, PartialEq, Eq)]
struct McpName {
    server_name: String,
    tool_name: Option<String>,
}

/// 解析 MCP 工具名称。
///
/// 格式：`mcp__server__tool` 或 `mcp__server`
fn parse_mcp_name(name: &str) -> Option<McpName> {
    if !name.starts_with("mcp__") {
        return None;
    }
    let rest = &name[5..];
    let parts: Vec<&str> = rest.splitn(3, "__").collect();
    match parts.len() {
        2 => Some(McpName {
            server_name: parts[0].to_string(),
            tool_name: Some(parts[1].to_string()),
        }),
        1 => Some(McpName {
            server_name: parts[0].to_string(),
            tool_name: None,
        }),
        _ => None,
    }
}

/// 解析 MCP 模式。
fn parse_mcp_pattern(pattern: &str) -> Option<McpName> {
    parse_mcp_name(pattern)
}

/// 正则模式匹配。
///
/// 对齐 TS：除了简单名称/管道列表以外，其余 matcher 传给 `RegExp`。
fn match_regex_pattern(pattern: &str, text: &str) -> bool {
    if let Ok(re) = regex::Regex::new(pattern) {
        re.is_match(text)
            || legacy_tool_names(text)
                .iter()
                .any(|legacy_name| re.is_match(legacy_name))
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match() {
        assert!(matches_tool_pattern("Bash", "Bash"));
        assert!(!matches_tool_pattern("Bash", "Read"));
    }

    #[test]
    fn wildcard_match() {
        assert!(matches_tool_pattern("^Bash.*", "BashTool"));
        assert!(matches_tool_pattern(".*Tool$", "BashTool"));
        assert!(matches_tool_pattern("*", "Anything"));
    }

    #[test]
    fn pipe_separated_exact_match() {
        assert!(matches_tool_pattern("Bash|Write", "Bash"));
        assert!(matches_tool_pattern("Bash|Write", "Write"));
        assert!(!matches_tool_pattern("Bash|Write", "Read"));
    }

    #[test]
    fn legacy_tool_aliases_match_simple_patterns() {
        assert!(matches_tool_pattern("Task", "Agent"));
        assert!(matches_tool_pattern("KillShell", "TaskStop"));
        assert!(matches_tool_pattern("AgentOutputTool", "TaskOutput"));
        assert!(matches_tool_pattern("BashOutputTool", "TaskOutput"));

        assert!(matches_tool_pattern("Agent", "Task"));
        assert!(matches_tool_pattern("TaskStop", "KillShell"));
        assert!(matches_tool_pattern("TaskOutput", "AgentOutputTool"));
    }

    #[test]
    fn legacy_tool_aliases_match_pipe_patterns() {
        assert!(matches_tool_pattern("Task|Write", "Agent"));
        assert!(matches_tool_pattern("KillShell|Bash", "TaskStop"));
        assert!(matches_tool_pattern(
            "AgentOutputTool|BashOutputTool",
            "TaskOutput"
        ));
    }

    #[test]
    fn legacy_tool_aliases_match_regex_patterns() {
        assert!(matches_tool_pattern("^Task$", "Agent"));
        assert!(matches_tool_pattern("^KillShell$", "TaskStop"));
        assert!(matches_tool_pattern("^AgentOutputTool$", "TaskOutput"));
        assert!(matches_tool_pattern("^BashOutputTool$", "TaskOutput"));
    }

    #[test]
    fn invalid_regex_does_not_match() {
        assert!(!matches_tool_pattern("[", "Bash"));
    }

    #[test]
    fn mcp_server_level_match() {
        // 规则 "mcp__server1" 匹配 "mcp__server1__tool1"
        assert!(matches_tool_pattern("mcp__server1", "mcp__server1__tool1"));
        assert!(matches_tool_pattern("mcp__server1", "mcp__server1__tool2"));
        assert!(!matches_tool_pattern("mcp__server1", "mcp__server2__tool1"));
    }

    #[test]
    fn mcp_wildcard_match() {
        // 规则 "mcp__server1__*" 匹配 "mcp__server1__tool1"
        assert!(matches_tool_pattern(
            "mcp__server1__*",
            "mcp__server1__tool1"
        ));
        assert!(!matches_tool_pattern(
            "mcp__server1__*",
            "mcp__server2__tool1"
        ));
    }

    #[test]
    fn mcp_exact_match() {
        assert!(matches_tool_pattern(
            "mcp__server1__tool1",
            "mcp__server1__tool1"
        ));
        assert!(!matches_tool_pattern(
            "mcp__server1__tool1",
            "mcp__server1__tool2"
        ));
    }

    #[test]
    fn no_match() {
        assert!(!matches_tool_pattern("Bash", "Read"));
        assert!(!matches_tool_pattern("mcp__server1", "Bash"));
    }
}
