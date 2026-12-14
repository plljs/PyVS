//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：rule.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限规则。
//!
//! 对齐 TS `utils/permissions/PermissionRule.ts` 和 `shellRuleMatching.ts`。

use crate::decision::PermissionEffect;
use crate::error::PermissionError;
use crate::glob_match;
use poem_i18n::t;

/// 权限操作。
///
/// 操作名用于匹配工具动作，例如 read、write、edit、grep。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOperation {
    /// 操作名称。
    pub name: String,
}

impl PermissionOperation {
    /// 创建权限操作。
    ///
    /// `name` 是操作名；返回值会去除首尾空白。
    /// 当操作名为空时返回规则错误。
    pub fn new(name: impl Into<String>) -> Result<Self, PermissionError> {
        let name = name.into().trim().to_string();
        if name.is_empty() {
            return Err(PermissionError::InvalidRule {
                reason: t("permission.rule.nameEmpty"),
            });
        }
        Ok(Self { name })
    }
}

/// 规则目标。
///
/// 对齐 TS `PermissionRuleValue`，支持多种匹配方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleTarget {
    /// 匹配所有目标。
    Any,
    /// 匹配规范化路径前缀。
    PathPrefix(String),
    /// 匹配 Shell 命令（通配符/前缀/精确）。
    ///
    /// 对齐 TS `shellRuleMatching.ts` 中的 ShellPermissionRule。
    GlobPattern(String),
    /// 匹配工具内容规则。
    ///
    /// 格式：`tool_name` + `content_pattern`，例如 `Bash` + `npm:*`。
    /// 对齐 TS `Bash(npm:*)` 风格的规则。
    ToolContent {
        /// 工具名称。
        tool_name: String,
        /// 内容模式。
        content_pattern: String,
    },
}

/// 权限规则。
///
/// 对齐 TS `PermissionRule`，规则由操作、目标和效果组成。
/// 引擎按顺序匹配，拒绝规则优先。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRule {
    /// 操作名称，`*` 表示全部操作。
    pub operation: String,
    /// 规则目标。
    pub target: RuleTarget,
    /// 命中后的效果。
    pub effect: PermissionEffect,
    /// 人类可读原因。
    pub reason: String,
}

impl PermissionRule {
    /// 创建权限规则。
    ///
    /// `operation` 是操作名或通配符；`target` 是目标；`effect` 是效果。
    /// 当操作名为空时返回错误。
    pub fn new(
        operation: impl Into<String>,
        target: RuleTarget,
        effect: PermissionEffect,
        reason: impl Into<String>,
    ) -> Result<Self, PermissionError> {
        let operation = operation.into().trim().to_string();
        if operation.is_empty() {
            return Err(PermissionError::InvalidRule {
                reason: t("permission.rule.operationEmpty"),
            });
        }
        Ok(Self {
            operation,
            target,
            effect,
            reason: reason.into(),
        })
    }

    /// 判断规则是否匹配请求。
    ///
    /// `operation` 是操作名；`normalized_path` 是可选规范化路径文本。
    /// 返回值只表达匹配结果，不产生副作用。
    pub fn matches(&self, operation: &PermissionOperation, normalized_path: Option<&str>) -> bool {
        let operation_matches = self.operation == "*" || self.operation == operation.name;
        if !operation_matches {
            return false;
        }

        match (&self.target, normalized_path) {
            (RuleTarget::Any, _) => true,
            (RuleTarget::PathPrefix(prefix), Some(path)) => path.starts_with(prefix),
            (RuleTarget::PathPrefix(_), None) => false,
            (RuleTarget::GlobPattern(pattern), Some(path)) => {
                // 使用 glob 匹配
                let rule = glob_match::parse_permission_rule(pattern);
                glob_match::match_command(path, &rule)
            }
            (RuleTarget::GlobPattern(_), None) => false,
            (RuleTarget::ToolContent { .. }, _) => {
                // ToolContent 由 matches_tool_rule 处理
                false
            }
        }
    }
}

/// 判断工具是否匹配规则（工具级别匹配）。
///
/// 对齐 TS `toolMatchesRule()` 逻辑：
/// - 精确工具名称匹配
/// - MCP 服务器级匹配
/// - 通配符匹配
pub fn matches_tool_rule(tool_name: &str, rule: &PermissionRule) -> bool {
    match &rule.target {
        RuleTarget::Any => rule.operation == "*" || rule.operation == tool_name,
        RuleTarget::ToolContent {
            tool_name: rule_tool,
            content_pattern: _,
        } => {
            // 工具名称必须匹配
            rule_tool == tool_name || rule_tool == "*"
        }
        RuleTarget::GlobPattern(_) | RuleTarget::PathPrefix(_) => {
            // 这些目标类型不用于工具级别匹配
            false
        }
    }
}

/// 判断工具内容是否匹配规则。
///
/// 对齐 TS 中 `Bash(npm:*)` 风格的规则匹配。
pub fn matches_tool_content_rule(tool_name: &str, content: &str, rule: &PermissionRule) -> bool {
    match &rule.target {
        RuleTarget::ToolContent {
            tool_name: rule_tool,
            content_pattern,
        } => {
            if rule_tool != tool_name && rule_tool != "*" {
                return false;
            }
            // 使用 glob 匹配内容
            let shell_rule = glob_match::parse_permission_rule(content_pattern);
            glob_match::match_command_with_case(
                content,
                &shell_rule,
                tool_name.eq_ignore_ascii_case("PowerShell"),
            )
        }
        RuleTarget::GlobPattern(pattern) => {
            // 对于 GlobPattern，直接匹配内容
            let shell_rule = glob_match::parse_permission_rule(pattern);
            glob_match::match_command(content, &shell_rule)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_matches_any_target() {
        let rule =
            PermissionRule::new("read", RuleTarget::Any, PermissionEffect::Allow, "允许").unwrap();
        let op = PermissionOperation::new("read").unwrap();
        assert!(rule.matches(&op, None));
        assert!(rule.matches(&op, Some("/any/path")));
    }

    #[test]
    fn rule_matches_path_prefix() {
        let rule = PermissionRule::new(
            "read",
            RuleTarget::PathPrefix("/workspace".to_string()),
            PermissionEffect::Allow,
            "允许",
        )
        .unwrap();
        let op = PermissionOperation::new("read").unwrap();
        assert!(rule.matches(&op, Some("/workspace/src")));
        assert!(!rule.matches(&op, Some("/other/path")));
    }

    #[test]
    fn rule_matches_glob_pattern() {
        let rule = PermissionRule::new(
            "bash",
            RuleTarget::GlobPattern("npm *".to_string()),
            PermissionEffect::Allow,
            "允许",
        )
        .unwrap();
        let op = PermissionOperation::new("bash").unwrap();
        assert!(rule.matches(&op, Some("npm install")));
        assert!(!rule.matches(&op, Some("yarn install")));
    }

    #[test]
    fn tool_content_rule_matching() {
        let rule = PermissionRule::new(
            "*",
            RuleTarget::ToolContent {
                tool_name: "Bash".to_string(),
                content_pattern: "npm:*".to_string(),
            },
            PermissionEffect::Allow,
            "允许 npm",
        )
        .unwrap();

        assert!(matches_tool_rule("Bash", &rule));
        assert!(!matches_tool_rule("Read", &rule));
        assert!(matches_tool_content_rule("Bash", "npm install", &rule));
        assert!(!matches_tool_content_rule("Bash", "yarn install", &rule));
    }

    #[test]
    fn powershell_tool_content_rules_are_case_insensitive() {
        let prefix_rule = PermissionRule::new(
            "*",
            RuleTarget::ToolContent {
                tool_name: "PowerShell".to_string(),
                content_pattern: "Get-ChildItem:*".to_string(),
            },
            PermissionEffect::Allow,
            "允许 PowerShell ls",
        )
        .unwrap();
        assert!(matches_tool_content_rule(
            "PowerShell",
            "get-childitem C:\\",
            &prefix_rule
        ));

        let wildcard_rule = PermissionRule::new(
            "*",
            RuleTarget::ToolContent {
                tool_name: "PowerShell".to_string(),
                content_pattern: "Write-Output *".to_string(),
            },
            PermissionEffect::Allow,
            "允许 PowerShell 输出",
        )
        .unwrap();
        assert!(matches_tool_content_rule(
            "PowerShell",
            "write-output hello",
            &wildcard_rule
        ));
        assert!(!matches_tool_content_rule(
            "PowerShell",
            "echo Write-Output hello",
            &wildcard_rule
        ));
    }

    #[test]
    fn bash_tool_content_rules_remain_case_sensitive() {
        let rule = PermissionRule::new(
            "*",
            RuleTarget::ToolContent {
                tool_name: "Bash".to_string(),
                content_pattern: "npm:*".to_string(),
            },
            PermissionEffect::Allow,
            "允许 npm",
        )
        .unwrap();
        assert!(matches_tool_content_rule("Bash", "npm install", &rule));
        assert!(!matches_tool_content_rule("Bash", "NPM install", &rule));
    }

    #[test]
    fn rule_operation_wildcard() {
        let rule =
            PermissionRule::new("*", RuleTarget::Any, PermissionEffect::Allow, "允许").unwrap();
        let op = PermissionOperation::new("anything").unwrap();
        assert!(rule.matches(&op, None));
    }
}
