//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：glob_match.rs
//! 作者：JensenLi
//! 时间：2026/6

//! Shell 规则匹配。
//!
//! 对齐 TS `utils/permissions/shellRuleMatching.ts`，提供通配符、前缀和精确匹配。

/// 解析后的 Shell 权限规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellPermissionRule {
    /// 精确匹配。
    Exact {
        /// 命令。
        command: String,
    },
    /// 前缀匹配（旧版 `:*` 语法）。
    Prefix {
        /// 前缀。
        prefix: String,
    },
    /// 通配符匹配。
    Wildcard {
        /// 模式。
        pattern: String,
    },
}

/// 从旧版 `:*` 语法提取前缀。
///
/// 例如 `"npm:*"` -> `"npm"`。
pub fn extract_prefix(rule: &str) -> Option<&str> {
    rule.strip_suffix(":*").filter(|prefix| !prefix.is_empty())
}

/// 检查模式是否包含未转义的通配符。
///
/// 返回 `true` 如果模式包含未被 `\` 转义的 `*`。
pub fn has_wildcards(pattern: &str) -> bool {
    // 如果以 :* 结尾，是旧版前缀语法，不是通配符
    if pattern.ends_with(":*") {
        return false;
    }

    let chars: Vec<char> = pattern.chars().collect();
    for i in 0..chars.len() {
        if chars[i] == '*' {
            // 计算该星号之前的反斜杠数量
            let mut backslash_count = 0;
            let mut j = i;
            while j > 0 {
                j -= 1;
                if chars[j] == '\\' {
                    backslash_count += 1;
                } else {
                    break;
                }
            }
            // 如果有偶数个反斜杠（包括 0），则星号未转义
            if backslash_count % 2 == 0 {
                return true;
            }
        }
    }
    false
}

/// 将命令与通配符模式匹配。
///
/// 通配符 `*` 匹配任意字符序列。使用 `\*` 匹配字面星号字符。使用 `\\` 匹配字面反斜杠。
///
/// 对齐 TS `matchWildcardPattern()` 逻辑：
/// - 处理 `\*` 和 `\\` 转义序列
/// - 当模式以 ` *` 结尾且只有一个未转义的 `*` 时，尾部空格和参数可选
pub fn match_wildcard_pattern(pattern: &str, command: &str, case_insensitive: bool) -> bool {
    let trimmed_pattern = pattern.trim();

    // 处理转义序列：\* 和 \\
    let mut processed = String::new();
    let chars: Vec<char> = trimmed_pattern.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                '*' => {
                    // \* -> 字面星号占位符
                    processed.push('\x00');
                    processed.push('S');
                    i += 2;
                    continue;
                }
                '\\' => {
                    // \\ -> 字面反斜杠占位符
                    processed.push('\x00');
                    processed.push('B');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        processed.push(chars[i]);
        i += 1;
    }

    // 转义正则表达式特殊字符（除 * 外）
    let mut escaped = String::new();
    for ch in processed.chars() {
        match ch {
            '.' | '+' | '?' | '^' | '$' | '{' | '}' | '(' | ')' | '[' | ']' | '|' | '\'' | '"' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '*' => {
                escaped.push(ch);
            }
            _ => {
                escaped.push(ch);
            }
        }
    }

    // 将未转义的 * 转换为 .* 进行通配符匹配
    let with_wildcards = escaped.replace('*', ".*");

    // 将占位符转换回转义的正则表达式字面量
    let mut regex_pattern = with_wildcards
        .replace("\x00S", "\\*")
        .replace("\x00B", "\\\\");

    // 当模式以 ` *`（空格 + 未转义通配符）结尾且只有一个未转义的 `*` 时，
    // 使尾部空格和参数可选，以便 `git *` 匹配 `git add` 和裸 `git`。
    let unescaped_star_count = processed.chars().filter(|c| *c == '*').count();
    if regex_pattern.ends_with(" .*") && unescaped_star_count == 1 {
        regex_pattern = format!("{}( .*)?", &regex_pattern[..regex_pattern.len() - 3]);
    }

    // 创建匹配整个字符串的正则表达式
    let flags = if case_insensitive { "(?si)" } else { "(?s)" };
    let full_pattern = format!("^{flags}{regex_pattern}$");

    if let Ok(re) = regex::Regex::new(&full_pattern) {
        re.is_match(command)
    } else {
        false
    }
}

/// 解析权限规则字符串为结构化规则对象。
///
/// 对齐 TS `parsePermissionRule()` 逻辑。
pub fn parse_permission_rule(rule: &str) -> ShellPermissionRule {
    // 首先检查旧版 :* 前缀语法
    if let Some(prefix) = extract_prefix(rule) {
        return ShellPermissionRule::Prefix {
            prefix: prefix.to_string(),
        };
    }

    // 检查通配符语法
    if has_wildcards(rule) {
        return ShellPermissionRule::Wildcard {
            pattern: rule.to_string(),
        };
    }

    // 否则是精确匹配
    ShellPermissionRule::Exact {
        command: rule.to_string(),
    }
}

/// 匹配命令与规则。
///
/// 对齐 TS 规则匹配逻辑。
pub fn match_command(command: &str, rule: &ShellPermissionRule) -> bool {
    match_command_with_case(command, rule, false)
}

/// 按指定大小写策略匹配命令与规则。
///
/// PowerShell 规则需要大小写不敏感匹配；Bash 保持大小写敏感。
pub fn match_command_with_case(
    command: &str,
    rule: &ShellPermissionRule,
    case_insensitive: bool,
) -> bool {
    match rule {
        ShellPermissionRule::Exact { command: rule_cmd } => {
            if case_insensitive {
                command.eq_ignore_ascii_case(rule_cmd)
            } else {
                command == rule_cmd
            }
        }
        ShellPermissionRule::Prefix { prefix } => {
            if case_insensitive {
                command.eq_ignore_ascii_case(prefix)
                    || command
                        .get(..prefix.len() + 1)
                        .is_some_and(|head| head.eq_ignore_ascii_case(&format!("{prefix} ")))
            } else {
                command == prefix || command.starts_with(&format!("{prefix} "))
            }
        }
        ShellPermissionRule::Wildcard { pattern } => {
            match_wildcard_pattern(pattern, command, case_insensitive)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_prefix() {
        assert_eq!(extract_prefix("npm:*"), Some("npm"));
        assert_eq!(extract_prefix("git push:*"), Some("git push"));
        assert_eq!(extract_prefix(":*"), None);
        assert_eq!(extract_prefix("Bash"), None);
        assert_eq!(extract_prefix("npm"), None);
    }

    #[test]
    fn test_has_wildcards() {
        assert!(!has_wildcards("npm:*")); // 旧版前缀语法
        assert!(has_wildcards("npm *"));
        assert!(has_wildcards("* run *"));
        assert!(!has_wildcards("npm"));
        assert!(!has_wildcards("\\*")); // 转义的星号
    }

    #[test]
    fn test_match_wildcard_pattern_simple() {
        assert!(match_wildcard_pattern("npm *", "npm install", false));
        assert!(match_wildcard_pattern("npm *", "npm run build", false));
        assert!(!match_wildcard_pattern("npm *", "yarn install", false));
    }

    #[test]
    fn test_match_wildcard_pattern_optional_trailing() {
        // `git *` 应该匹配 `git add` 和裸 `git`
        assert!(match_wildcard_pattern("git *", "git add", false));
        assert!(match_wildcard_pattern("git *", "git", false));
        assert!(!match_wildcard_pattern("git *", "gitx", false));
    }

    #[test]
    fn test_match_wildcard_pattern_escaped_star() {
        // \* 匹配字面星号
        assert!(match_wildcard_pattern("npm \\*", "npm *", false));
        assert!(!match_wildcard_pattern("npm \\*", "npm install", false));
    }

    #[test]
    fn test_parse_permission_rule() {
        assert_eq!(
            parse_permission_rule("npm:*"),
            ShellPermissionRule::Prefix {
                prefix: "npm".to_string()
            }
        );
        assert_eq!(
            parse_permission_rule("npm *"),
            ShellPermissionRule::Wildcard {
                pattern: "npm *".to_string()
            }
        );
        assert_eq!(
            parse_permission_rule("npm install"),
            ShellPermissionRule::Exact {
                command: "npm install".to_string()
            }
        );
    }

    #[test]
    fn test_match_command_exact() {
        let rule = ShellPermissionRule::Exact {
            command: "npm install".to_string(),
        };
        assert!(match_command("npm install", &rule));
        assert!(!match_command("npm run", &rule));
    }

    #[test]
    fn test_match_command_prefix() {
        let rule = ShellPermissionRule::Prefix {
            prefix: "npm".to_string(),
        };
        assert!(match_command("npm", &rule));
        assert!(match_command("npm install", &rule));
        assert!(!match_command("npmx", &rule));
    }

    #[test]
    fn test_match_command_wildcard() {
        let rule = ShellPermissionRule::Wildcard {
            pattern: "npm *".to_string(),
        };
        assert!(match_command("npm install", &rule));
        assert!(match_command("npm", &rule));
        assert!(!match_command("yarn install", &rule));
    }

    #[test]
    fn test_match_command_with_case_supports_powershell_rules() {
        let exact = ShellPermissionRule::Exact {
            command: "Write-Output hello".to_string(),
        };
        assert!(match_command_with_case("write-output hello", &exact, true));
        assert!(!match_command_with_case(
            "write-output hello",
            &exact,
            false
        ));

        let prefix = ShellPermissionRule::Prefix {
            prefix: "Get-ChildItem".to_string(),
        };
        assert!(match_command_with_case("get-childitem C:\\", &prefix, true));
        assert!(!match_command_with_case(
            "get-childitem C:\\",
            &prefix,
            false
        ));

        let wildcard = ShellPermissionRule::Wildcard {
            pattern: "Write-Output *".to_string(),
        };
        assert!(match_command_with_case(
            "write-output hello",
            &wildcard,
            true
        ));
        assert!(!match_command_with_case(
            "write-output hello",
            &wildcard,
            false
        ));
    }
}
