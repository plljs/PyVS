//! PoemAI 查询状态机模块。
//!
//! 管理查询循环的状态转换，对齐旧实现 query.ts 中的状态机逻辑。
//! 包括查询阶段、预算检查、恢复动作等核心功能。
//!
//! 文件名称：state_machine.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::backend::CoreError;
use crate::cancellation::QueryControl;
use crate::constants::MAX_OUTPUT_TOKENS_RECOVERY_LIMIT;
use poem_i18n::{t, t_with_params};

/// 模型停止原因枚举。
///
/// 该枚举对应 Anthropic API 返回的 stop_reason 字段，用于驱动查询循环的后续行为。
/// 与旧实现 query.ts 中的 stop_reason 处理逻辑保持一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// 模型正常结束（end_turn）。
    ///
    /// 表示模型认为对话已完成，不再产生更多内容。
    EndTurn,
    /// 模型输出达到最大 token 限制（max_tokens）。
    ///
    /// 表示模型输出被截断，可能需要恢复或继续。
    MaxTokens,
    /// 模型请求调用工具（tool_use）。
    ///
    /// 表示模型产生了工具调用，需要执行工具并回灌结果。
    ToolUse,
    /// 工具调用轮数达到上限（max_turns_reached）。
    ///
    /// 表示模型已达到工具调用最大轮数限制，需要继续或结束。
    /// 某些代理服务器会返回此 stop_reason 来限制工具调用次数。
    MaxTurnsReached,
    /// 未知停止原因。
    ///
    /// 用于处理 API 返回的非标准 stop_reason 值。
    Unspecified,
    /// 其他未知原因，包含原始字符串。
    Unknown(String),
}

impl StopReason {
    /// 从字符串解析停止原因。
    ///
    /// `s` 是 API 返回的 stop_reason 字符串；返回值是对应的枚举变体。
    /// 该函数只做字符串匹配，不访问外部资源。
    pub fn parse_from(s: &str) -> Self {
        match s {
            "end_turn" | "stop" | "stop_sequence" => StopReason::EndTurn,
            "max_tokens" | "length" => StopReason::MaxTokens,
            "tool_use" | "tool_calls" => StopReason::ToolUse,
            "max_turns_reached" => StopReason::MaxTurnsReached,
            other => StopReason::Unknown(other.to_string()),
        }
    }

    /// 返回停止原因的字符串表示。
    ///
    /// 用于日志和调试输出。
    pub fn as_str(&self) -> &str {
        match self {
            StopReason::EndTurn => "end_turn",
            StopReason::MaxTokens => "max_tokens",
            StopReason::ToolUse => "tool_use",
            StopReason::MaxTurnsReached => "max_turns_reached",
            StopReason::Unspecified => "unspecified",
            StopReason::Unknown(s) => s,
        }
    }

    /// 判断是否为模型正常结束。
    pub fn is_end_turn(&self) -> bool {
        matches!(self, StopReason::EndTurn)
    }

    /// 判断是否为输出截断。
    pub fn is_max_tokens(&self) -> bool {
        matches!(self, StopReason::MaxTokens)
    }

    /// 判断是否为工具调用。
    pub fn is_tool_use(&self) -> bool {
        matches!(self, StopReason::ToolUse)
    }
}

/// 最大输出恢复跟踪器。
///
/// 该结构跟踪 max_output_tokens 恢复的尝试次数，防止无限恢复循环。
/// 与旧实现 query.ts 中的 maxOutputTokensRecoveryCount 状态保持一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaxOutputRecovery {
    /// 已尝试恢复次数。
    pub attempt_count: u32,
    /// 最大恢复次数限制。
    pub max_attempts: u32,
}

impl MaxOutputRecovery {
    /// 创建最大输出恢复跟踪器。
    ///
    /// 返回值初始化为零次尝试，限制为 MAX_OUTPUT_TOKENS_RECOVERY_LIMIT。
    pub fn new() -> Self {
        Self {
            attempt_count: 0,
            max_attempts: MAX_OUTPUT_TOKENS_RECOVERY_LIMIT,
        }
    }

    /// 尝试增加恢复次数。
    ///
    /// 返回值表示是否允许继续恢复（未超过限制）。
    /// 当已达到最大次数时返回 false，调用方应停止恢复。
    pub fn try_increment(&mut self) -> bool {
        if self.attempt_count < self.max_attempts {
            self.attempt_count += 1;
            true
        } else {
            false
        }
    }

    /// 判断是否已达到最大恢复次数。
    pub fn is_exhausted(&self) -> bool {
        self.attempt_count >= self.max_attempts
    }

    /// 重置恢复计数器。
    ///
    /// 在成功完成一轮查询后调用，为下一轮准备。
    pub fn reset(&mut self) {
        self.attempt_count = 0;
    }
}

impl Default for MaxOutputRecovery {
    fn default() -> Self {
        Self::new()
    }
}

/// Prompt 过长错误标识。
///
/// 对应旧实现 query.ts 中的 PROMPT_TOO_LONG_ERROR_MESSAGE 和 isPromptTooLongMessage。
/// 用于检测 API 返回的 prompt 过长错误，触发 compact 后重试。
pub const PROMPT_TOO_LONG_ERROR_MESSAGE: &str = "prompt is too long";

/// 判断错误消息是否为 prompt 过长错误。
///
/// `message` 是 API 返回的错误消息；返回值为 true 表示该错误可以通过 compact 恢复。
/// 该函数只做字符串匹配，不修改任何状态。
pub fn is_prompt_too_long_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains(PROMPT_TOO_LONG_ERROR_MESSAGE)
        || lower.contains("context_length_exceeded")
        || lower.contains("request too large")
}

/// 查询阶段。
///
/// 该枚举描述 query loop 在第一阶段可进入的稳定状态，不启动模型请求、不执行工具。
/// 新增 PromptTooLong 和 MaxOutputRecovery 阶段以支持旧实现 query.ts 中的恢复逻辑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryPhase {
    /// 查询尚未启动。
    Idle,
    /// 查询已经启动，正在接收或处理模型流。
    Running,
    /// 查询因为 token 预算接近上限而需要压缩上下文。
    Compacting,
    /// 查询因为 prompt 过长需要压缩上下文后重试。
    ///
    /// 对应旧实现 query.ts 中的 isPromptTooLongMessage 检测后的 compact 重试流程。
    PromptTooLong,
    /// 查询因为模型输出达到 max_tokens 需要恢复。
    ///
    /// 对应旧实现 query.ts 中的 maxOutputTokensRecovery 逻辑。
    MaxOutputRecovery,
    /// 查询正在执行恢复流程。
    Recovering,
    /// 查询已经正常完成。
    Finished,
    /// 查询已经取消。
    Cancelled,
    /// 查询已经失败。
    Failed {
        /// 失败原因。
        reason: String,
    },
}

impl QueryPhase {
    /// 判断当前阶段是否为终态。
    ///
    /// `self` 是查询阶段；返回值为 `true` 表示状态机不应再接收普通进展事件。
    /// 该函数没有副作用，也不会失败。
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            QueryPhase::Finished | QueryPhase::Cancelled | QueryPhase::Failed { .. }
        )
    }

    /// 判断当前阶段是否为恢复相关阶段。
    ///
    /// 返回值为 `true` 表示状态机正在执行某种恢复流程。
    pub fn is_recovery(&self) -> bool {
        matches!(
            self,
            QueryPhase::Compacting
                | QueryPhase::PromptTooLong
                | QueryPhase::MaxOutputRecovery
                | QueryPhase::Recovering
        )
    }
}

/// 查询预算。
///
/// 该结构用于控制 query loop 的输入、输出和压缩阈值，不估算真实模型 token。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryBudget {
    /// 最大 token 预算。
    pub max_tokens: u64,
    /// 已使用 token 数。
    pub used_tokens: u64,
    /// 触发压缩的剩余 token 阈值。
    pub compact_threshold: u64,
}

impl QueryBudget {
    /// 构造查询预算。
    ///
    /// `max_tokens` 是预算上限；`compact_threshold` 是触发压缩的剩余量。
    /// 返回值会把已使用 token 初始化为零。
    /// 当预算上限为零或压缩阈值大于预算上限时返回 `CoreError::InvalidRequest`。
    pub fn new(max_tokens: u64, compact_threshold: u64) -> Result<Self, CoreError> {
        if max_tokens == 0 {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.budgetMustBePositive"),
            });
        }
        if compact_threshold > max_tokens {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.compactThresholdExceedsBudget"),
            });
        }
        Ok(Self {
            max_tokens,
            used_tokens: 0,
            compact_threshold,
        })
    }

    /// 消耗 token 预算。
    ///
    /// `amount` 是本次新增 token 数；返回值表示预算是否仍可继续。
    /// 当新增后超过预算上限时返回 `CoreError::TimedOut`，用于第一阶段表达预算耗尽。
    pub fn spend(&mut self, amount: u64) -> Result<(), CoreError> {
        let next =
            self.used_tokens
                .checked_add(amount)
                .ok_or_else(|| CoreError::InvalidRequest {
                    reason: t("stateMachine.budgetOverflow"),
                })?;
        if next > self.max_tokens {
            return Err(CoreError::TimedOut {
                reason: t("stateMachine.budgetExhausted"),
            });
        }
        self.used_tokens = next;
        Ok(())
    }

    /// 返回剩余 token 数。
    ///
    /// `self` 是查询预算；返回值是预算上限减去已使用量。
    /// 该函数不修改状态，也不会失败。
    pub fn remaining_tokens(&self) -> u64 {
        self.max_tokens.saturating_sub(self.used_tokens)
    }

    /// 判断是否需要压缩。
    ///
    /// `self` 是查询预算；返回值为 `true` 表示剩余预算已达到压缩阈值。
    /// 该函数只做确定性判断，不执行压缩。
    pub fn should_compact(&self) -> bool {
        self.remaining_tokens() <= self.compact_threshold
    }
}

/// 压缩决策。
///
/// 该结构描述状态机是否需要进入 compact 阶段，以及触发原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactDecision {
    /// 是否需要压缩。
    pub required: bool,
    /// 决策原因。
    pub reason: String,
}

impl CompactDecision {
    /// 根据查询预算生成压缩决策。
    ///
    /// `budget` 是当前预算快照；返回值只描述决策，不修改预算和消息。
    /// 该函数不访问外部资源。
    pub fn from_budget(budget: &QueryBudget) -> Self {
        if budget.should_compact() {
            Self {
                required: true,
                reason: t("stateMachine.budgetReachedCompactThreshold"),
            }
        } else {
            Self {
                required: false,
                reason: t("stateMachine.budgetSufficient"),
            }
        }
    }
}

/// 恢复动作。
///
/// 该枚举表达状态机遇到错误后的下一步，不自动重试真实 provider 或工具。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryAction {
    /// 不需要恢复。
    None,
    /// 可以在内存中重试。
    Retry,
    /// 需要先压缩上下文再继续。
    CompactThenRetry,
    /// 不能恢复，必须终止查询。
    Stop,
}

/// 恢复计划。
///
/// 该结构保存恢复动作和原因，供 UI 或后续真实 query loop 消费。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryPlan {
    /// 恢复动作。
    pub action: RecoveryAction,
    /// 计划原因。
    pub reason: String,
}

impl RecoveryPlan {
    /// 根据错误生成恢复计划。
    ///
    /// `error` 是 core 错误；返回值是第一阶段确定性恢复策略。
    /// 该函数不执行重试、不写 session、不调用外部资源。
    pub fn from_error(error: &CoreError) -> Self {
        match error {
            CoreError::TimedOut { .. } => Self {
                action: RecoveryAction::CompactThenRetry,
                reason: t("stateMachine.compactThenRetry"),
            },
            CoreError::BackendUnavailable { .. } | CoreError::Storage { .. } => Self {
                action: RecoveryAction::Retry,
                reason: t("stateMachine.memoryRetryAllowed"),
            },
            CoreError::Cancelled
            | CoreError::InvalidRequest { .. }
            | CoreError::ToolExecution { .. }
            | CoreError::PermissionDenied { .. } => Self {
                action: RecoveryAction::Stop,
                reason: t("stateMachine.errorNotRecoverable"),
            },
        }
    }
}

/// 查询转换输入。
///
/// 该枚举是 query loop 接收的确定性事件，不包含真实 provider 流和真实工具执行。
/// 新增 StopReason 和 PromptTooLong 事件以支持旧实现 query.ts 中的状态转换。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryTransitionInput {
    /// 启动查询。
    Start {
        /// 查询控制选项。
        control: QueryControl,
    },
    /// 记录模型或工具产生的 token 使用量。
    Spend {
        /// 需要消耗的 token 数。
        tokens: u64,
    },
    /// 模型返回停止原因。
    ///
    /// 对应旧实现 query.ts 中的 stop_reason 处理逻辑。
    StopReason {
        /// 停止原因。
        reason: StopReason,
    },
    /// 检测到 prompt 过长错误。
    ///
    /// 对应旧实现 query.ts 中的 isPromptTooLongMessage 检测。
    PromptTooLong,
    /// 压缩流程完成。
    CompactFinished,
    /// 最大输出恢复完成。
    ///
    /// 对应旧实现 query.ts 中的 maxOutputTokensRecovery 完成。
    MaxOutputRecoveryFinished,
    /// 外部请求取消。
    Cancel,
    /// 查询正常完成。
    Finish,
    /// 查询遇到错误。
    Fail {
        /// core 错误。
        error: CoreError,
    },
}

/// 查询状态机。
///
/// 该结构重建 query loop、transition、budget、compact 和 recovery 的第一阶段核心逻辑。
/// 新增最大输出恢复跟踪和最近停止原因，与旧实现 query.ts 中的状态管理保持一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryStateMachine {
    /// 当前查询阶段。
    phase: QueryPhase,
    /// 当前查询预算。
    budget: QueryBudget,
    /// 最近一次压缩决策。
    compact_decision: CompactDecision,
    /// 最近一次恢复计划。
    recovery_plan: RecoveryPlan,
    /// 最大输出恢复跟踪器。
    max_output_recovery: MaxOutputRecovery,
    /// 最近一次模型停止原因。
    last_stop_reason: Option<StopReason>,
    /// 是否已尝试 reactive compact。
    has_attempted_reactive_compact: bool,
}

impl QueryStateMachine {
    /// 构造查询状态机。
    ///
    /// `budget` 是查询预算；返回值处于 `Idle` 状态。
    /// 该函数不读取配置、不连接模型、不写 transcript。
    pub fn new(budget: QueryBudget) -> Self {
        Self {
            compact_decision: CompactDecision::from_budget(&budget),
            phase: QueryPhase::Idle,
            budget,
            recovery_plan: RecoveryPlan {
                action: RecoveryAction::None,
                reason: t("stateMachine.noErrorYet"),
            },
            max_output_recovery: MaxOutputRecovery::new(),
            last_stop_reason: None,
            has_attempted_reactive_compact: false,
        }
    }

    /// 返回当前阶段。
    ///
    /// `self` 是状态机；返回值是当前阶段引用。
    /// 该函数没有副作用，也不会失败。
    pub fn phase(&self) -> &QueryPhase {
        &self.phase
    }

    /// 返回当前预算。
    ///
    /// `self` 是状态机；返回值是预算引用。
    /// 该函数不会修改预算。
    pub fn budget(&self) -> &QueryBudget {
        &self.budget
    }

    /// 返回最近压缩决策。
    ///
    /// `self` 是状态机；返回值是压缩决策引用。
    /// 该函数不执行压缩。
    pub fn compact_decision(&self) -> &CompactDecision {
        &self.compact_decision
    }

    /// 返回最近恢复计划。
    ///
    /// `self` 是状态机；返回值是恢复计划引用。
    /// 该函数不执行恢复。
    pub fn recovery_plan(&self) -> &RecoveryPlan {
        &self.recovery_plan
    }

    /// 返回最大输出恢复跟踪器。
    ///
    /// `self` 是状态机；返回值是恢复跟踪器引用。
    /// 用于查询当前恢复尝试次数。
    pub fn max_output_recovery(&self) -> &MaxOutputRecovery {
        &self.max_output_recovery
    }

    /// 返回最近一次模型停止原因。
    ///
    /// `self` 是状态机；返回值是停止原因引用（如果存在）。
    /// 用于诊断和日志输出。
    pub fn last_stop_reason(&self) -> Option<&StopReason> {
        self.last_stop_reason.as_ref()
    }

    /// 判断是否已尝试 reactive compact。
    ///
    /// `self` 是状态机；返回值为 true 表示已经尝试过 reactive compact。
    /// 对应旧实现 query.ts 中的 hasAttemptedReactiveCompact 状态。
    pub fn has_attempted_reactive_compact(&self) -> bool {
        self.has_attempted_reactive_compact
    }

    /// 执行一次状态转换。
    ///
    /// `input` 是转换输入；返回值是转换后的查询阶段。
    /// 该函数只修改内存状态，不调用真实模型、真实工具或持久化层。
    pub fn transition(&mut self, input: QueryTransitionInput) -> Result<&QueryPhase, CoreError> {
        if self.phase.is_terminal() {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.terminalCannotTransition"),
            });
        }

        match input {
            QueryTransitionInput::Start { control } => self.start(control)?,
            QueryTransitionInput::Spend { tokens } => self.spend(tokens)?,
            QueryTransitionInput::StopReason { reason } => self.handle_stop_reason(reason)?,
            QueryTransitionInput::PromptTooLong => self.handle_prompt_too_long()?,
            QueryTransitionInput::CompactFinished => self.finish_compact()?,
            QueryTransitionInput::MaxOutputRecoveryFinished => self.finish_max_output_recovery()?,
            QueryTransitionInput::Cancel => {
                self.phase = QueryPhase::Cancelled;
            }
            QueryTransitionInput::Finish => {
                self.phase = QueryPhase::Finished;
            }
            QueryTransitionInput::Fail { error } => self.fail(error),
        }
        Ok(&self.phase)
    }

    /// 启动查询。
    ///
    /// `control` 是取消和超时控制；返回值表示启动是否成功。
    /// 该函数只转换内存状态。
    fn start(&mut self, control: QueryControl) -> Result<(), CoreError> {
        if self.phase != QueryPhase::Idle {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.canOnlyStartFromIdle"),
            });
        }
        if control.cancelled {
            self.phase = QueryPhase::Cancelled;
            return Err(CoreError::Cancelled);
        }
        if control.is_timed_out_before_start() {
            let error = CoreError::TimedOut {
                reason: t("stateMachine.timedOutBeforeStart"),
            };
            self.fail(error.clone());
            return Err(error);
        }
        self.phase = QueryPhase::Running;
        Ok(())
    }

    /// 消耗预算并更新压缩状态。
    ///
    /// `tokens` 是本次消耗量；返回值表示消耗是否成功。
    /// 该函数不估算 token，只使用调用方提供的确定性数值。
    fn spend(&mut self, tokens: u64) -> Result<(), CoreError> {
        if self.phase != QueryPhase::Running {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.onlyRunningCanConsumeBudget"),
            });
        }
        if let Err(error) = self.budget.spend(tokens) {
            self.fail(error.clone());
            return Err(error);
        }
        self.compact_decision = CompactDecision::from_budget(&self.budget);
        if self.compact_decision.required {
            self.phase = QueryPhase::Compacting;
        }
        Ok(())
    }

    /// 完成压缩阶段。
    ///
    /// 返回值表示压缩阶段是否可以结束。
    /// 第一阶段不改写消息，只把阶段恢复为 Running。
    fn finish_compact(&mut self) -> Result<(), CoreError> {
        if !self.phase.is_recovery() {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.onlyRecoveryCanCompleteCompact"),
            });
        }
        self.compact_decision = CompactDecision {
            required: false,
            reason: t("stateMachine.compactPhaseComplete"),
        };
        self.recovery_plan = RecoveryPlan {
            action: RecoveryAction::None,
            reason: t("stateMachine.recoveryPlanCleared"),
        };
        // 如果是从 PromptTooLong 状态完成压缩，重置 reactive compact 标记
        if self.phase == QueryPhase::PromptTooLong {
            self.has_attempted_reactive_compact = true;
        }
        self.phase = QueryPhase::Running;
        Ok(())
    }

    /// 处理模型停止原因。
    ///
    /// `reason` 是模型返回的停止原因；返回值表示状态转换是否成功。
    /// 该函数根据停止原因决定后续行为：
    /// - EndTurn: 查询正常完成
    /// - MaxTokens: 尝试最大输出恢复
    /// - ToolUse: 继续运行（工具循环由 real_loop 处理）
    fn handle_stop_reason(&mut self, reason: StopReason) -> Result<(), CoreError> {
        self.last_stop_reason = Some(reason.clone());
        match reason {
            StopReason::EndTurn => {
                // 模型正常结束，查询完成
                self.phase = QueryPhase::Finished;
            }
            StopReason::MaxTokens => {
                // 模型输出达到最大 token 限制，尝试恢复
                if self.max_output_recovery.try_increment() {
                    self.phase = QueryPhase::MaxOutputRecovery;
                } else {
                    // 恢复次数已用尽，查询失败
                    self.phase = QueryPhase::Failed {
                        reason: t_with_params(
                            "core.state.maxOutputRecoveryFailed",
                            &[(
                                "attempts",
                                &self.max_output_recovery.max_attempts.to_string(),
                            )],
                        ),
                    };
                }
            }
            StopReason::ToolUse => {
                // 模型请求工具调用，保持 Running 状态
                // 工具循环由 real_loop 处理
            }
            StopReason::MaxTurnsReached => {
                // 工具调用轮数达到上限，自动继续
                // 实际处理逻辑在 real_loop 中，这里保持 Running 状态
            }
            StopReason::Unspecified => {
                // 未指定停止原因，保持 Running 状态
            }
            StopReason::Unknown(s) => {
                // 未知停止原因，记录但继续
                self.last_stop_reason = Some(StopReason::Unknown(s));
            }
        }
        Ok(())
    }

    /// 处理 prompt 过长错误。
    ///
    /// 返回值表示状态转换是否成功。
    /// 该函数将状态切换到 PromptTooLong，等待 compact 完成后重试。
    fn handle_prompt_too_long(&mut self) -> Result<(), CoreError> {
        if self.phase != QueryPhase::Running {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.onlyRunningCanHandlePromptTooLong"),
            });
        }
        self.compact_decision = CompactDecision {
            required: true,
            reason: t("stateMachine.promptTooLongNeedsCompact"),
        };
        self.recovery_plan = RecoveryPlan {
            action: RecoveryAction::CompactThenRetry,
            reason: t("stateMachine.promptTooLongCompactRetry"),
        };
        self.phase = QueryPhase::PromptTooLong;
        Ok(())
    }

    /// 完成最大输出恢复。
    ///
    /// 返回值表示恢复是否成功。
    /// 该函数将状态恢复为 Running，继续查询循环。
    fn finish_max_output_recovery(&mut self) -> Result<(), CoreError> {
        if self.phase != QueryPhase::MaxOutputRecovery {
            return Err(CoreError::InvalidRequest {
                reason: t("stateMachine.onlyMaxOutputRecoveryCanComplete"),
            });
        }
        self.phase = QueryPhase::Running;
        Ok(())
    }

    /// 处理失败并生成恢复计划。
    ///
    /// `error` 是 core 错误；该函数根据错误类型更新状态和恢复计划。
    /// 第一阶段不会自动执行恢复动作。
    fn fail(&mut self, error: CoreError) {
        self.recovery_plan = RecoveryPlan::from_error(&error);
        self.phase = match self.recovery_plan.action {
            RecoveryAction::Retry | RecoveryAction::CompactThenRetry => QueryPhase::Recovering,
            RecoveryAction::None | RecoveryAction::Stop => QueryPhase::Failed {
                reason: error.to_string(),
            },
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_OUTPUT_TOKENS_RECOVERY_LIMIT, MaxOutputRecovery, QueryBudget, QueryPhase,
        QueryStateMachine, QueryTransitionInput, RecoveryAction, RecoveryPlan, StopReason,
        is_prompt_too_long_message,
    };
    use crate::backend::CoreError;
    use crate::cancellation::QueryControl;
    use std::time::Duration;

    /// 校验查询可以从启动到完成。
    ///
    /// 输入是合法预算和启动、消耗、完成事件；返回值必须进入 Finished。
    /// 测试不调用 provider，也不执行工具。
    #[test]
    fn state_machine_finishes_successfully() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::Spend { tokens: 20 })
            .unwrap();
        machine.transition(QueryTransitionInput::Finish).unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Finished);
    }

    /// 校验预算达到阈值会进入压缩阶段。
    ///
    /// 输入是剩余预算等于阈值的消耗；返回值必须进入 Compacting。
    /// 测试不改写消息内容。
    #[test]
    fn budget_threshold_enters_compacting() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::Spend { tokens: 90 })
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Compacting);
        assert!(machine.compact_decision().required);
    }

    /// 校验压缩完成后回到运行阶段。
    ///
    /// 输入是进入 Compacting 后的完成压缩事件；返回值必须回到 Running。
    /// 测试不执行真实压缩。
    #[test]
    fn compact_finished_returns_to_running() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::Spend { tokens: 90 })
            .unwrap();
        machine
            .transition(QueryTransitionInput::CompactFinished)
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Running);
    }

    /// 校验取消控制会进入取消阶段。
    ///
    /// 输入是启动前取消；返回值必须是 `CoreError::Cancelled` 并停在 Cancelled。
    /// 测试没有后台任务。
    #[test]
    fn cancelled_start_enters_cancelled() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        assert_eq!(
            machine.transition(QueryTransitionInput::Start {
                control: QueryControl::cancelled(),
            }),
            Err(CoreError::Cancelled)
        );
        assert_eq!(machine.phase(), &QueryPhase::Cancelled);
    }

    /// 校验零时长超时会生成恢复计划。
    ///
    /// 输入是开始前零超时；返回值必须进入 Recovering 并建议压缩后重试。
    /// 测试不读取系统时钟。
    #[test]
    fn timeout_start_creates_recovery_plan() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        assert!(
            machine
                .transition(QueryTransitionInput::Start {
                    control: QueryControl::with_timeout(Duration::ZERO),
                })
                .is_err()
        );
        assert_eq!(machine.phase(), &QueryPhase::Recovering);
        assert_eq!(
            machine.recovery_plan().action,
            RecoveryAction::CompactThenRetry
        );
    }

    /// 校验不可恢复错误会进入失败终态。
    ///
    /// 输入是权限拒绝错误；返回值必须进入 Failed。
    /// 测试不触发 UI 权限弹窗。
    #[test]
    fn permission_error_stops_recovery() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::Fail {
                error: CoreError::PermissionDenied {
                    reason: "deny".to_string(),
                },
            })
            .unwrap();
        assert!(matches!(machine.phase(), QueryPhase::Failed { .. }));
    }

    /// 校验恢复计划对存储错误允许内存重试。
    ///
    /// 输入是存储错误；返回值必须是 Retry。
    /// 测试不写磁盘。
    #[test]
    fn storage_error_can_retry() {
        let plan = RecoveryPlan::from_error(&CoreError::Storage {
            reason: "memory capacity".to_string(),
        });
        assert_eq!(plan.action, RecoveryAction::Retry);
    }

    /// 校验终态不能继续转换。
    ///
    /// 输入是完成后的再次取消；返回值必须是错误。
    /// 测试保证状态机终态边界稳定。
    #[test]
    fn terminal_state_rejects_more_inputs() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine.transition(QueryTransitionInput::Finish).unwrap();
        assert!(machine.transition(QueryTransitionInput::Cancel).is_err());
    }

    /// 校验 EndTurn 停止原因会进入 Finished 状态。
    ///
    /// 输入是 EndTurn 停止原因；返回值必须进入 Finished。
    /// 测试对应旧实现 query.ts 中的 end_turn 处理。
    #[test]
    fn stop_reason_end_turn_enters_finished() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::StopReason {
                reason: StopReason::EndTurn,
            })
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Finished);
        assert_eq!(machine.last_stop_reason(), Some(&StopReason::EndTurn));
    }

    /// 校验 MaxTokens 停止原因会进入 MaxOutputRecovery 状态。
    ///
    /// 输入是 MaxTokens 停止原因；返回值必须进入 MaxOutputRecovery。
    /// 测试对应旧实现 query.ts 中的 max_output_tokens 恢复逻辑。
    #[test]
    fn stop_reason_max_tokens_enters_recovery() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::StopReason {
                reason: StopReason::MaxTokens,
            })
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::MaxOutputRecovery);
        assert_eq!(machine.max_output_recovery().attempt_count, 1);
    }

    /// 校验 MaxTokens 恢复次数用尽会进入 Failed 状态。
    ///
    /// 输入是超过 MAX_OUTPUT_TOKENS_RECOVERY_LIMIT 次的 MaxTokens 停止原因；返回值必须进入 Failed。
    /// 测试对应旧实现 query.ts 中的 MAX_OUTPUT_TOKENS_RECOVERY_LIMIT = 3。
    #[test]
    fn stop_reason_max_tokens_exhausted_enters_failed() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        // 尝试恢复 MAX_OUTPUT_TOKENS_RECOVERY_LIMIT 次
        for _ in 0..MAX_OUTPUT_TOKENS_RECOVERY_LIMIT {
            machine
                .transition(QueryTransitionInput::StopReason {
                    reason: StopReason::MaxTokens,
                })
                .unwrap();
            assert_eq!(machine.phase(), &QueryPhase::MaxOutputRecovery);
            machine
                .transition(QueryTransitionInput::MaxOutputRecoveryFinished)
                .unwrap();
            assert_eq!(machine.phase(), &QueryPhase::Running);
        }
        // 第 MAX_OUTPUT_TOKENS_RECOVERY_LIMIT + 1 次应该失败
        machine
            .transition(QueryTransitionInput::StopReason {
                reason: StopReason::MaxTokens,
            })
            .unwrap();
        assert!(matches!(machine.phase(), QueryPhase::Failed { .. }));
    }

    /// 校验 ToolUse 停止原因会保持 Running 状态。
    ///
    /// 输入是 ToolUse 停止原因；返回值必须保持 Running。
    /// 测试对应旧实现 query.ts 中的 tool_use 处理。
    #[test]
    fn stop_reason_tool_use_stays_running() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::StopReason {
                reason: StopReason::ToolUse,
            })
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Running);
        assert_eq!(machine.last_stop_reason(), Some(&StopReason::ToolUse));
    }

    /// 校验 PromptTooLong 会进入 PromptTooLong 状态。
    ///
    /// 输入是 PromptTooLong 事件；返回值必须进入 PromptTooLong。
    /// 测试对应旧实现 query.ts 中的 isPromptTooLongMessage 检测。
    #[test]
    fn prompt_too_long_enters_prompt_too_long_state() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::PromptTooLong)
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::PromptTooLong);
        assert!(machine.compact_decision().required);
        assert_eq!(
            machine.recovery_plan().action,
            RecoveryAction::CompactThenRetry
        );
    }

    /// 校验 PromptTooLong 压缩完成后回到 Running 并设置 reactive compact 标记。
    ///
    /// 输入是 PromptTooLong 后的 CompactFinished；返回值必须回到 Running。
    /// 测试对应旧实现 query.ts 中的 hasAttemptedReactiveCompact 状态。
    #[test]
    fn prompt_too_long_compact_resets_reactive_compact() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::PromptTooLong)
            .unwrap();
        assert!(!machine.has_attempted_reactive_compact());
        machine
            .transition(QueryTransitionInput::CompactFinished)
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Running);
        assert!(machine.has_attempted_reactive_compact());
    }

    /// 校验 MaxOutputRecovery 完成后回到 Running 状态。
    ///
    /// 输入是 MaxOutputRecoveryFinished；返回值必须回到 Running。
    /// 测试对应旧实现 query.ts 中的 maxOutputTokensRecovery 完成。
    #[test]
    fn max_output_recovery_finished_returns_to_running() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::StopReason {
                reason: StopReason::MaxTokens,
            })
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::MaxOutputRecovery);
        machine
            .transition(QueryTransitionInput::MaxOutputRecoveryFinished)
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Running);
    }

    /// 校验 MaxOutputRecovery 跟踪器正确计数。
    ///
    /// 输入是多次 MaxTokens 停止原因；返回值必须正确递增计数器。
    /// 测试不调用真实 provider。
    #[test]
    fn max_output_recovery_tracker_counts_correctly() {
        let mut recovery = MaxOutputRecovery::new();
        assert_eq!(recovery.attempt_count, 0);
        assert!(!recovery.is_exhausted());
        assert!(recovery.try_increment());
        assert_eq!(recovery.attempt_count, 1);
        assert!(recovery.try_increment());
        assert_eq!(recovery.attempt_count, 2);
        assert!(recovery.try_increment());
        assert_eq!(recovery.attempt_count, 3);
        assert!(recovery.is_exhausted());
        assert!(!recovery.try_increment());
        recovery.reset();
        assert_eq!(recovery.attempt_count, 0);
        assert!(!recovery.is_exhausted());
    }

    /// 校验 is_prompt_too_long_message 正确识别 prompt 过长错误。
    ///
    /// 输入是各种错误消息；返回值必须正确匹配。
    /// 测试对应旧实现 query.ts 中的 isPromptTooLongMessage 函数。
    #[test]
    fn prompt_too_long_message_detection() {
        assert!(is_prompt_too_long_message("prompt is too long"));
        assert!(is_prompt_too_long_message("Prompt is too long for model"));
        assert!(is_prompt_too_long_message("context_length_exceeded"));
        assert!(is_prompt_too_long_message("Request too large"));
        assert!(!is_prompt_too_long_message("rate limit exceeded"));
        assert!(!is_prompt_too_long_message("internal server error"));
    }

    /// 校验 StopReason 从字符串正确解析。
    ///
    /// 输入是 API 返回的 stop_reason 字符串；返回值必须是对应的枚举变体。
    /// 测试对应旧实现 query.ts 中的 stop_reason 处理。
    #[test]
    fn stop_reason_parse_from() {
        assert_eq!(StopReason::parse_from("end_turn"), StopReason::EndTurn);
        assert_eq!(StopReason::parse_from("max_tokens"), StopReason::MaxTokens);
        assert_eq!(StopReason::parse_from("tool_use"), StopReason::ToolUse);
        assert!(matches!(
            StopReason::parse_from("other"),
            StopReason::Unknown(s) if s == "other"
        ));
    }

    /// 校验 QueryPhase 的 is_recovery 方法。
    ///
    /// 输入是各种查询阶段；返回值必须正确标识恢复相关阶段。
    #[test]
    fn query_phase_is_recovery() {
        assert!(!QueryPhase::Idle.is_recovery());
        assert!(!QueryPhase::Running.is_recovery());
        assert!(QueryPhase::Compacting.is_recovery());
        assert!(QueryPhase::PromptTooLong.is_recovery());
        assert!(QueryPhase::MaxOutputRecovery.is_recovery());
        assert!(QueryPhase::Recovering.is_recovery());
        assert!(!QueryPhase::Finished.is_recovery());
        assert!(!QueryPhase::Cancelled.is_recovery());
        assert!(
            !QueryPhase::Failed {
                reason: "".to_string()
            }
            .is_recovery()
        );
    }

    /// 校验 QueryBudget 零预算会被拒绝。
    ///
    /// 输入是零预算；返回值必须是错误。
    #[test]
    fn zero_budget_is_rejected() {
        assert!(QueryBudget::new(0, 0).is_err());
    }

    /// 校验压缩阈值大于预算会被拒绝。
    ///
    /// 输入是阈值大于预算；返回值必须是错误。
    #[test]
    fn compact_threshold_exceeds_budget_is_rejected() {
        assert!(QueryBudget::new(100, 200).is_err());
    }

    /// 校验预算消耗后剩余量正确。
    ///
    /// 输入是消耗 60 token；返回值剩余 40。
    #[test]
    fn budget_remaining_after_spend() {
        let mut budget = QueryBudget::new(100, 10).unwrap();
        budget.spend(60).unwrap();
        assert_eq!(budget.remaining_tokens(), 40);
    }

    /// 校验预算溢出会被拒绝。
    ///
    /// 输入是超过预算的消耗；返回值必须是错误。
    #[test]
    fn budget_overflow_is_rejected() {
        let mut budget = QueryBudget::new(100, 10).unwrap();
        assert!(budget.spend(200).is_err());
    }

    /// 校验 CompactDecision 从预算生成。
    ///
    /// 输入是剩余预算低于阈值；返回值必须要求压缩。
    #[test]
    fn compact_decision_from_low_budget() {
        let budget = QueryBudget::new(100, 20).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::Spend { tokens: 85 })
            .unwrap();
        assert!(machine.compact_decision().required);
    }

    /// 校验 RecoveryPlan 对超时错误建议压缩后重试。
    ///
    /// 输入是超时错误；返回值必须是 CompactThenRetry。
    #[test]
    fn recovery_plan_for_timeout() {
        let plan = RecoveryPlan::from_error(&CoreError::TimedOut {
            reason: "timeout".to_string(),
        });
        assert_eq!(plan.action, RecoveryAction::CompactThenRetry);
    }

    /// 校验 RecoveryPlan 对取消错误建议停止。
    ///
    /// 输入是取消错误；返回值必须是 Stop。
    #[test]
    fn recovery_plan_for_cancel() {
        let plan = RecoveryPlan::from_error(&CoreError::Cancelled);
        assert_eq!(plan.action, RecoveryAction::Stop);
    }

    /// 校验 RecoveryPlan 对后端不可用错误建议重试。
    ///
    /// 输入是后端不可用错误；返回值必须是 Retry。
    #[test]
    fn recovery_plan_for_backend_unavailable() {
        let plan = RecoveryPlan::from_error(&CoreError::BackendUnavailable {
            reason: "down".to_string(),
        });
        assert_eq!(plan.action, RecoveryAction::Retry);
    }

    /// 校验 Unknown 停止原因不会改变阶段。
    ///
    /// 输入是未知停止原因；返回值必须保持 Running。
    #[test]
    fn unknown_stop_reason_stays_running() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        machine
            .transition(QueryTransitionInput::StopReason {
                reason: StopReason::Unknown("custom".to_string()),
            })
            .unwrap();
        assert_eq!(machine.phase(), &QueryPhase::Running);
    }

    /// 校验 QueryPhase::is_terminal 正确标识终态。
    #[test]
    fn query_phase_is_terminal() {
        assert!(!QueryPhase::Idle.is_terminal());
        assert!(!QueryPhase::Running.is_terminal());
        assert!(QueryPhase::Finished.is_terminal());
        assert!(QueryPhase::Cancelled.is_terminal());
        assert!(
            QueryPhase::Failed {
                reason: "".to_string()
            }
            .is_terminal()
        );
    }

    /// 校验从非 Idle 状态启动会被拒绝。
    ///
    /// 输入是 Running 状态下的再次启动；返回值必须是错误。
    #[test]
    fn double_start_is_rejected() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        machine
            .transition(QueryTransitionInput::Start {
                control: QueryControl::default(),
            })
            .unwrap();
        assert!(
            machine
                .transition(QueryTransitionInput::Start {
                    control: QueryControl::default(),
                })
                .is_err()
        );
    }

    /// 校验从非 Running 状态消耗预算会被拒绝。
    ///
    /// 输入是 Idle 状态下的消耗；返回值必须是错误。
    #[test]
    fn spend_from_idle_is_rejected() {
        let budget = QueryBudget::new(100, 10).unwrap();
        let mut machine = QueryStateMachine::new(budget);
        assert!(
            machine
                .transition(QueryTransitionInput::Spend { tokens: 10 })
                .is_err()
        );
    }
}
