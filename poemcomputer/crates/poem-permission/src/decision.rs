//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：decision.rs
//! 作者：JensenLi
//! 时间：2026/6

/// 权限效果。
///
/// 三态效果对应旧版 allow、deny、ask 语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionEffect {
    /// 允许执行。
    Allow,
    /// 拒绝执行。
    Deny,
    /// 需要询问用户。
    Ask,
}

/// 权限决策。
///
/// 决策包含最终效果和可展示原因，供工具层、UI 层和审计记录复用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDecision {
    /// 最终权限效果。
    pub effect: PermissionEffect,
    /// 决策原因。
    pub reason: String,
}

impl PermissionDecision {
    /// 构造允许决策。
    ///
    /// `reason` 是命中原因；返回值不执行任何副作用。
    pub fn allow(reason: impl Into<String>) -> Self {
        Self {
            effect: PermissionEffect::Allow,
            reason: reason.into(),
        }
    }

    /// 构造拒绝决策。
    ///
    /// `reason` 是命中原因；返回值不执行任何副作用。
    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            effect: PermissionEffect::Deny,
            reason: reason.into(),
        }
    }

    /// 构造询问决策。
    ///
    /// `reason` 是命中原因；返回值不弹窗、不阻塞调用线程。
    pub fn ask(reason: impl Into<String>) -> Self {
        Self {
            effect: PermissionEffect::Ask,
            reason: reason.into(),
        }
    }
}
