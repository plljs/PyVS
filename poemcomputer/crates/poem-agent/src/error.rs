//! Agent 错误类型模块。
//!
//! 定义具有唯一错误码的 Agent 错误类型。
//! 错误码格式：[0xP000XXXX]
//! poem-agent 错误码范围：0xP000C001 - 0xP000C999
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::control_plane::ControlAgentState;
use poem_i18n::t;
use std::fmt;

/// Agent 错误枚举类型。
///
/// 每种错误都有唯一的错误码标识：
/// - 0xP000C001：InvalidInput（输入无效）
/// - 0xP000C002：NotFound（Agent 不存在）
/// - 0xP000C003：PermissionDenied（权限拒绝）
/// - 0xP000C004：Cancelled（操作取消）
/// - 0xP000C005：TimedOut（操作超时）
/// - 0xP000C006：ExecutionFailed（执行失败）
/// - 0xP000C007：InvalidStateTransition（状态转换非法）
/// - 0xP000C008：BudgetExceeded（预算超限）
///
/// # 类型安全设计
///
/// 控制面原有的非法状态转移与预算超限两类错误此前被折叠进 `InvalidInput` /
/// `ExecutionFailed`，调用方只能解析展示文本区分。现拆分为独立变体，
/// 使 `matches!` 可在编译期穷尽分类。
///
/// `BudgetExceeded` 使用整数 `cost_usd_cents`（美分）而非 `f64`，以保留
/// `Eq` 语义——浮点数不实现 `Eq`，会破坏错误类型的全序相等比较。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentError {
    /// [0xP000C001] 输入无效错误。
    InvalidInput {
        /// 错误原因描述。
        reason: String,
    },

    /// [0xP000C002] Agent不存在错误。
    NotFound {
        /// Agent 标识符。
        id: String,
    },

    /// [0xP000C003] 权限拒绝错误。
    PermissionDenied,

    /// [0xP000C004] 操作取消错误。
    Cancelled,

    /// [0xP000C005] 操作超时错误。
    TimedOut,

    /// [0xP000C006] 执行失败错误。
    ExecutionFailed {
        /// 错误原因描述。
        reason: String,
    },

    /// [0xP000C007] 状态转换非法错误。
    ///
    /// 控制面生命周期状态机拒绝从 `from` 转移到 `to` 时返回。
    InvalidStateTransition {
        /// 起始状态。
        from: ControlAgentState,
        /// 目标状态。
        to: ControlAgentState,
    },

    /// [0xP000C008] 预算超限错误。
    ///
    /// token 或费用预算耗尽时返回。`cost_usd_cents` 为美元费用按整数美分
    /// 表示，避免 `f64` 破坏 `Eq`。使用 `Self::budget_exceeded()` 构造，
    /// 自动生成格式化的 `cost_usd_display` 字段。
    BudgetExceeded {
        /// 已消耗的 token 数量。
        tokens: u64,
        /// 已产生的费用，以美分为单位的整数。
        cost_usd_cents: u64,
        /// 预格式化的美元展示字符串（如 "25.00"）。
        cost_usd_display: String,
    },
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgentError::InvalidInput { reason } => {
                write!(
                    f,
                    "[0xP000C001] {}{}",
                    t("agent.error.invalidInput"),
                    reason
                )
            }
            AgentError::NotFound { id } => {
                write!(f, "[0xP000C002] {}{}", t("agent.error.notFound"), id)
            }
            AgentError::PermissionDenied => {
                write!(f, "[0xP000C003] {}", t("agent.error.permissionDenied"))
            }
            AgentError::Cancelled => {
                write!(f, "[0xP000C004] {}", t("agent.error.cancelled"))
            }
            AgentError::TimedOut => {
                write!(f, "[0xP000C005] {}", t("agent.error.timedOut"))
            }
            AgentError::ExecutionFailed { reason } => {
                write!(
                    f,
                    "[0xP000C006] {}{}",
                    t("agent.error.executionFailed"),
                    reason
                )
            }
            AgentError::InvalidStateTransition { from, to } => {
                write!(
                    f,
                    "[0xP000C007] {}{from:?} -> {to:?}",
                    t("agent.error.invalidStateTransition")
                )
            }
            AgentError::BudgetExceeded {
                tokens,
                cost_usd_display,
                ..
            } => {
                write!(
                    f,
                    "[0xP000C008] {}{tokens} tokens / ${cost_usd_display}",
                    t("agent.error.budgetExceeded")
                )
            }
        }
    }
}

impl std::error::Error for AgentError {}

impl AgentError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            AgentError::InvalidInput { .. } => "0xP000C001",
            AgentError::NotFound { .. } => "0xP000C002",
            AgentError::PermissionDenied => "0xP000C003",
            AgentError::Cancelled => "0xP000C004",
            AgentError::TimedOut => "0xP000C005",
            AgentError::ExecutionFailed { .. } => "0xP000C006",
            AgentError::InvalidStateTransition { .. } => "0xP000C007",
            AgentError::BudgetExceeded { .. } => "0xP000C008",
        }
    }

    /// 构造 `BudgetExceeded` 错误，自动从美分生成展示字符串。
    pub fn budget_exceeded(tokens: u64, cost_usd_cents: u64) -> Self {
        let dollars = cost_usd_cents / 100;
        let cents = cost_usd_cents % 100;
        AgentError::BudgetExceeded {
            tokens,
            cost_usd_cents,
            cost_usd_display: format!("{}.{:02}", dollars, cents),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_are_stable_and_unique() {
        let cases = [
            (
                AgentError::InvalidInput { reason: "x".into() },
                "0xP000C001",
            ),
            (AgentError::NotFound { id: "a".into() }, "0xP000C002"),
            (AgentError::PermissionDenied, "0xP000C003"),
            (AgentError::Cancelled, "0xP000C004"),
            (AgentError::TimedOut, "0xP000C005"),
            (
                AgentError::ExecutionFailed { reason: "y".into() },
                "0xP000C006",
            ),
            (
                AgentError::InvalidStateTransition {
                    from: ControlAgentState::Registered,
                    to: ControlAgentState::Completed,
                },
                "0xP000C007",
            ),
            (AgentError::budget_exceeded(100, 2500), "0xP000C008"),
        ];
        let mut seen = std::collections::HashSet::new();
        for (err, expected_code) in cases {
            assert_eq!(err.error_code(), expected_code);
            assert!(seen.insert(expected_code), "重复错误码：{expected_code}");
        }
    }

    #[test]
    fn display_includes_code_and_context() {
        let err = AgentError::InvalidStateTransition {
            from: ControlAgentState::Running,
            to: ControlAgentState::Registered,
        };
        let s = format!("{err}");
        assert!(s.contains("0xP000C007"));
        assert!(s.contains("Running"));
        assert!(s.contains("Registered"));

        let err = AgentError::budget_exceeded(1234, 999);
        let s = format!("{err}");
        assert!(s.contains("0xP000C008"));
        assert!(s.contains("1234"));
        assert!(s.contains("9.99"));
    }

    #[test]
    fn budget_exceeded_preserves_eq() {
        // 整数美分保证 Eq 可用——f64 会破坏 Eq
        let a = AgentError::budget_exceeded(10, 500);
        let b = AgentError::budget_exceeded(10, 500);
        assert_eq!(a, b);

        // 不同值不等价
        let c = AgentError::budget_exceeded(10, 501);
        assert_ne!(a, c);
    }

    #[test]
    fn implements_std_error() {
        // 确认 thiserror 派生的 Error 可作为 Box<dyn Error> 使用
        let err: AgentError = AgentError::TimedOut;
        let boxed: Box<dyn std::error::Error> = Box::new(err);
        assert!(boxed.to_string().contains("0xP000C005"));
    }
}
