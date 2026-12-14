//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：shadowed_rules.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 不可达权限规则检测。
//!
//! 对齐 TS `utils/permissions/shadowedRuleDetection.ts`。
//! 当前检测内容级 allow 规则被同工具的工具级 deny/ask 规则遮蔽。

use crate::updates::{
    PermissionRuleRecord, PermissionRuleSource, ToolPermissionContext, get_allow_rules,
    get_ask_rules, get_deny_rules,
};

/// 遮蔽类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowType {
    /// 被 ask 规则遮蔽。
    Ask,
    /// 被 deny 规则阻断。
    Deny,
}

/// 不可达规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreachableRule {
    /// 被遮蔽的规则。
    pub rule: PermissionRuleRecord,
    /// 原因。
    pub reason: String,
    /// 遮蔽它的规则。
    pub shadowed_by: PermissionRuleRecord,
    /// 遮蔽类型。
    pub shadow_type: ShadowType,
    /// 修复建议。
    pub fix: String,
}

/// 不可达规则检测选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectUnreachableRulesOptions {
    /// Bash sandbox 自动允许是否开启。
    pub sandbox_auto_allow_enabled: bool,
}

/// 检测给定上下文中的不可达 allow 规则。
pub fn detect_unreachable_rules(
    context: &ToolPermissionContext,
    options: DetectUnreachableRulesOptions,
) -> Vec<UnreachableRule> {
    let allow_rules = get_allow_rules(context);
    let ask_rules = get_ask_rules(context);
    let deny_rules = get_deny_rules(context);
    let mut unreachable = Vec::new();

    for allow_rule in allow_rules {
        if let Some(shadowing_rule) = allow_rule_shadowed_by_deny(&allow_rule, &deny_rules) {
            let shadow_source = shadowing_rule.source.display_string();
            unreachable.push(UnreachableRule {
                reason: format!(
                    "Blocked by \"{}\" deny rule (from {shadow_source})",
                    shadowing_rule.rule_value.tool_name
                ),
                fix: generate_fix_suggestion(ShadowType::Deny, shadowing_rule, &allow_rule),
                shadowed_by: shadowing_rule.clone(),
                shadow_type: ShadowType::Deny,
                rule: allow_rule,
            });
            continue;
        }

        if let Some(shadowing_rule) = allow_rule_shadowed_by_ask(&allow_rule, &ask_rules, options) {
            let shadow_source = shadowing_rule.source.display_string();
            unreachable.push(UnreachableRule {
                reason: format!(
                    "Shadowed by \"{}\" ask rule (from {shadow_source})",
                    shadowing_rule.rule_value.tool_name
                ),
                fix: generate_fix_suggestion(ShadowType::Ask, shadowing_rule, &allow_rule),
                shadowed_by: shadowing_rule.clone(),
                shadow_type: ShadowType::Ask,
                rule: allow_rule,
            });
        }
    }

    unreachable
}

/// 判断规则来源是否共享给其他用户。
pub fn is_shared_setting_source(source: PermissionRuleSource) -> bool {
    matches!(
        source,
        PermissionRuleSource::ProjectSettings
            | PermissionRuleSource::PolicySettings
            | PermissionRuleSource::Command
    )
}

fn allow_rule_shadowed_by_ask<'a>(
    allow_rule: &PermissionRuleRecord,
    ask_rules: &'a [PermissionRuleRecord],
    options: DetectUnreachableRulesOptions,
) -> Option<&'a PermissionRuleRecord> {
    let rule_content = allow_rule.rule_value.rule_content.as_ref()?;
    if rule_content.is_empty() {
        return None;
    }

    let shadowing_ask_rule = ask_rules.iter().find(|ask_rule| {
        ask_rule.rule_value.tool_name == allow_rule.rule_value.tool_name
            && ask_rule.rule_value.rule_content.is_none()
    })?;

    if allow_rule.rule_value.tool_name == "Bash"
        && options.sandbox_auto_allow_enabled
        && !is_shared_setting_source(shadowing_ask_rule.source)
    {
        return None;
    }

    Some(shadowing_ask_rule)
}

fn allow_rule_shadowed_by_deny<'a>(
    allow_rule: &PermissionRuleRecord,
    deny_rules: &'a [PermissionRuleRecord],
) -> Option<&'a PermissionRuleRecord> {
    let rule_content = allow_rule.rule_value.rule_content.as_ref()?;
    if rule_content.is_empty() {
        return None;
    }

    deny_rules.iter().find(|deny_rule| {
        deny_rule.rule_value.tool_name == allow_rule.rule_value.tool_name
            && deny_rule.rule_value.rule_content.is_none()
    })
}

fn generate_fix_suggestion(
    shadow_type: ShadowType,
    shadowing_rule: &PermissionRuleRecord,
    shadowed_rule: &PermissionRuleRecord,
) -> String {
    let shadowing_source = shadowing_rule.source.display_string();
    let shadowed_source = shadowed_rule.source.display_string();
    let tool_name = &shadowing_rule.rule_value.tool_name;

    match shadow_type {
        ShadowType::Deny => format!(
            "Remove the \"{tool_name}\" deny rule from {shadowing_source}, or remove the specific allow rule from {shadowed_source}"
        ),
        ShadowType::Ask => format!(
            "Remove the \"{tool_name}\" ask rule from {shadowing_source}, or remove the specific allow rule from {shadowed_source}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::{PermissionRuleSource, ToolPermissionContext};
    use std::collections::HashMap;

    fn context_with(
        allow: Vec<&str>,
        ask: Vec<&str>,
        deny: Vec<&str>,
        source: PermissionRuleSource,
    ) -> ToolPermissionContext {
        let mut context = ToolPermissionContext::default();
        context
            .always_allow_rules
            .insert(source, allow.into_iter().map(ToString::to_string).collect());
        context
            .always_ask_rules
            .insert(source, ask.into_iter().map(ToString::to_string).collect());
        context
            .always_deny_rules
            .insert(source, deny.into_iter().map(ToString::to_string).collect());
        context
    }

    #[test]
    fn detects_allow_rule_shadowed_by_tool_wide_deny() {
        let context = context_with(
            vec!["Bash(npm:*)"],
            vec![],
            vec!["Bash"],
            PermissionRuleSource::Session,
        );
        let result = detect_unreachable_rules(
            &context,
            DetectUnreachableRulesOptions {
                sandbox_auto_allow_enabled: false,
            },
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].shadow_type, ShadowType::Deny);
        assert!(result[0].reason.contains("Blocked by \"Bash\" deny rule"));
    }

    #[test]
    fn detects_allow_rule_shadowed_by_tool_wide_ask() {
        let context = context_with(
            vec!["Bash(npm:*)"],
            vec!["Bash"],
            vec![],
            PermissionRuleSource::ProjectSettings,
        );
        let result = detect_unreachable_rules(
            &context,
            DetectUnreachableRulesOptions {
                sandbox_auto_allow_enabled: false,
            },
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].shadow_type, ShadowType::Ask);
    }

    #[test]
    fn deny_shadowing_wins_over_ask_shadowing() {
        let context = context_with(
            vec!["Bash(npm:*)"],
            vec!["Bash"],
            vec!["Bash"],
            PermissionRuleSource::ProjectSettings,
        );
        let result = detect_unreachable_rules(
            &context,
            DetectUnreachableRulesOptions {
                sandbox_auto_allow_enabled: false,
            },
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].shadow_type, ShadowType::Deny);
    }

    #[test]
    fn sandbox_auto_allow_ignores_personal_bash_ask_shadow() {
        let context = context_with(
            vec!["Bash(npm:*)"],
            vec!["Bash"],
            vec![],
            PermissionRuleSource::UserSettings,
        );
        let result = detect_unreachable_rules(
            &context,
            DetectUnreachableRulesOptions {
                sandbox_auto_allow_enabled: true,
            },
        );
        assert!(result.is_empty());
    }

    #[test]
    fn sandbox_auto_allow_still_warns_for_shared_bash_ask_shadow() {
        let mut context = ToolPermissionContext::default();
        context.always_allow_rules.insert(
            PermissionRuleSource::UserSettings,
            vec!["Bash(npm:*)".to_string()],
        );
        context.always_ask_rules = HashMap::from([(
            PermissionRuleSource::ProjectSettings,
            vec!["Bash".to_string()],
        )]);
        let result = detect_unreachable_rules(
            &context,
            DetectUnreachableRulesOptions {
                sandbox_auto_allow_enabled: true,
            },
        );
        assert_eq!(result.len(), 1);
    }
}
