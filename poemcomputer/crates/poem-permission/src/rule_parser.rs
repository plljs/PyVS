//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：rule_parser.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限规则字符串解析。
//!
//! 本模块对齐 TS `utils/permissions/permissionRuleParser.ts` 的纯解析逻辑。
//! 它只处理旧权限规则的字符串形态，不读取配置、不访问文件系统，也不做最终权限决策。

/// 解析后的权限规则值。
///
/// 旧配置使用 `ToolName` 或 `ToolName(content)` 字符串保存规则。
/// Rust 内部使用结构体保存，避免调用方重复解析和错误处理转义括号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRuleValue {
    /// 规范化后的工具名称。
    ///
    /// 这里会把旧工具名别名映射为当前规范名称。
    pub tool_name: String,
    /// 可选的规则内容。
    ///
    /// `None` 表示工具级规则；`Some` 表示内容级规则，例如 `Bash(npm:*)`。
    pub rule_content: Option<String>,
}

impl PermissionRuleValue {
    /// 构造工具级规则值。
    ///
    /// `tool_name` 是旧配置中的工具名称；返回值会先经过旧工具名别名归一化。
    pub fn tool(tool_name: impl Into<String>) -> Self {
        Self {
            tool_name: normalize_legacy_tool_name(&tool_name.into()),
            rule_content: None,
        }
    }

    /// 构造内容级规则值。
    ///
    /// `tool_name` 是工具名称；`rule_content` 是未转义的内容规则。
    /// 返回值不验证内容匹配语义，只保存解析结果。
    pub fn tool_content(tool_name: impl Into<String>, rule_content: impl Into<String>) -> Self {
        Self {
            tool_name: normalize_legacy_tool_name(&tool_name.into()),
            rule_content: Some(rule_content.into()),
        }
    }
}

/// 规范化旧工具名。
///
/// `name` 是旧配置、hook 或 transcript 中保存的工具名。
/// 返回值对齐 TS `LEGACY_TOOL_NAME_ALIASES` 的稳定别名映射。
pub fn normalize_legacy_tool_name(name: &str) -> String {
    match name {
        "Task" => "Agent".to_string(),
        "KillShell" => "TaskStop".to_string(),
        "AgentOutputTool" | "BashOutputTool" => "TaskOutput".to_string(),
        "Brief" => "Brief".to_string(),
        other => other.to_string(),
    }
}

/// 返回规范工具名对应的旧工具名列表。
///
/// `canonical_name` 是当前规范工具名；返回值用于展示和兼容扫描。
pub fn legacy_tool_names(canonical_name: &str) -> Vec<&'static str> {
    match canonical_name {
        "Agent" => vec!["Task"],
        "TaskStop" => vec!["KillShell"],
        "TaskOutput" => vec!["AgentOutputTool", "BashOutputTool"],
        "Brief" => vec!["Brief"],
        _ => Vec::new(),
    }
}

/// 转义规则内容。
///
/// `content` 是待写回权限规则的原始内容；返回值按 TS 顺序转义反斜杠和括号。
/// 该函数只做字符串转换，不判断规则是否危险。
pub fn escape_rule_content(content: &str) -> String {
    content
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

/// 反转义规则内容。
///
/// `content` 是从 `Tool(content)` 中取出的原始片段；返回值还原 `\(`、`\)` 和 `\\`。
/// 反转义顺序对齐 TS，先处理括号，再处理反斜杠。
pub fn unescape_rule_content(content: &str) -> String {
    content
        .replace("\\(", "(")
        .replace("\\)", ")")
        .replace("\\\\", "\\")
}

/// 将权限规则字符串解析为结构化规则值。
///
/// `rule_string` 是旧配置中的规则文本。
/// 返回值对齐 TS 行为：格式错误、缺失工具名、空内容、单独 `*` 内容都退化为工具级规则。
pub fn permission_rule_value_from_string(rule_string: &str) -> PermissionRuleValue {
    let Some(open_index) = find_first_unescaped_char(rule_string, '(') else {
        return PermissionRuleValue::tool(rule_string);
    };
    let Some(close_index) = find_last_unescaped_char(rule_string, ')') else {
        return PermissionRuleValue::tool(rule_string);
    };
    if close_index <= open_index || close_index != rule_string.len().saturating_sub(1) {
        return PermissionRuleValue::tool(rule_string);
    }

    let tool_name = &rule_string[..open_index];
    let raw_content = &rule_string[open_index + 1..close_index];
    if tool_name.is_empty() || raw_content.is_empty() || raw_content == "*" {
        return PermissionRuleValue::tool(if tool_name.is_empty() {
            rule_string
        } else {
            tool_name
        });
    }

    PermissionRuleValue::tool_content(tool_name, unescape_rule_content(raw_content))
}

/// 将结构化规则值转回旧字符串形态。
///
/// `rule_value` 是结构化规则；返回值使用旧配置格式，内容部分会转义括号。
pub fn permission_rule_value_to_string(rule_value: &PermissionRuleValue) -> String {
    match &rule_value.rule_content {
        Some(content) if !content.is_empty() => {
            format!("{}({})", rule_value.tool_name, escape_rule_content(content))
        }
        _ => rule_value.tool_name.clone(),
    }
}

/// 查找第一个未转义字符。
///
/// `source` 是待查找字符串；`target` 是目标字符。
/// 返回值是字节索引；仅用于 ASCII 分隔符 `(` 和 `)`，不会切分非 ASCII 内容。
fn find_first_unescaped_char(source: &str, target: char) -> Option<usize> {
    source
        .char_indices()
        .find(|(index, ch)| *ch == target && !is_escaped(source, *index))
        .map(|(index, _)| index)
}

/// 查找最后一个未转义字符。
///
/// `source` 是待查找字符串；`target` 是目标字符。
/// 返回值是字节索引；仅用于 ASCII 分隔符 `(` 和 `)`。
fn find_last_unescaped_char(source: &str, target: char) -> Option<usize> {
    source
        .char_indices()
        .rev()
        .find(|(index, ch)| *ch == target && !is_escaped(source, *index))
        .map(|(index, _)| index)
}

/// 判断指定字节位置的字符是否被反斜杠转义。
///
/// `source` 是完整字符串；`byte_index` 必须位于 ASCII 分隔符位置。
/// 奇数个连续反斜杠表示被转义，偶数个表示反斜杠自身抵消。
fn is_escaped(source: &str, byte_index: usize) -> bool {
    let bytes = source.as_bytes();
    let mut count = 0usize;
    let mut index = byte_index;
    while index > 0 {
        index -= 1;
        if bytes[index] == b'\\' {
            count += 1;
        } else {
            break;
        }
    }
    count % 2 == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验工具级规则解析。
    #[test]
    fn parses_tool_only_rule() {
        assert_eq!(
            permission_rule_value_from_string("Bash"),
            PermissionRuleValue::tool("Bash")
        );
    }

    /// 校验内容级规则解析。
    #[test]
    fn parses_tool_content_rule() {
        assert_eq!(
            permission_rule_value_from_string("Bash(npm install)"),
            PermissionRuleValue::tool_content("Bash", "npm install")
        );
    }

    /// 校验括号转义对齐旧 TS 行为。
    #[test]
    fn parses_escaped_parentheses() {
        let parsed = permission_rule_value_from_string(r#"Bash(python -c "print\(1\)")"#);
        assert_eq!(
            parsed,
            PermissionRuleValue::tool_content("Bash", r#"python -c "print(1)""#)
        );
        assert_eq!(
            permission_rule_value_to_string(&parsed),
            r#"Bash(python -c "print\(1\)")"#
        );
    }

    /// 校验格式错误会退化为工具级规则。
    #[test]
    fn malformed_rules_fall_back_to_tool_name() {
        assert_eq!(
            permission_rule_value_from_string("(foo)"),
            PermissionRuleValue::tool("(foo)")
        );
        assert_eq!(
            permission_rule_value_from_string("Bash(foo)tail"),
            PermissionRuleValue::tool("Bash(foo)tail")
        );
        assert_eq!(
            permission_rule_value_from_string("Bash(*)"),
            PermissionRuleValue::tool("Bash")
        );
    }

    /// 校验旧工具名别名。
    #[test]
    fn normalizes_legacy_tool_names() {
        assert_eq!(permission_rule_value_from_string("Task").tool_name, "Agent");
        assert_eq!(
            permission_rule_value_from_string("KillShell").tool_name,
            "TaskStop"
        );
    }
}
