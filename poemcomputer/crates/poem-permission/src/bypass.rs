//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：bypass.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 旁路权限模式。
//!
//! 对齐 TS `utils/permissions/permissions.ts` 中的 `bypassPermissions` 模式逻辑。
//! 旁路模式跳过所有规则检查，但安全检查（safetyCheck）仍然生效。

use crate::decision::{PermissionDecision, PermissionEffect};
use crate::engine::PermissionEngine;
use crate::rule::PermissionOperation;
use poem_i18n::t;

/// 判断是否应该旁路权限检查。
///
/// 对齐 TS `shouldBypassPermissions` 逻辑：
/// - 直接 `bypassPermissions` 模式
/// - `plan` 模式且 `isBypassPermissionsModeAvailable` 为 true
pub fn should_bypass_permissions(mode: &str, is_bypass_available: bool) -> bool {
    mode == "bypassPermissions" || (mode == "plan" && is_bypass_available)
}

/// 旁路权限决策结果。
#[derive(Debug, Clone)]
pub enum BypassDecision {
    /// 应该旁路，返回允许决策。
    Bypass(PermissionDecision),
    /// 不应该旁路，继续正常权限检查。
    Continue,
}

/// 检查规则权限子集。
///
/// 对齐 TS `checkRuleBasedPermissions()` 逻辑：
/// 只检查规则管道中 bypassPermissions 模式所遵循的子集。
/// 返回 Deny/Ask 如果规则阻止工具，或 None 如果没有规则反对。
pub fn check_rule_based_permissions(
    engine: &PermissionEngine,
    operation: &PermissionOperation,
    path: Option<&str>,
) -> Option<PermissionDecision> {
    let evaluation = match path {
        Some(p) => engine.evaluate_path(operation.clone(), p),
        None => Ok(engine.evaluate_operation(operation.clone())),
    };

    match evaluation {
        Ok(eval) => match eval.decision.effect {
            PermissionEffect::Deny => Some(eval.decision),
            PermissionEffect::Ask => Some(eval.decision),
            PermissionEffect::Allow => None,
        },
        // 路径守卫拒绝（越界、禁止目录等）不能被当作“没有规则反对”，
        // 否则 bypass 模式会直接放行。这里返回 Deny，让调用方退回正常权限检查。
        Err(error) => Some(PermissionDecision::deny(format!(
            "permission path guard rejected the request: {error}"
        ))),
    }
}

/// 应用旁路模式到权限决策。
///
/// 对齐 TS 中步骤 2a 的逻辑：
/// 如果应该旁路，返回 Allow；否则返回 Continue。
pub fn apply_bypass_mode(
    mode: &str,
    is_bypass_available: bool,
    operation: &PermissionOperation,
    engine: &PermissionEngine,
    path: Option<&str>,
) -> BypassDecision {
    if !should_bypass_permissions(mode, is_bypass_available) {
        return BypassDecision::Continue;
    }

    // 在旁路模式下，仍然检查安全检查（safetyCheck）
    // 这些是 ask 规则，必须提示即使在旁路模式下
    if let Some(decision) = check_rule_based_permissions(engine, operation, path) {
        match decision.effect {
            PermissionEffect::Ask => {
                // 安全检查必须提示，即使在旁路模式下
                return BypassDecision::Continue;
            }
            PermissionEffect::Deny => {
                // 拒绝规则仍然生效
                return BypassDecision::Continue;
            }
            _ => {}
        }
    }

    // 没有安全检查或拒绝规则，旁路允许
    BypassDecision::Bypass(PermissionDecision::allow(t("permission.bypass.mode")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_bypass_bypass_permissions_mode() {
        assert!(should_bypass_permissions("bypassPermissions", false));
        assert!(should_bypass_permissions("bypassPermissions", true));
    }

    #[test]
    fn should_bypass_plan_mode_with_flag() {
        assert!(should_bypass_permissions("plan", true));
        assert!(!should_bypass_permissions("plan", false));
    }

    #[test]
    fn should_not_bypass_other_modes() {
        assert!(!should_bypass_permissions("auto", false));
        assert!(!should_bypass_permissions("dontAsk", false));
        assert!(!should_bypass_permissions("acceptEdits", false));
    }
}
