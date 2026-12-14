//! 权限工具函数。
//!
//! 本模块对齐 TS `utils/permissions.ts`，提供权限操作工具。

use serde::{Deserialize, Serialize};

/// 权限行为。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionBehavior {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 询问。
    Ask,
}

/// 权限规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRule {
    /// 工具模式。
    pub tool_pattern: String,
    /// 内容模式。
    pub content_pattern: Option<String>,
    /// 权限行为。
    pub behavior: PermissionBehavior,
}

/// 权限配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionConfig {
    /// 规则列表。
    pub rules: Vec<PermissionRule>,
    /// 默认行为。
    pub default_behavior: PermissionBehavior,
}

impl Default for PermissionConfig {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            default_behavior: PermissionBehavior::Ask,
        }
    }
}

/// 检查权限。
pub fn check_permission(
    config: &PermissionConfig,
    tool_name: &str,
    _content: &str,
) -> PermissionBehavior {
    for rule in &config.rules {
        if matches_pattern(&rule.tool_pattern, tool_name) {
            return rule.behavior.clone();
        }
    }
    config.default_behavior.clone()
}

/// 判断是否匹配模式。
pub fn matches_pattern(pattern: &str, value: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return value.starts_with(prefix);
    }
    if let Some(suffix) = pattern.strip_prefix('*') {
        return value.ends_with(suffix);
    }
    pattern == value
}

/// 添加规则。
pub fn add_rule(config: &mut PermissionConfig, rule: PermissionRule) {
    config.rules.push(rule);
}

/// 删除规则。
pub fn remove_rule(config: &mut PermissionConfig, tool_pattern: &str) {
    config.rules.retain(|r| r.tool_pattern != tool_pattern);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_matches_pattern() {
        assert!(matches_pattern("*", "anything"));
        assert!(matches_pattern("Read", "Read"));
        assert!(matches_pattern("Read*", "ReadFile"));
        assert!(!matches_pattern("Read", "Write"));
    }

    #[test]
    fn test_check_permission() {
        let config = PermissionConfig {
            rules: vec![PermissionRule {
                tool_pattern: "Read".to_string(),
                content_pattern: None,
                behavior: PermissionBehavior::Allow,
            }],
            default_behavior: PermissionBehavior::Ask,
        };
        assert_eq!(
            check_permission(&config, "Read", ""),
            PermissionBehavior::Allow
        );
        assert_eq!(
            check_permission(&config, "Write", ""),
            PermissionBehavior::Ask
        );
    }
}
