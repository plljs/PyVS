//! PoemAI 权限系统模块。
//!
//! 提供权限检查、路径守卫和权限策略管理。
//!
//! 文件名称：denial_tracking.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 拒绝跟踪。
//!
//! 对齐 TS `utils/permissions/denialTracking.ts`，跟踪连续拒绝和总拒绝次数，
//! 用于自动模式下判断何时回退到用户提示。

/// 拒绝跟踪状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenialTrackingState {
    /// 连续拒绝次数。
    pub consecutive_denials: u32,
    /// 总拒绝次数。
    pub total_denials: u32,
}

/// 拒绝限制常量。
pub const DENIAL_LIMITS: DenialLimits = DenialLimits {
    max_consecutive: 3,
    max_total: 20,
};

/// 拒绝限制。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenialLimits {
    /// 最大连续拒绝次数。
    pub max_consecutive: u32,
    /// 最大总拒绝次数。
    pub max_total: u32,
}

/// 创建初始拒绝跟踪状态。
pub fn create_denial_tracking_state() -> DenialTrackingState {
    DenialTrackingState {
        consecutive_denials: 0,
        total_denials: 0,
    }
}

/// 记录一次拒绝。
///
/// 返回新状态（不修改原状态）。
pub fn record_denial(state: &DenialTrackingState) -> DenialTrackingState {
    DenialTrackingState {
        consecutive_denials: state.consecutive_denials + 1,
        total_denials: state.total_denials + 1,
    }
}

/// 记录一次成功。
///
/// 重置连续拒绝计数，保留总拒绝次数。
/// 如果连续拒绝已经是 0，返回原状态（避免不必要的克隆）。
pub fn record_success(state: &DenialTrackingState) -> DenialTrackingState {
    if state.consecutive_denials == 0 {
        return state.clone();
    }
    DenialTrackingState {
        consecutive_denials: 0,
        total_denials: state.total_denials,
    }
}

/// 判断是否应该回退到用户提示。
///
/// 对齐 TS `shouldFallbackToPrompting()` 逻辑：
/// 当连续拒绝达到上限或总拒绝达到上限时回退。
pub fn should_fallback_to_prompting(state: &DenialTrackingState) -> bool {
    state.consecutive_denials >= DENIAL_LIMITS.max_consecutive
        || state.total_denials >= DENIAL_LIMITS.max_total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state() {
        let state = create_denial_tracking_state();
        assert_eq!(state.consecutive_denials, 0);
        assert_eq!(state.total_denials, 0);
    }

    #[test]
    fn record_denial_increments() {
        let state = create_denial_tracking_state();
        let state = record_denial(&state);
        assert_eq!(state.consecutive_denials, 1);
        assert_eq!(state.total_denials, 1);

        let state = record_denial(&state);
        assert_eq!(state.consecutive_denials, 2);
        assert_eq!(state.total_denials, 2);
    }

    #[test]
    fn record_success_resets_consecutive() {
        let state = DenialTrackingState {
            consecutive_denials: 3,
            total_denials: 5,
        };
        let state = record_success(&state);
        assert_eq!(state.consecutive_denials, 0);
        assert_eq!(state.total_denials, 5);
    }

    #[test]
    fn record_success_no_change_when_zero() {
        let state = DenialTrackingState {
            consecutive_denials: 0,
            total_denials: 5,
        };
        let _state2 = record_success(&state);
        assert_eq!(state.consecutive_denials, 0);
        assert_eq!(state.total_denials, 5);
    }

    #[test]
    fn should_fallback_on_consecutive_limit() {
        let state = DenialTrackingState {
            consecutive_denials: 3,
            total_denials: 2,
        };
        assert!(should_fallback_to_prompting(&state));
    }

    #[test]
    fn should_fallback_on_total_limit() {
        let state = DenialTrackingState {
            consecutive_denials: 1,
            total_denials: 20,
        };
        assert!(should_fallback_to_prompting(&state));
    }

    #[test]
    fn should_not_fallback_below_limits() {
        let state = DenialTrackingState {
            consecutive_denials: 2,
            total_denials: 19,
        };
        assert!(!should_fallback_to_prompting(&state));
    }
}
