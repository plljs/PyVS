//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：engine.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限引擎。
//!
//! 对齐 TS `utils/permissions/permissions.ts` 中的完整权限检查流程。

use crate::auto_mode::{AutoModeClassifier, SafetyLevel};
use crate::decision::PermissionDecision;
use crate::denial_tracking::DenialTrackingState;
use crate::error::PermissionError;
use crate::path_guard::PathGuard;
use crate::policy::PermissionPolicy;
use crate::rule::PermissionOperation;
use poem_i18n::{t, t_with_params};

/// 权限评估结果。
///
/// 结果包含最终决策和规范化路径，便于工具层执行前复核。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionEvaluation {
    /// 权限决策。
    pub decision: PermissionDecision,
    /// 规范化路径文本。
    pub normalized_path: Option<String>,
}

/// 权限引擎。
///
/// 引擎组合路径守卫和权限策略，提供统一 allow、deny、ask 决策。
/// 对齐 TS `hasPermissionsToUseToolInner()` 的完整流程。
#[derive(Debug, Clone)]
pub struct PermissionEngine {
    /// 权限策略。
    policy: PermissionPolicy,
    /// 路径守卫。
    guard: PathGuard,
}

impl PermissionEngine {
    /// 创建权限引擎。
    pub fn new(policy: PermissionPolicy, guard: PathGuard) -> Self {
        Self { policy, guard }
    }

    /// 判断操作是否属于写/删类变体操作。
    ///
    /// 写/删类操作会改变文件系统内容，必须使用符号链接安全的
    /// `PathGuard::guard_resolve()` 以避免通过符号链接绕过根目录限制。
    fn is_mutating_operation(operation: &PermissionOperation) -> bool {
        let name = operation.name.as_str();
        matches!(
            name,
            "write"
                | "Write"
                | "edit"
                | "Edit"
                | "delete"
                | "Delete"
                | "remove"
                | "Remove"
                | "rename"
                | "Rename"
                | "move"
                | "Move"
                | "cp"
                | "Cp"
                | "mkdir"
                | "Mkdir"
                | "chmod"
                | "Chmod"
                | "chown"
                | "Chown"
                | "touch"
                | "Touch"
                | "truncate"
                | "Truncate"
                | "rmdir"
                | "Rmdir"
                | "rm"
                | "Rm"
                | "append"
                | "Append"
                | "replace"
                | "Replace"
        )
    }

    /// 评估带路径的操作权限。
    ///
    /// 对变体操作（写/删类）额外使用 `PathGuard::guard_resolve()`
    /// 以通过符号链接安全性校验，防止 symlink 绕过根目录限制。
    pub fn evaluate_path(
        &self,
        operation: PermissionOperation,
        path: impl AsRef<std::path::Path>,
    ) -> Result<PermissionEvaluation, PermissionError> {
        let p = path.as_ref();
        let normalized = if Self::is_mutating_operation(&operation) {
            let resolved = self.guard.guard_resolve(p)?;
            resolved.normalized.to_string_lossy().replace('\\', "/")
        } else {
            let guarded = self.guard.guard(p)?;
            guarded.normalized.to_string_lossy().replace('\\', "/")
        };
        Ok(PermissionEvaluation {
            decision: self.policy.evaluate(&operation, Some(&normalized)),
            normalized_path: Some(normalized),
        })
    }

    /// 评估不带路径的操作权限。
    pub fn evaluate_operation(&self, operation: PermissionOperation) -> PermissionEvaluation {
        PermissionEvaluation {
            decision: self.policy.evaluate(&operation, None),
            normalized_path: None,
        }
    }

    /// 返回路径守卫。
    pub fn guard(&self) -> &PathGuard {
        &self.guard
    }

    /// 返回权限策略。
    pub fn policy(&self) -> &PermissionPolicy {
        &self.policy
    }

    /// 返回可变权限策略（用于缓存操作）。
    pub fn policy_mut(&mut self) -> &mut PermissionPolicy {
        &mut self.policy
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
        self.policy.remember(operation, normalized_path, decision);
    }

    /// 清除指定操作和路径的缓存。
    pub fn forget(&mut self, operation: &PermissionOperation, normalized_path: Option<&str>) {
        self.policy.forget(operation, normalized_path);
    }

    /// 清除所有缓存。
    pub fn clear_cache(&mut self) {
        self.policy.clear_cache();
    }

    /// 评估自动模式权限。
    ///
    /// 对齐 TS auto mode 分类器逻辑：
    /// - 使用 AutoModeClassifier 分类工具
    /// - 结合 DenialTrackingState 判断是否回退到提示
    pub fn evaluate_auto_mode(
        &self,
        tool_name: &str,
        denial_state: Option<&DenialTrackingState>,
    ) -> PermissionDecision {
        let level = AutoModeClassifier::classify(tool_name);

        // 检查是否应该回退到提示
        if let Some(state) = denial_state
            && crate::denial_tracking::should_fallback_to_prompting(state)
        {
            return PermissionDecision::ask(t_with_params(
                "permission.engine.fallbackToPrompting",
                &[
                    ("consecutive", &state.consecutive_denials.to_string()),
                    ("total", &state.total_denials.to_string()),
                ],
            ));
        }

        match level {
            SafetyLevel::Safe => PermissionDecision::allow(t("permission.engine.autoSafe")),
            SafetyLevel::LowRisk => PermissionDecision::allow(t("permission.engine.autoLowRisk")),
            SafetyLevel::MediumRisk => {
                PermissionDecision::ask(t("permission.engine.autoMediumRisk"))
            }
            SafetyLevel::HighRisk => PermissionDecision::deny(t("permission.engine.autoHighRisk")),
        }
    }

    /// 带钩子结果的权限评估。
    ///
    /// 对齐 TS PreToolUse 钩子集成：
    /// - 如果任何钩子阻止，则返回 Deny
    /// - 否则继续正常规则评估
    pub fn evaluate_with_hooks(
        &self,
        operation: &PermissionOperation,
        path: Option<&str>,
        hook_blocked: bool,
        hook_message: Option<&str>,
    ) -> PermissionDecision {
        // 钩子阻止优先
        if hook_blocked {
            let default_hook_msg = t("permission.engine.hookBlocked");
            return PermissionDecision::deny(hook_message.unwrap_or(&default_hook_msg).to_string());
        }

        // 正常规则评估（使用 policy.evaluate 以利用 session cache）
        self.policy.evaluate(operation, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PathGuard, PermissionEffect, PermissionOperation, PermissionPolicy, PermissionRule,
        RuleTarget,
    };
    use std::path::PathBuf;

    /// 校验拒绝规则优先。
    #[test]
    fn deny_rule_wins() {
        let policy = PermissionPolicy::new(PermissionEffect::Ask)
            .with_rule(
                PermissionRule::new("read", RuleTarget::Any, PermissionEffect::Allow, "允许读取")
                    .unwrap(),
            )
            .with_rule(
                PermissionRule::new("read", RuleTarget::Any, PermissionEffect::Deny, "拒绝读取")
                    .unwrap(),
            );
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        let engine = PermissionEngine::new(policy, guard);
        let result = engine
            .evaluate_path(
                PermissionOperation::new("read").unwrap(),
                "/workspace/a.txt",
            )
            .unwrap();
        assert_eq!(result.decision.effect, PermissionEffect::Deny);
    }

    /// 校验默认询问语义。
    #[test]
    fn default_ask_is_used() {
        let policy = PermissionPolicy::new(PermissionEffect::Ask);
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        let engine = PermissionEngine::new(policy, guard);
        let result = engine.evaluate_operation(PermissionOperation::new("shell").unwrap());
        assert_eq!(result.decision.effect, PermissionEffect::Ask);
    }

    #[test]
    fn auto_mode_safe_tool() {
        let policy = PermissionPolicy::new(PermissionEffect::Ask);
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        let engine = PermissionEngine::new(policy, guard);
        let decision = engine.evaluate_auto_mode("Read", None);
        assert_eq!(decision.effect, PermissionEffect::Allow);
    }

    #[test]
    fn auto_mode_high_risk_tool() {
        let policy = PermissionPolicy::new(PermissionEffect::Ask);
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        let engine = PermissionEngine::new(policy, guard);
        let decision = engine.evaluate_auto_mode("Delete", None);
        assert_eq!(decision.effect, PermissionEffect::Deny);
    }

    #[test]
    fn evaluate_with_hooks_blocked() {
        let policy = PermissionPolicy::new(PermissionEffect::Allow);
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        let engine = PermissionEngine::new(policy, guard);
        let op = PermissionOperation::new("read").unwrap();
        let decision = engine.evaluate_with_hooks(&op, None, true, Some("hook blocked"));
        assert_eq!(decision.effect, PermissionEffect::Deny);
        assert!(decision.reason.contains("hook blocked"));
    }

    #[test]
    fn evaluate_with_hooks_not_blocked() {
        let policy = PermissionPolicy::new(PermissionEffect::Allow);
        let guard = PathGuard::new([PathBuf::from("/workspace")]).unwrap();
        let engine = PermissionEngine::new(policy, guard);
        let op = PermissionOperation::new("read").unwrap();
        let decision = engine.evaluate_with_hooks(&op, None, false, None);
        assert_eq!(decision.effect, PermissionEffect::Allow);
    }

    /// 校验引擎使用 session cache，避免重复询问。
    #[test]
    fn engine_uses_session_cache() {
        // 使用真实临时目录，避免 POSIX 路径在 Windows 下被规范成当前盘符根，
        // 导致 remember 的缓存键与 evaluate_path 规范化后的键不一致。
        let workspace = std::env::temp_dir().join("poem-perm-cache-test");
        let workspace_str = workspace.to_string_lossy().replace('\\', "/");
        let policy = PermissionPolicy::new(PermissionEffect::Ask);
        let guard = PathGuard::new([workspace.clone()]).unwrap();
        let mut engine = PermissionEngine::new(policy, guard);

        let op = PermissionOperation::new("write").unwrap();
        let file_path = format!("{}/file.txt", workspace_str);

        // 未缓存时返回默认 Ask
        let result = engine.evaluate_operation(op.clone());
        assert_eq!(result.decision.effect, PermissionEffect::Ask);

        // 先用 evaluate_path 规范化路径，再用规范化结果作为缓存键
        let eval = engine.evaluate_path(op.clone(), &file_path).unwrap();
        let normalized = eval.normalized_path.as_deref().unwrap_or(&file_path);
        assert_eq!(eval.decision.effect, PermissionEffect::Ask);

        // 缓存 Allow 决策（用规范化后的路径键）
        engine.remember(&op, Some(normalized), PermissionDecision::allow("用户确认"));

        // 缓存命中时直接返回 Allow
        let result = engine.evaluate_path(op.clone(), &file_path).unwrap();
        assert_eq!(result.decision.effect, PermissionEffect::Allow);

        // 不同路径不受缓存影响
        let other_path = format!("{}/other.txt", workspace_str);
        let result = engine.evaluate_path(op.clone(), &other_path).unwrap();
        assert_eq!(result.decision.effect, PermissionEffect::Ask);

        // 清除缓存后恢复默认
        engine.clear_cache();
        let result = engine.evaluate_path(op, &file_path).unwrap();
        assert_eq!(result.decision.effect, PermissionEffect::Ask);
    }
}
