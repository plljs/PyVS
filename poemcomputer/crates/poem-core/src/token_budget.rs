//! PoemAI Token预算自动续写跟踪器模块。
//!
//! 对齐旧实现 `query/tokenBudget.ts` 中的 BudgetTracker 和 checkTokenBudget。
//! 当 token 使用量尚未接近预算上限时决定是否自动续写，同时检测递减收益以避免无效续写。
//!
//! 文件名称：token_budget.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_i18n::t_with_params;
use std::time::Instant;

/// Token 预算续写决策枚举。
///
/// 描述 token 预算检查后的下一步行为。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenBudgetDecision {
    /// 继续续写（可附带 nudge 消息提示模型继续）。
    Continue {
        /// 续写提示消息（可选）。
        nudge_message: Option<String>,
    },
    /// 停止续写（附带原因）。
    Stop {
        /// 停止原因。
        reason: String,
    },
}

/// Token 预算跟踪器结构体。
///
/// 跟踪 token 使用量和续写次数，决定是否自动续写。
/// 对齐旧实现 `query/tokenBudget.ts` 中的 BudgetTracker。
#[derive(Debug, Clone)]
pub struct TokenBudgetTracker {
    /// 续写次数。
    continuation_count: u32,
    /// 上一次续写时的 token 增量。
    last_delta_tokens: u64,
    /// 上一次续写时的全局轮次 token 数。
    last_global_turn_tokens: u64,
    /// 跟踪器创建时间。
    started_at: Instant,
}

/// 完成阈值：当 token 使用量达到预算的 90% 时停止自动续写。
const COMPLETION_THRESHOLD: f64 = 0.9;

/// 递减收益阈值：当连续续写 3 次且增量低于此值时判定为递减收益。
const DIMINISHING_THRESHOLD: u64 = 500;

impl TokenBudgetTracker {
    /// 创建 token 预算跟踪器。
    ///
    /// # 返回值
    /// 返回初始化为零次续写的跟踪器
    pub fn new() -> Self {
        Self {
            continuation_count: 0,
            last_delta_tokens: 0,
            last_global_turn_tokens: 0,
            started_at: Instant::now(),
        }
    }

    /// 检查 token 预算并决定是否续写。
    ///
    /// # 参数
    /// - `self`: 跟踪器对象
    /// - `used`: 当前 turn 已使用 token 数
    /// - `total`: 总预算
    /// - `turn_tokens`: 本轮新增 token 数
    ///
    /// # 返回值
    /// 返回TokenBudgetDecision枚举，Continue表示应继续，Stop表示应停止
    ///
    /// # 功能说明
    /// 递减收益检测：当 `continuation_count >= 3` 且 `delta < 500` 且 `last_delta < 500` 时，
    /// 判定为递减收益，停止续写。
    pub fn check_budget(&mut self, used: u64, total: u64, turn_tokens: u64) -> TokenBudgetDecision {
        // 检查预算是否为零
        if total == 0 {
            return TokenBudgetDecision::Stop {
                reason: t_with_params("tokenBudget.budgetIsZero", &[]),
            };
        }

        let usage_ratio = used as f64 / total as f64;
        let delta_since_last_check = used.saturating_sub(self.last_global_turn_tokens);

        // 检测递减收益。调用方传入本轮增量时优先使用它；否则按 used 的全局增量计算。
        let effective_delta = if turn_tokens == 0 {
            delta_since_last_check
        } else {
            turn_tokens
        };

        // 递减收益检测
        if self.continuation_count >= 3
            && effective_delta < DIMINISHING_THRESHOLD
            && self.last_delta_tokens < DIMINISHING_THRESHOLD
        {
            return TokenBudgetDecision::Stop {
                reason: t_with_params(
                    "tokenBudget.diminishingReturnsDetected",
                    &[
                        ("count", &self.continuation_count.to_string()),
                        ("threshold", &DIMINISHING_THRESHOLD.to_string()),
                    ],
                ),
            };
        }

        // 检查是否达到完成阈值
        if usage_ratio >= COMPLETION_THRESHOLD {
            return if self.continuation_count > 0 {
                let pct = (usage_ratio * 100.0).round() as u64;
                let pct_str = pct.to_string();
                let used_str = used.to_string();
                let total_str = total.to_string();
                TokenBudgetDecision::Stop {
                    reason: t_with_params(
                        "tokenBudget.budgetCompleted",
                        &[
                            ("pct", &pct_str),
                            ("used", &used_str),
                            ("total", &total_str),
                        ],
                    ),
                }
            } else {
                TokenBudgetDecision::Stop {
                    reason: t_with_params("tokenBudget.budgetReachedThreshold", &[]),
                }
            };
        }

        // 记录续写状态
        self.continuation_count += 1;
        self.last_delta_tokens = effective_delta;
        self.last_global_turn_tokens = used;

        TokenBudgetDecision::Continue {
            nudge_message: Some(format_budget_continuation_message(used, total)),
        }
    }

    /// 返回续写次数。
    ///
    /// # 返回值
    /// 返回当前的续写次数
    pub fn continuation_count(&self) -> u32 {
        self.continuation_count
    }

    /// 返回上次续写时的 token 增量。
    ///
    /// # 返回值
    /// 返回上次续写的token增量
    pub fn last_delta_tokens(&self) -> u64 {
        self.last_delta_tokens
    }

    /// 返回跟踪器已运行的秒数。
    ///
    /// # 返回值
    /// 返回已运行的秒数
    pub fn elapsed_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    /// 重置跟踪器状态。
    ///
    /// # 功能说明
    /// 清空所有计数器和时间戳
    pub fn reset(&mut self) {
        self.continuation_count = 0;
        self.last_delta_tokens = 0;
        self.last_global_turn_tokens = 0;
        self.started_at = Instant::now();
    }
}

/// 生成旧 TS `getBudgetContinuationMessage()` 的续写提示。
///
/// # 参数
/// - `used`: 本轮累计 token
/// - `total`: 用户指定预算
///
/// # 返回值
/// 返回续写提示消息字符串
///
/// # 功能说明
/// TS 使用四舍五入百分比和 `Intl.NumberFormat('en-US')` 的千分位显示。
fn format_budget_continuation_message(used: u64, total: u64) -> String {
    let pct = ((used as f64 / total as f64) * 100.0).round() as u64;
    format!(
        "Stopped at {pct}% of token target ({} / {}). Keep working - do not summarize.",
        format_en_us_integer(used),
        format_en_us_integer(total)
    )
}

/// 使用英文区域的整数千分位格式。
///
/// # 参数
/// - `value`: 要格式化的整数值
///
/// # 返回值
/// 返回带千分位分隔符的字符串
fn format_en_us_integer(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);

    // 从后向前遍历数字，每3位添加逗号
    for (index, ch) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            formatted.push(',');
        }
        formatted.push(ch);
    }

    formatted.chars().rev().collect()
}

impl Default for TokenBudgetTracker {
    /// 获取默认值。
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验低于完成阈值会触发续写。
    #[test]
    fn below_threshold_triggers_continuation() {
        let mut tracker = TokenBudgetTracker::new();
        let decision = tracker.check_budget(100, 1000, 50);
        assert!(matches!(
            decision,
            TokenBudgetDecision::Continue {
                nudge_message: Some(_)
            }
        ));
        assert_eq!(tracker.continuation_count(), 1);
    }

    /// 校验续写提示文案对齐 TS `getBudgetContinuationMessage()`。
    #[test]
    fn continuation_message_matches_legacy_ts_format() {
        let mut tracker = TokenBudgetTracker::new();
        let decision = tracker.check_budget(12_345, 1_000_000, 12_345);
        assert_eq!(
            decision,
            TokenBudgetDecision::Continue {
                nudge_message: Some(
                    "Stopped at 1% of token target (12,345 / 1,000,000). Keep working - do not summarize."
                        .to_string()
                )
            }
        );
    }

    /// 校验达到 90% 完成阈值且没有续写历史时停止。
    #[test]
    fn at_threshold_without_continuation_stops() {
        let mut tracker = TokenBudgetTracker::new();
        let decision = tracker.check_budget(900, 1000, 500);
        let expected = t_with_params("tokenBudget.budgetReachedThreshold", &[]);
        assert!(matches!(
            decision,
            TokenBudgetDecision::Stop { reason } if reason == expected
        ));
        assert_eq!(tracker.continuation_count(), 0);
    }

    /// 校验递减收益检测。
    #[test]
    fn diminishing_returns_stops_continuation() {
        let mut tracker = TokenBudgetTracker::new();
        for _ in 0..3 {
            let decision = tracker.check_budget(100, 1000, 100);
            assert!(matches!(
                decision,
                TokenBudgetDecision::Continue {
                    nudge_message: Some(_)
                }
            ));
        }
        let decision = tracker.check_budget(100, 1000, 100);
        let expected = t_with_params(
            "tokenBudget.diminishingReturnsDetected",
            &[("count", "3"), ("threshold", "500")],
        );
        assert!(matches!(
            decision,
            TokenBudgetDecision::Stop { reason } if reason == expected
        ));
    }

    /// 校验高增量不触发递减收益。
    #[test]
    fn high_delta_does_not_trigger_diminishing() {
        let mut tracker = TokenBudgetTracker::new();
        for _ in 0..3 {
            let decision = tracker.check_budget(100, 1000, 2000);
            assert!(matches!(
                decision,
                TokenBudgetDecision::Continue {
                    nudge_message: Some(_)
                }
            ));
        }
        let decision = tracker.check_budget(100, 1000, 2000);
        assert!(matches!(
            decision,
            TokenBudgetDecision::Continue {
                nudge_message: Some(_)
            }
        ));
    }

    /// 校验零预算返回停止。
    #[test]
    fn zero_budget_returns_stop() {
        let mut tracker = TokenBudgetTracker::new();
        let decision = tracker.check_budget(0, 0, 0);
        let expected = t_with_params("tokenBudget.budgetIsZero", &[]);
        assert!(matches!(
            decision,
            TokenBudgetDecision::Stop { reason } if reason == expected
        ));
    }

    /// 校验 Rust 不添加 TS 没有的固定续写次数上限。
    #[test]
    fn continuation_count_has_no_extra_rust_only_cap() {
        let mut tracker = TokenBudgetTracker::new();
        for step in 1..=12 {
            let used = step * 1_000;
            let decision = tracker.check_budget(used, 100_000, 1_000);
            assert!(matches!(
                decision,
                TokenBudgetDecision::Continue {
                    nudge_message: Some(_)
                }
            ));
        }
        assert_eq!(tracker.continuation_count(), 12);
    }

    /// 校验重置清空状态。
    #[test]
    fn reset_clears_state() {
        let mut tracker = TokenBudgetTracker::new();
        tracker.check_budget(100, 1000, 500);
        assert_eq!(tracker.continuation_count(), 1);
        tracker.reset();
        assert_eq!(tracker.continuation_count(), 0);
        assert_eq!(tracker.last_delta_tokens(), 0);
    }

    /// 校验有续写历史后达到完成阈值会停止。
    #[test]
    fn stops_after_continuation_reaches_threshold() {
        let mut tracker = TokenBudgetTracker::new();
        assert!(matches!(
            tracker.check_budget(100, 1000, 100),
            TokenBudgetDecision::Continue {
                nudge_message: Some(_)
            }
        ));

        let decision = tracker.check_budget(900, 1000, 800);
        let expected = t_with_params(
            "tokenBudget.budgetCompleted",
            &[("pct", "90"), ("used", "900"), ("total", "1000")],
        );
        assert!(matches!(
            decision,
            TokenBudgetDecision::Stop { reason } if reason == expected
        ));
    }

    /// 校验续写决策比较。
    #[test]
    fn decision_equality() {
        assert_eq!(
            TokenBudgetDecision::Continue {
                nudge_message: None
            },
            TokenBudgetDecision::Continue {
                nudge_message: None
            }
        );
        assert_eq!(
            TokenBudgetDecision::Stop {
                reason: "a".to_string()
            },
            TokenBudgetDecision::Stop {
                reason: "a".to_string()
            }
        );
        assert_ne!(
            TokenBudgetDecision::Continue {
                nudge_message: None
            },
            TokenBudgetDecision::Stop {
                reason: "a".to_string()
            }
        );
    }

    /// 校验 elapsed_secs 返回合理值。
    #[test]
    fn elapsed_secs_is_reasonable() {
        let tracker = TokenBudgetTracker::new();
        assert!(tracker.elapsed_secs() < 5);
    }
}
