//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：policy.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::decision::{PermissionDecision, PermissionEffect};
use crate::rule::{PermissionOperation, PermissionRule};
use poem_i18n::t;
use std::collections::HashMap;

/// 权限策略。
///
/// 策略保存规则集合、默认效果和会话级权限缓存。
/// 规则顺序保留旧版配置可预期行为；缓存用于避免重复询问用户。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPolicy {
    /// 规则列表（按优先级排序）。
    pub rules: Vec<PermissionRule>,
    /// 没有规则命中时的默认效果。
    pub default_effect: PermissionEffect,
    /// 会话级权限缓存（已确认的权限）。
    ///
    /// 键是缓存键（格式为 `operation:target`），值是已确认的决策。
    /// 缓存命中时直接返回，不再评估规则。
    session_cache: HashMap<String, PermissionDecision>,
}

impl PermissionPolicy {
    /// 创建空策略。
    ///
    /// `default_effect` 是默认效果；返回值没有任何规则和空缓存。
    pub fn new(default_effect: PermissionEffect) -> Self {
        Self {
            rules: Vec::new(),
            default_effect,
            session_cache: HashMap::new(),
        }
    }

    /// 向策略追加规则。
    ///
    /// `rule` 是待追加规则；返回值是更新后的策略，便于链式构造。
    pub fn with_rule(mut self, rule: PermissionRule) -> Self {
        self.rules.push(rule);
        self
    }

    /// 评估权限请求。
    ///
    /// `operation` 是操作名；`normalized_path` 是可选规范化路径。
    /// 返回值是权限决策。
    ///
    /// 决策顺序：
    /// 1) 会话缓存命中时直接返回
    /// 2) 显式规则匹配（deny 优先）
    /// 3) 默认效果
    pub fn evaluate(
        &self,
        operation: &PermissionOperation,
        normalized_path: Option<&str>,
    ) -> PermissionDecision {
        // 1. 收集匹配的规则。deny 必须先于缓存检查，否则已缓存的 allow 会绕过后加入的 deny。
        let mut first_ask = None;
        let mut first_allow = None;
        for rule in &self.rules {
            if !rule.matches(operation, normalized_path) {
                continue;
            }
            match rule.effect {
                PermissionEffect::Deny => {
                    return PermissionDecision::deny(rule.reason.clone());
                }
                PermissionEffect::Ask => {
                    first_ask.get_or_insert_with(|| rule.reason.clone());
                }
                PermissionEffect::Allow => {
                    first_allow.get_or_insert_with(|| rule.reason.clone());
                }
            }
        }

        // 2. 会话缓存（仅在没有 deny 规则时生效）
        let cache_key = build_cache_key(operation, normalized_path);
        if let Some(cached) = self.session_cache.get(&cache_key) {
            return cached.clone();
        }

        // 3. 优先级 ask > allow，与规则插入顺序无关；无匹配时使用默认效果
        if let Some(reason) = first_ask {
            return PermissionDecision::ask(reason);
        }
        if let Some(reason) = first_allow {
            return PermissionDecision::allow(reason);
        }
        match self.default_effect {
            PermissionEffect::Allow => {
                PermissionDecision::allow(t("permission.policy.defaultAllow"))
            }
            PermissionEffect::Deny => PermissionDecision::deny(t("permission.policy.defaultDeny")),
            PermissionEffect::Ask => PermissionDecision::ask(t("permission.policy.defaultAsk")),
        }
    }

    /// 缓存权限决策。
    ///
    /// `operation` 是操作名；`normalized_path` 是可选规范化路径；`decision` 是已确认的决策。
    /// 后续相同操作和路径的请求将直接返回缓存决策。
    pub fn remember(
        &mut self,
        operation: &PermissionOperation,
        normalized_path: Option<&str>,
        decision: PermissionDecision,
    ) {
        let cache_key = build_cache_key(operation, normalized_path);
        self.session_cache.insert(cache_key, decision);
    }

    /// 清除指定操作和路径的缓存。
    ///
    /// `operation` 是操作名；`normalized_path` 是可选规范化路径。
    pub fn forget(&mut self, operation: &PermissionOperation, normalized_path: Option<&str>) {
        let cache_key = build_cache_key(operation, normalized_path);
        self.session_cache.remove(&cache_key);
    }

    /// 清除所有缓存。
    pub fn clear_cache(&mut self) {
        self.session_cache.clear();
    }

    /// 返回缓存条目数量。
    pub fn cache_size(&self) -> usize {
        self.session_cache.len()
    }
}

/// 构建缓存键。
///
/// `operation` 是操作名；`normalized_path` 是可选路径。
/// 返回值格式为 `operation:path` 或 `operation:*`。
fn build_cache_key(operation: &PermissionOperation, normalized_path: Option<&str>) -> String {
    match normalized_path {
        Some(path) => format!("{}:{}", operation.name, path),
        None => format!("{}:*", operation.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::PermissionEffect;
    use crate::rule::{PermissionRule, RuleTarget};

    /// 校验无规则时返回默认效果。
    #[test]
    fn evaluate_returns_default_when_no_rules() {
        let policy = PermissionPolicy::new(PermissionEffect::Ask);
        let op = PermissionOperation::new("read").unwrap();
        let decision = policy.evaluate(&op, None);
        assert_eq!(decision.effect, PermissionEffect::Ask);
    }

    /// 校验 allow 规则匹配。
    #[test]
    fn evaluate_matches_allow_rule() {
        let policy = PermissionPolicy::new(PermissionEffect::Ask).with_rule(
            PermissionRule::new("read", RuleTarget::Any, PermissionEffect::Allow, "允许读取")
                .unwrap(),
        );
        let op = PermissionOperation::new("read").unwrap();
        let decision = policy.evaluate(&op, None);
        assert_eq!(decision.effect, PermissionEffect::Allow);
        assert!(decision.reason.contains("允许读取"));
    }

    /// 校验 deny 规则匹配。
    #[test]
    fn evaluate_matches_deny_rule() {
        let policy = PermissionPolicy::new(PermissionEffect::Allow).with_rule(
            PermissionRule::new(
                "delete",
                RuleTarget::Any,
                PermissionEffect::Deny,
                "禁止删除",
            )
            .unwrap(),
        );
        let op = PermissionOperation::new("delete").unwrap();
        let decision = policy.evaluate(&op, None);
        assert_eq!(decision.effect, PermissionEffect::Deny);
    }

    /// 校验 ask 规则匹配。
    #[test]
    fn evaluate_matches_ask_rule() {
        let policy = PermissionPolicy::new(PermissionEffect::Allow).with_rule(
            PermissionRule::new("write", RuleTarget::Any, PermissionEffect::Ask, "需要确认")
                .unwrap(),
        );
        let op = PermissionOperation::new("write").unwrap();
        let decision = policy.evaluate(&op, None);
        assert_eq!(decision.effect, PermissionEffect::Ask);
    }

    /// 校验 deny 规则优先于 allow 规则。
    #[test]
    fn evaluate_deny_takes_priority_over_allow() {
        let policy = PermissionPolicy::new(PermissionEffect::Ask)
            .with_rule(
                PermissionRule::new("read", RuleTarget::Any, PermissionEffect::Allow, "允许")
                    .unwrap(),
            )
            .with_rule(
                PermissionRule::new("read", RuleTarget::Any, PermissionEffect::Deny, "拒绝")
                    .unwrap(),
            );
        let op = PermissionOperation::new("read").unwrap();
        let decision = policy.evaluate(&op, None);
        assert_eq!(decision.effect, PermissionEffect::Deny);
    }

    /// 校验通配符操作匹配。
    #[test]
    fn evaluate_wildcard_operation_matches() {
        let policy = PermissionPolicy::new(PermissionEffect::Deny).with_rule(
            PermissionRule::new("*", RuleTarget::Any, PermissionEffect::Allow, "全部允许").unwrap(),
        );
        let op = PermissionOperation::new("anything").unwrap();
        let decision = policy.evaluate(&op, None);
        assert_eq!(decision.effect, PermissionEffect::Allow);
    }

    /// 校验路径前缀规则匹配。
    #[test]
    fn evaluate_path_prefix_rule_matches() {
        let policy = PermissionPolicy::new(PermissionEffect::Deny).with_rule(
            PermissionRule::new(
                "read",
                RuleTarget::PathPrefix("/workspace".to_string()),
                PermissionEffect::Allow,
                "允许工作区",
            )
            .unwrap(),
        );
        let op = PermissionOperation::new("read").unwrap();
        assert_eq!(
            policy.evaluate(&op, Some("/workspace/src/main.rs")).effect,
            PermissionEffect::Allow
        );
        assert_eq!(
            policy.evaluate(&op, Some("/other/path")).effect,
            PermissionEffect::Deny
        );
    }

    /// 校验缓存命中。
    #[test]
    fn evaluate_returns_cached_decision() {
        let mut policy = PermissionPolicy::new(PermissionEffect::Ask);
        let op = PermissionOperation::new("write").unwrap();
        policy.remember(&op, Some("/file.txt"), PermissionDecision::allow("已确认"));
        let decision = policy.evaluate(&op, Some("/file.txt"));
        assert_eq!(decision.effect, PermissionEffect::Allow);
        assert!(decision.reason.contains("已确认"));
    }

    /// 校验缓存不影响不同路径的评估。
    #[test]
    fn evaluate_cache_does_not_affect_different_path() {
        let mut policy = PermissionPolicy::new(PermissionEffect::Ask);
        let op = PermissionOperation::new("write").unwrap();
        policy.remember(&op, Some("/file1.txt"), PermissionDecision::allow("已确认"));
        let decision = policy.evaluate(&op, Some("/file2.txt"));
        assert_eq!(decision.effect, PermissionEffect::Ask);
    }

    /// 校验 ask 优先于 allow，与规则插入顺序无关。
    #[test]
    fn evaluate_ask_takes_priority_over_allow_regardless_of_order() {
        let policy = PermissionPolicy::new(PermissionEffect::Deny)
            .with_rule(
                PermissionRule::new("write", RuleTarget::Any, PermissionEffect::Allow, "允许")
                    .unwrap(),
            )
            .with_rule(
                PermissionRule::new("write", RuleTarget::Any, PermissionEffect::Ask, "询问")
                    .unwrap(),
            );
        let op = PermissionOperation::new("write").unwrap();
        assert_eq!(policy.evaluate(&op, None).effect, PermissionEffect::Ask);
    }

    /// 校验后加入的 deny 规则优先于已缓存的 allow 决策。
    #[test]
    fn evaluate_deny_rule_beats_cached_allow() {
        let mut policy = PermissionPolicy::new(PermissionEffect::Ask);
        let op = PermissionOperation::new("write").unwrap();
        policy.remember(&op, Some("/file.txt"), PermissionDecision::allow("已确认"));
        policy = policy.with_rule(
            PermissionRule::new("write", RuleTarget::Any, PermissionEffect::Deny, "拒绝").unwrap(),
        );
        assert_eq!(
            policy.evaluate(&op, Some("/file.txt")).effect,
            PermissionEffect::Deny
        );
    }

    /// 校验 forget 清除缓存。
    #[test]
    fn forget_clears_specific_cache() {
        let mut policy = PermissionPolicy::new(PermissionEffect::Ask);
        let op = PermissionOperation::new("write").unwrap();
        policy.remember(&op, Some("/file.txt"), PermissionDecision::allow("已确认"));
        assert_eq!(policy.cache_size(), 1);
        policy.forget(&op, Some("/file.txt"));
        assert_eq!(policy.cache_size(), 0);
        let decision = policy.evaluate(&op, Some("/file.txt"));
        assert_eq!(decision.effect, PermissionEffect::Ask);
    }

    /// 校验 clear_cache 清除所有缓存。
    #[test]
    fn clear_cache_removes_all() {
        let mut policy = PermissionPolicy::new(PermissionEffect::Ask);
        let op1 = PermissionOperation::new("read").unwrap();
        let op2 = PermissionOperation::new("write").unwrap();
        policy.remember(&op1, None, PermissionDecision::allow("a"));
        policy.remember(&op2, None, PermissionDecision::deny("b"));
        assert_eq!(policy.cache_size(), 2);
        policy.clear_cache();
        assert_eq!(policy.cache_size(), 0);
    }

    /// 校验缓存键格式正确区分有路径和无路径。
    #[test]
    fn cache_key_distinguishes_path_and_no_path() {
        let mut policy = PermissionPolicy::new(PermissionEffect::Ask);
        let op = PermissionOperation::new("read").unwrap();
        policy.remember(&op, None, PermissionDecision::allow("无路径"));
        policy.remember(&op, Some("/file"), PermissionDecision::allow("有路径"));
        assert_eq!(policy.cache_size(), 2);
        assert_eq!(policy.evaluate(&op, None).effect, PermissionEffect::Allow);
        assert_eq!(
            policy.evaluate(&op, Some("/file")).effect,
            PermissionEffect::Allow
        );
        assert_eq!(
            policy.evaluate(&op, Some("/other")).effect,
            PermissionEffect::Ask
        );
    }
}
