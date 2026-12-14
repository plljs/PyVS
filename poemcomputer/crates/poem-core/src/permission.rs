//! PoemAI 权限决策模块。
//!
//! 提供核心权限决策和守卫，用于第一阶段 mock core 的权限判断。
//!
//! 文件名称：permission.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::config::PermissionMode;
use poem_i18n::t_with_params;

/// 权限决策枚举。
///
/// 第一阶段只表达 mock 查询是否允许继续，真实工具权限会在后续步骤展开。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    /// 允许执行。
    Allow,
    /// 拒绝执行。
    Deny {
        /// 拒绝原因。
        reason: String,
    },
    /// 需要 UI 询问。
    Ask,
}

/// 权限守卫结构体。
///
/// 该结构把配置中的权限模式转换为 mock core 可执行决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionGuard {
    /// 当前权限模式。
    mode: PermissionMode,
}

impl PermissionGuard {
    /// 构造权限守卫。
    ///
    /// # 参数
    /// - `mode`: 配置快照中的权限模式
    ///
    /// # 返回值
    /// 返回PermissionGuard实例
    ///
    /// # 功能说明
    /// 该函数只保存权限策略，不读取用户配置、不弹 UI，也不会失败。
    pub fn new(mode: PermissionMode) -> Self {
        Self { mode }
    }

    /// 判断 mock 查询是否允许执行。
    ///
    /// # 参数
    /// - `self`: 权限守卫对象
    ///
    /// # 返回值
    /// 返回PermissionDecision枚举：Allow允许、Deny拒绝、Ask需要询问
    ///
    /// # 功能说明
    /// 第一阶段 mock 查询是只读能力，因此 `Ask` 和 `AllowReadonly` 都允许继续。
    /// 该函数没有副作用，也不会失败。
    pub fn decide_mock_query(&self) -> PermissionDecision {
        match self.mode {
            PermissionMode::Ask => PermissionDecision::Ask,
            PermissionMode::AllowReadonly => PermissionDecision::Allow,
            PermissionMode::DenyAll => PermissionDecision::Deny {
                reason: t_with_params("permission.denyAllRejectsAllCapabilities", &[]),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PermissionDecision, PermissionGuard};
    use crate::config::PermissionMode;

    /// 校验拒绝模式会拒绝 mock 查询。
    ///
    /// 输入是 `DenyAll` 权限模式；返回值必须是拒绝。
    /// 测试不触发 UI，也不修改配置文件。
    #[test]
    fn deny_all_rejects_mock_query() {
        let guard = PermissionGuard::new(PermissionMode::DenyAll);
        assert!(matches!(
            guard.decide_mock_query(),
            PermissionDecision::Deny { .. }
        ));
    }

    /// 校验只读允许模式会允许 mock 查询。
    ///
    /// 输入是 `AllowReadonly` 权限模式；返回值必须是允许。
    /// 测试不执行真实工具，也不修改权限配置。
    #[test]
    fn allow_readonly_accepts_mock_query() {
        let guard = PermissionGuard::new(PermissionMode::AllowReadonly);
        assert_eq!(guard.decide_mock_query(), PermissionDecision::Allow);
    }

    /// 校验默认询问模式保留 ask 决策。
    ///
    /// 输入是 `Ask` 权限模式；返回值必须是 `Ask`，供后续 UI 权限弹窗接入。
    /// 测试不弹 UI，也不执行真实工具。
    #[test]
    fn ask_mode_keeps_ask_decision() {
        let guard = PermissionGuard::new(PermissionMode::Ask);
        assert_eq!(guard.decide_mock_query(), PermissionDecision::Ask);
    }
}
