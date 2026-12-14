//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：config.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限配置加载。
//!
//! 从 JSON 配置加载权限规则，支持通配符工具名和路径模式。

use crate::decision::PermissionEffect;
use crate::error::PermissionError;
use crate::rule::{PermissionRule, RuleTarget};
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};

/// 权限规则来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleSource {
    /// 用户配置。
    User,
    /// 项目配置。
    Project,
    /// 托管配置。
    Managed,
    /// 默认配置。
    Default,
}

/// 配置中的权限规则条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigRuleEntry {
    /// 工具名模式，支持 * 通配。
    pub tool_pattern: String,
    /// 可选的路径模式。
    pub path_pattern: Option<String>,
    /// 权限效果。
    pub effect: String,
    /// 规则来源。
    pub source: RuleSource,
    /// 可选的原因说明。
    pub reason: Option<String>,
}

/// 权限配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionConfig {
    /// 规则列表。
    pub rules: Vec<ConfigRuleEntry>,
    /// 默认效果。
    pub default_effect: Option<String>,
}

impl PermissionConfig {
    /// 从 JSON 文本解析配置。
    ///
    /// `json` 是 JSON 文本；返回值是解析后的配置。
    pub fn from_json(json: &str) -> Result<Self, PermissionError> {
        serde_json::from_str(json).map_err(|error| PermissionError::InvalidRule {
            reason: t_with_params(
                "permission.config.parseFailed",
                &[("error", &error.to_string())],
            ),
        })
    }

    /// 转换为权限规则列表。
    ///
    /// 返回值是规则列表和默认效果。
    pub fn to_rules(&self) -> Result<(Vec<PermissionRule>, PermissionEffect), PermissionError> {
        let mut rules = Vec::new();
        for entry in &self.rules {
            let effect = parse_effect(&entry.effect)?;
            let target = if let Some(ref path) = entry.path_pattern {
                RuleTarget::PathPrefix(path.clone())
            } else {
                RuleTarget::Any
            };
            let reason = entry.reason.clone().unwrap_or_else(|| {
                t_with_params(
                    "permission.config.ruleFrom",
                    &[("tool", &entry.tool_pattern)],
                )
            });
            let rule = PermissionRule::new(&entry.tool_pattern, target, effect, reason)?;
            rules.push(rule);
        }
        let default_effect = match &self.default_effect {
            Some(effect_str) => parse_effect(effect_str)?,
            None => PermissionEffect::Ask,
        };
        Ok((rules, default_effect))
    }
}

/// 解析效果字符串。
fn parse_effect(effect: &str) -> Result<PermissionEffect, PermissionError> {
    match effect.to_lowercase().as_str() {
        "allow" => Ok(PermissionEffect::Allow),
        "deny" => Ok(PermissionEffect::Deny),
        "ask" => Ok(PermissionEffect::Ask),
        _ => Err(PermissionError::InvalidRule {
            reason: t_with_params("permission.config.unknownEffect", &[("effect", effect)]),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 JSON 配置解析。
    #[test]
    fn config_from_json() {
        let json = r#"{
            "rules": [
                {
                    "tool_pattern": "Read",
                    "effect": "allow",
                    "source": "default",
                    "reason": "允许读取"
                },
                {
                    "tool_pattern": "Bash",
                    "path_pattern": "/workspace",
                    "effect": "ask",
                    "source": "user"
                }
            ],
            "default_effect": "ask"
        }"#;
        let config = PermissionConfig::from_json(json).unwrap();
        assert_eq!(config.rules.len(), 2);
        assert_eq!(config.rules[0].tool_pattern, "Read");
        assert_eq!(config.rules[0].effect, "allow");
        assert_eq!(config.rules[1].path_pattern, Some("/workspace".to_string()));
    }

    /// 校验配置转换为规则。
    #[test]
    fn config_to_rules() {
        let json = r#"{
            "rules": [
                {"tool_pattern": "*", "effect": "allow", "source": "default"}
            ],
            "default_effect": "deny"
        }"#;
        let config = PermissionConfig::from_json(json).unwrap();
        let (rules, default) = config.to_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(default, PermissionEffect::Deny);
    }

    /// 校验无效效果被拒绝。
    #[test]
    fn config_invalid_effect() {
        let json = r#"{
            "rules": [
                {"tool_pattern": "Read", "effect": "invalid", "source": "default"}
            ]
        }"#;
        let config = PermissionConfig::from_json(json).unwrap();
        assert!(config.to_rules().is_err());
    }

    /// 校验无效 JSON 被拒绝。
    #[test]
    fn config_invalid_json() {
        assert!(PermissionConfig::from_json("not json").is_err());
    }

    /// 校验默认效果。
    #[test]
    fn config_default_effect() {
        let json = r#"{"rules": []}"#;
        let config = PermissionConfig::from_json(json).unwrap();
        let (_, default) = config.to_rules().unwrap();
        assert_eq!(default, PermissionEffect::Ask);
    }
}
