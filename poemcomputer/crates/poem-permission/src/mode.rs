//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：mode.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 权限模式。
//!
//! 对齐 TS `types/permissions.ts` 与 `utils/permissions/PermissionMode.ts` 的权限模式。
//! 模式切换逻辑控制工具执行前的权限检查行为。

use crate::decision::PermissionDecision;
use poem_i18n::t;
use std::fmt::{Display, Formatter};
use std::sync::RwLock;

/// 权限模式。
///
/// 控制工具执行前的权限检查行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    /// 默认模式。
    Default,
    /// 计划模式。
    Plan,
    /// 接受编辑模式。
    AcceptEdits,
    /// 旁路权限模式。
    BypassPermissions,
    /// 不询问模式。
    DontAsk,
    /// 自动模式。
    Auto,
    /// 内部冒泡模式。
    Bubble,
    /// 旧 Rust 早期实现中的兼容别名。
    ///
    /// TS 没有该模式；仅用于读取旧 Rust 测试或临时配置输入。
    AskPermission,
}

impl PermissionMode {
    /// 从字符串解析权限模式。
    ///
    /// `text` 是模式文本；返回值是解析后的模式。
    /// 不识别的文本默认返回 `Default`。
    pub fn parse(text: &str) -> Self {
        Self::try_parse(text).unwrap_or(Self::Default)
    }

    pub fn try_parse(text: &str) -> Option<Self> {
        Some(match poem_protocol::canonical_permission_mode(text)? {
            "default" => Self::Default,
            "plan" => Self::Plan,
            "acceptEdits" | "acceptedits" => Self::AcceptEdits,
            "bypassPermissions" | "bypasspermissions" | "bypass" => Self::BypassPermissions,
            "dontAsk" | "dontask" => Self::DontAsk,
            "auto" => Self::Auto,
            "bubble" => Self::Bubble,
            "askPermission" | "askpermission" | "ask" => Self::AskPermission,
            _ => return None,
        })
    }

    /// 返回模式名称。
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Plan => "plan",
            Self::AcceptEdits => "acceptEdits",
            Self::BypassPermissions => "bypassPermissions",
            Self::DontAsk => "dontAsk",
            Self::Auto => "auto",
            Self::Bubble => "bubble",
            Self::AskPermission => "askPermission",
        }
    }

    /// 返回模式标题。
    ///
    /// 返回值对齐 TS `permissionModeTitle()` 的用户可见文案。
    pub fn title(self) -> &'static str {
        match self {
            Self::Default | Self::AskPermission => "Default",
            Self::Plan => "Plan Mode",
            Self::AcceptEdits => "Accept edits",
            Self::BypassPermissions => "Bypass Permissions",
            Self::DontAsk => "Don't Ask",
            Self::Auto => "Auto mode",
            Self::Bubble => "Default",
        }
    }

    /// 返回短标题。
    ///
    /// 返回值对齐 TS `permissionModeShortTitle()`。
    pub fn short_title(self) -> &'static str {
        match self {
            Self::Default | Self::AskPermission => "Default",
            Self::Plan => "Plan",
            Self::AcceptEdits => "Accept",
            Self::BypassPermissions => "Bypass",
            Self::DontAsk => "DontAsk",
            Self::Auto => "Auto",
            Self::Bubble => "Default",
        }
    }

    /// 返回外部权限模式名称。
    ///
    /// `auto` 和 `bubble` 是内部模式，外部表示回落到 `default`。
    pub fn external_name(self) -> &'static str {
        match self {
            Self::Default | Self::Auto | Self::Bubble | Self::AskPermission => "default",
            Self::Plan => "plan",
            Self::AcceptEdits => "acceptEdits",
            Self::BypassPermissions => "bypassPermissions",
            Self::DontAsk => "dontAsk",
        }
    }

    /// 判断是否是外部可寻址模式。
    ///
    /// `auto` 与 `bubble` 是内部模式，不应该写入外部配置。
    pub fn is_external(self) -> bool {
        matches!(
            self,
            Self::Default
                | Self::Plan
                | Self::AcceptEdits
                | Self::BypassPermissions
                | Self::DontAsk
                | Self::AskPermission
        )
    }

    /// 判断是否是默认模式。
    pub fn is_default(self) -> bool {
        matches!(self, Self::Default | Self::AskPermission)
    }

    /// 判断该模式是否需要权限确认。
    ///
    /// `is_read_only` 是工具是否只读；返回值表示是否需要用户确认。
    pub fn requires_confirmation(self, is_read_only: bool) -> bool {
        match self {
            Self::BypassPermissions => false,
            Self::AcceptEdits => false,
            Self::Default
            | Self::Plan
            | Self::DontAsk
            | Self::Auto
            | Self::Bubble
            | Self::AskPermission => !is_read_only,
        }
    }

    /// 判断 ask 决策是否应转为 deny。
    ///
    /// TS 在权限管道末尾才应用 `dontAsk`，以避免绕过更早的拒绝和安全检查。
    pub fn converts_ask_to_deny(self) -> bool {
        matches!(self, Self::DontAsk)
    }

    /// 判断编辑工具是否可因当前模式自动允许。
    ///
    /// `acceptEdits` 只影响编辑/写入类操作，不等价于旁路权限。
    pub fn allows_edit_without_prompt(self) -> bool {
        matches!(self, Self::AcceptEdits)
    }

    /// 判断计划模式是否激活。
    pub fn is_plan(self) -> bool {
        matches!(self, Self::Plan)
    }

    /// 判断是否应该旁路权限检查。
    pub fn should_bypass(self) -> bool {
        matches!(self, Self::BypassPermissions)
    }

    /// 判断在 plan 模式下是否继承旁路权限。
    ///
    /// `is_bypass_available` 对齐 TS `isBypassPermissionsModeAvailable`。
    pub fn should_bypass_with_plan(self, is_bypass_available: bool) -> bool {
        self.should_bypass() || (self.is_plan() && is_bypass_available)
    }

    /// 根据模式生成默认权限决策。
    ///
    /// `is_read_only` 是工具是否只读；返回值是权限决策。
    pub fn default_decision(self, is_read_only: bool) -> PermissionDecision {
        match self {
            Self::Default | Self::AskPermission => {
                if is_read_only {
                    PermissionDecision::allow(t("permission.mode.defaultReadOnly"))
                } else {
                    PermissionDecision::ask(t("permission.mode.defaultWrite"))
                }
            }
            Self::Plan => PermissionDecision::ask(t("permission.mode.plan")),
            Self::AcceptEdits => {
                if is_read_only {
                    PermissionDecision::allow(t("permission.mode.acceptEditsReadOnly"))
                } else {
                    PermissionDecision::allow(t("permission.mode.acceptEditsWrite"))
                }
            }
            Self::BypassPermissions => PermissionDecision::allow(t("permission.mode.bypass")),
            Self::DontAsk => {
                if is_read_only {
                    PermissionDecision::allow(t("permission.mode.dontAskReadOnly"))
                } else {
                    PermissionDecision::deny(t("permission.mode.dontAskWrite"))
                }
            }
            Self::Auto => {
                if is_read_only {
                    PermissionDecision::allow(t("permission.mode.autoReadOnly"))
                } else {
                    PermissionDecision::ask(t("permission.mode.autoWrite"))
                }
            }
            Self::Bubble => PermissionDecision::ask(t("permission.mode.bubble")),
        }
    }
}

impl Display for PermissionMode {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name())
    }
}

/// 权限模式轮转选项。
///
/// 对齐 TS `getNextPermissionMode.ts` 中来自上下文、环境和 feature gate 的输入，
/// 但这里全部由调用方显式传入，避免权限 crate 读取进程环境。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PermissionModeCycleOptions {
    /// bypass 模式是否可用。
    pub bypass_available: bool,
    /// auto 模式是否可用。
    pub auto_available: bool,
    /// auto gate 当前是否开启。
    pub auto_gate_enabled: bool,
    /// 是否为旧版 ant 用户类型。
    pub ant_user: bool,
}

impl PermissionModeCycleOptions {
    /// 判断当前是否可以轮转到 auto。
    pub fn can_cycle_to_auto(self) -> bool {
        self.auto_available && self.auto_gate_enabled
    }
}

/// 计算 Shift+Tab 轮转的下一个权限模式。
///
/// 该函数对齐 TS `getNextPermissionMode` 的纯状态转移：
/// default -> acceptEdits -> plan -> bypass/auto/default。
pub fn get_next_permission_mode(
    current: PermissionMode,
    options: PermissionModeCycleOptions,
) -> PermissionMode {
    match current {
        PermissionMode::Default | PermissionMode::AskPermission => {
            if options.ant_user {
                if options.bypass_available {
                    PermissionMode::BypassPermissions
                } else if options.can_cycle_to_auto() {
                    PermissionMode::Auto
                } else {
                    PermissionMode::Default
                }
            } else {
                PermissionMode::AcceptEdits
            }
        }
        PermissionMode::AcceptEdits => PermissionMode::Plan,
        PermissionMode::Plan => {
            if options.bypass_available {
                PermissionMode::BypassPermissions
            } else if options.can_cycle_to_auto() {
                PermissionMode::Auto
            } else {
                PermissionMode::Default
            }
        }
        PermissionMode::BypassPermissions => {
            if options.can_cycle_to_auto() {
                PermissionMode::Auto
            } else {
                PermissionMode::Default
            }
        }
        PermissionMode::DontAsk | PermissionMode::Auto | PermissionMode::Bubble => {
            PermissionMode::Default
        }
    }
}

/// 计算下一个权限模式并返回更新后的模式。
///
/// 旧 TS `cyclePermissionMode` 还会调用 `transitionPermissionMode` 清理危险规则；
/// 该清理由运行时上下文决定，本纯函数只返回模式状态。
pub fn cycle_permission_mode(
    current: PermissionMode,
    options: PermissionModeCycleOptions,
) -> PermissionMode {
    get_next_permission_mode(current, options)
}

/// 全局权限模式状态。
///
/// 使用 RwLock 提供线程安全的全局模式管理。
#[derive(Debug)]
pub struct PermissionModeState {
    /// 当前权限模式。
    mode: RwLock<PermissionMode>,
}

impl PermissionModeState {
    /// 创建新的权限模式状态。
    pub fn new(initial: PermissionMode) -> Self {
        Self {
            mode: RwLock::new(initial),
        }
    }

    /// 获取当前权限模式。
    pub fn current(&self) -> PermissionMode {
        self.mode
            .read()
            .map(|m| *m)
            .unwrap_or(PermissionMode::Default)
    }

    /// 设置权限模式。
    pub fn set(&self, new_mode: PermissionMode) {
        if let Ok(mut guard) = self.mode.write() {
            *guard = new_mode;
        }
    }

    /// 判断当前模式是否需要确认。
    pub fn requires_confirmation(&self, is_read_only: bool) -> bool {
        self.current().requires_confirmation(is_read_only)
    }

    /// 判断当前模式是否应该旁路。
    pub fn should_bypass(&self) -> bool {
        self.current().should_bypass()
    }
}

impl Default for PermissionModeState {
    fn default() -> Self {
        Self::new(PermissionMode::Default)
    }
}

/// 全局权限模式实例。
static PERMISSION_MODE_STATE: std::sync::OnceLock<PermissionModeState> = std::sync::OnceLock::new();

/// 获取全局权限模式状态。
pub fn global_permission_mode() -> &'static PermissionModeState {
    PERMISSION_MODE_STATE.get_or_init(|| PermissionModeState::new(PermissionMode::Default))
}

/// 设置全局权限模式。
pub fn set_permission_mode(mode: PermissionMode) {
    global_permission_mode().set(mode);
}

/// 获取当前全局权限模式。
pub fn get_permission_mode() -> PermissionMode {
    global_permission_mode().current()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验模式解析。
    #[test]
    fn mode_parsing() {
        assert_eq!(
            PermissionMode::try_parse(" ALLOW-ALL "),
            Some(PermissionMode::BypassPermissions)
        );
        assert_eq!(
            PermissionMode::try_parse("DeNy"),
            Some(PermissionMode::DontAsk)
        );
        assert_eq!(PermissionMode::try_parse("unknown"), None);
        assert_eq!(PermissionMode::parse("default"), PermissionMode::Default);
        assert_eq!(PermissionMode::parse("plan"), PermissionMode::Plan);
        assert_eq!(
            PermissionMode::parse("acceptEdits"),
            PermissionMode::AcceptEdits
        );
        assert_eq!(PermissionMode::parse("auto"), PermissionMode::Auto);
        assert_eq!(
            PermissionMode::parse("askPermission"),
            PermissionMode::AskPermission
        );
        assert_eq!(
            PermissionMode::parse("bypassPermissions"),
            PermissionMode::BypassPermissions
        );
        assert_eq!(PermissionMode::parse("dontAsk"), PermissionMode::DontAsk);
        assert_eq!(PermissionMode::parse("unknown"), PermissionMode::Default);
    }

    /// 校验模式名称。
    #[test]
    fn mode_names() {
        assert_eq!(PermissionMode::Default.name(), "default");
        assert_eq!(PermissionMode::Plan.name(), "plan");
        assert_eq!(PermissionMode::AcceptEdits.name(), "acceptEdits");
        assert_eq!(PermissionMode::DontAsk.name(), "dontAsk");
        assert_eq!(
            PermissionMode::BypassPermissions.name(),
            "bypassPermissions"
        );
        assert_eq!(PermissionMode::Auto.external_name(), "default");
    }

    /// 校验确认逻辑。
    #[test]
    fn confirmation_logic() {
        assert!(!PermissionMode::Auto.requires_confirmation(true));
        assert!(PermissionMode::Auto.requires_confirmation(false));
        assert!(!PermissionMode::Default.requires_confirmation(true));
        assert!(PermissionMode::Default.requires_confirmation(false));
        assert!(!PermissionMode::BypassPermissions.requires_confirmation(true));
        assert!(!PermissionMode::BypassPermissions.requires_confirmation(false));
    }

    /// 校验旁路逻辑。
    #[test]
    fn bypass_logic() {
        assert!(!PermissionMode::Auto.should_bypass());
        assert!(!PermissionMode::Default.should_bypass());
        assert!(!PermissionMode::AcceptEdits.should_bypass());
        assert!(!PermissionMode::DontAsk.should_bypass());
        assert!(PermissionMode::BypassPermissions.should_bypass());
        assert!(PermissionMode::Plan.should_bypass_with_plan(true));
    }

    /// 校验默认决策。
    #[test]
    fn default_decisions() {
        let decision = PermissionMode::Auto.default_decision(true);
        assert_eq!(decision.effect, crate::decision::PermissionEffect::Allow);

        let decision = PermissionMode::Auto.default_decision(false);
        assert_eq!(decision.effect, crate::decision::PermissionEffect::Ask);

        let decision = PermissionMode::BypassPermissions.default_decision(false);
        assert_eq!(decision.effect, crate::decision::PermissionEffect::Allow);
    }

    /// 校验全局模式状态。
    #[test]
    fn global_mode_state() {
        let state = PermissionModeState::new(PermissionMode::Auto);
        assert_eq!(state.current(), PermissionMode::Auto);
        state.set(PermissionMode::BypassPermissions);
        assert_eq!(state.current(), PermissionMode::BypassPermissions);
        assert!(state.should_bypass());
    }

    /// 校验模式轮转对齐旧 UI 行为。
    #[test]
    fn cycles_permission_modes() {
        let options = PermissionModeCycleOptions {
            bypass_available: true,
            auto_available: true,
            auto_gate_enabled: true,
            ant_user: false,
        };
        assert_eq!(
            get_next_permission_mode(PermissionMode::Default, options),
            PermissionMode::AcceptEdits
        );
        assert_eq!(
            get_next_permission_mode(PermissionMode::AcceptEdits, options),
            PermissionMode::Plan
        );
        assert_eq!(
            get_next_permission_mode(PermissionMode::Plan, options),
            PermissionMode::BypassPermissions
        );
        assert_eq!(
            get_next_permission_mode(PermissionMode::BypassPermissions, options),
            PermissionMode::Auto
        );
        assert_eq!(
            get_next_permission_mode(PermissionMode::Auto, options),
            PermissionMode::Default
        );
    }

    /// 校验 ant 用户跳过 acceptEdits/plan。
    #[test]
    fn ant_cycle_skips_accept_edits_and_plan() {
        let options = PermissionModeCycleOptions {
            bypass_available: false,
            auto_available: true,
            auto_gate_enabled: true,
            ant_user: true,
        };
        assert_eq!(
            get_next_permission_mode(PermissionMode::Default, options),
            PermissionMode::Auto
        );
    }
}
