//! PoemAI 查询取消和超时控制模块。
//!
//! 提供查询取消、超时和AbortController功能，支持跨线程取消信号传递。
//!
//! 文件名称：cancellation.rs
//! 作者：JensenLi
//! 时间：2026/6

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 查询控制选项结构体。
///
/// 该结构用于表达取消和超时语义。
#[derive(Debug, Clone, Default)]
pub struct QueryControl {
    /// 是否在开始前取消查询。
    pub cancelled: bool,
    /// 查询开始前允许的超时时间；零时长表示已经超时。
    pub timeout: Option<Duration>,
    /// 运行中取消令牌。
    pub cancellation_token: CancellationToken,
    /// 调用方基于共享预算预留计算出的本轮最大输出 token。
    pub max_output_tokens_override: Option<usize>,
    /// 跨 Agent、Skill 与 MCP 边界保持稳定的逻辑上下文 ID。
    pub context_id: Option<String>,
}

impl QueryControl {
    /// 构造已取消的控制选项。
    ///
    /// # 返回值
    /// 返回已标记为取消的QueryControl实例
    pub fn cancelled() -> Self {
        Self {
            cancelled: true,
            timeout: None,
            cancellation_token: CancellationToken::cancelled(),
            max_output_tokens_override: None,
            context_id: None,
        }
    }

    /// 构造带超时的控制选项。
    ///
    /// # 参数
    /// - `timeout`: 超时时间
    ///
    /// # 返回值
    /// 返回带超时的QueryControl实例
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            cancelled: false,
            timeout: Some(timeout),
            cancellation_token: CancellationToken::new(),
            max_output_tokens_override: None,
            context_id: None,
        }
    }

    /// 使用已有取消令牌构造控制选项。
    ///
    /// # 参数
    /// - `token`: 取消令牌
    ///
    /// # 返回值
    /// 返回绑定取消令牌的QueryControl实例
    pub fn with_cancellation_token(token: CancellationToken) -> Self {
        Self {
            cancelled: token.is_cancelled(),
            timeout: None,
            cancellation_token: token,
            max_output_tokens_override: None,
            context_id: None,
        }
    }

    pub fn with_max_output_tokens_override(mut self, max_output_tokens: usize) -> Self {
        self.max_output_tokens_override = Some(max_output_tokens);
        self
    }

    pub fn with_context_id(mut self, context_id: impl Into<String>) -> Self {
        self.context_id = Some(context_id.into());
        self
    }

    /// 判断请求是否已经超时。
    ///
    /// # 返回值
    /// 如果超时时间为0返回true，否则返回false
    pub fn is_timed_out_before_start(&self) -> bool {
        self.timeout == Some(Duration::ZERO)
    }

    /// 判断查询是否已经被取消。
    ///
    /// # 返回值
    /// 如果已取消返回true，否则返回false
    pub fn is_cancelled(&self) -> bool {
        self.cancelled || self.cancellation_token.is_cancelled()
    }
}

impl PartialEq for QueryControl {
    /// 判断两个QueryControl是否相等。
    fn eq(&self, other: &Self) -> bool {
        self.cancelled == other.cancelled
            && self.timeout == other.timeout
            && self.cancellation_token == other.cancellation_token
            && self.max_output_tokens_override == other.max_output_tokens_override
            && self.context_id == other.context_id
    }
}

impl Eq for QueryControl {}

/// 可取消的信号结构体。
///
/// 对应 TS 的 AbortSignal，支持跨线程取消。
/// 子令牌支持独立取消：当父令牌取消时子令牌也会取消，
/// 但子令牌可以独立于父令牌被取消。
#[derive(Debug, Clone)]
pub struct CancellationToken {
    /// 自身取消标志。
    cancelled: Arc<AtomicBool>,
    /// 所有父级或组合源的取消标志。
    linked: Arc<Vec<Arc<AtomicBool>>>,
    /// 取消原因：首个写入者生效，供上层区分"用户取消"和"超时取消"。
    reason: Arc<std::sync::Mutex<Option<CancelReason>>>,
    /// 所有父级/组合源的原因槽，用于子令牌继承原因。
    parent_reasons: Arc<Vec<Arc<std::sync::Mutex<Option<CancelReason>>>>>,
}

/// 取消原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// 用户主动取消。
    User,
    /// 因长时间没有进展而被系统超时取消。
    Timeout,
}

impl CancellationToken {
    /// 创建新的取消令牌。
    ///
    /// # 返回值
    /// 返回未取消的CancellationToken实例
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            linked: Arc::new(Vec::new()),
            reason: Arc::new(std::sync::Mutex::new(None)),
            parent_reasons: Arc::new(Vec::new()),
        }
    }

    /// 创建已取消的令牌。
    ///
    /// # 返回值
    /// 返回已取消的CancellationToken实例
    pub fn cancelled() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(true)),
            linked: Arc::new(Vec::new()),
            reason: Arc::new(std::sync::Mutex::new(Some(CancelReason::User))),
            parent_reasons: Arc::new(Vec::new()),
        }
    }

    /// 请求取消。
    ///
    /// # 功能说明
    /// 将取消标志设置为true
    pub fn cancel(&self) {
        self.cancel_with(CancelReason::User);
    }

    /// 带原因地请求取消；首个原因生效，后续不覆盖。
    pub fn cancel_with(&self, reason: CancelReason) {
        if let Ok(mut slot) = self.reason.lock() {
            if slot.is_none() {
                *slot = Some(reason);
            }
        }
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// 返回取消原因；未取消返回 None。子令牌继承最近一个已设置原因的父层。
    pub fn cancel_reason(&self) -> Option<CancelReason> {
        if let Ok(slot) = self.reason.lock() {
            if slot.is_some() {
                return *slot;
            }
        }
        for parent in self.parent_reasons.iter() {
            if let Ok(slot) = parent.lock() {
                if slot.is_some() {
                    return *slot;
                }
            }
        }
        None
    }

    /// 检查是否已取消。
    ///
    /// # 返回值
    /// 如果自身已取消或父令牌已取消，则返回true
    pub fn is_cancelled(&self) -> bool {
        // 检查自身是否已取消
        if self.cancelled.load(Ordering::SeqCst) {
            return true;
        }
        self.linked.iter().any(|flag| flag.load(Ordering::SeqCst))
    }

    /// 创建子令牌。
    ///
    /// # 返回值
    /// 返回子令牌，子令牌在父令牌取消时也会取消
    ///
    /// # 功能说明
    /// 子令牌在父令牌取消时也会取消，但子令牌可以独立取消而不影响父令牌。
    pub fn child_token(&self) -> Self {
        let mut linked = Vec::with_capacity(self.linked.len() + 1);
        linked.push(self.cancelled.clone());
        linked.extend(self.linked.iter().cloned());
        let mut parents = Vec::with_capacity(self.parent_reasons.len() + 1);
        parents.push(self.reason.clone());
        parents.extend(self.parent_reasons.iter().cloned());
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            linked: Arc::new(linked),
            reason: Arc::new(std::sync::Mutex::new(None)),
            parent_reasons: Arc::new(parents),
        }
    }

    /// 创建子令牌并绑定到当前令牌的父令牌。
    ///
    /// # 返回值
    /// 返回兄弟令牌
    ///
    /// # 功能说明
    /// 用于创建兄弟令牌：共享同一父令牌，但独立取消。
    pub fn sibling_token(&self) -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            linked: self.linked.clone(),
            reason: Arc::new(std::sync::Mutex::new(None)),
            parent_reasons: self.parent_reasons.clone(),
        }
    }
}

impl PartialEq for CancellationToken {
    /// 判断两个CancellationToken是否相等（基于取消状态）。
    fn eq(&self, other: &Self) -> bool {
        self.is_cancelled() == other.is_cancelled()
    }
}

impl Eq for CancellationToken {}

impl Default for CancellationToken {
    /// 获取默认值（未取消的令牌）。
    fn default() -> Self {
        Self::new()
    }
}

/// AbortController结构体。
///
/// 对应 TS 的 AbortController，用于管理取消信号。
#[derive(Debug)]
pub struct AbortController {
    /// 取消令牌。
    token: CancellationToken,
}

impl AbortController {
    /// 创建新的 AbortController。
    ///
    /// # 返回值
    /// 返回AbortController实例
    pub fn new() -> Self {
        Self {
            token: CancellationToken::new(),
        }
    }

    /// 获取取消令牌。
    ///
    /// # 返回值
    /// 返回取消令牌的克隆
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// 请求取消。
    ///
    /// # 功能说明
    /// 调用内部令牌的取消方法
    pub fn abort(&self) {
        self.token.cancel();
    }

    /// 检查是否已取消。
    ///
    /// # 返回值
    /// 如果已取消返回true，否则返回false
    pub fn is_aborted(&self) -> bool {
        self.token.is_cancelled()
    }
}

impl Default for AbortController {
    /// 获取默认值。
    fn default() -> Self {
        Self::new()
    }
}

/// 合并多个取消信号。
///
/// # 参数
/// - `signals`: 取消信号列表
///
/// # 返回值
/// 返回合并后的令牌，会在任一源信号取消时自动取消
///
/// # 功能说明
/// 返回的令牌直接共享源信号标志，不创建后台轮询线程。
pub fn combine_signals(signals: Vec<CancellationToken>) -> CancellationToken {
    let mut linked = Vec::new();
    let mut parents = Vec::new();
    for signal in signals {
        linked.push(signal.cancelled);
        linked.extend(signal.linked.iter().cloned());
        parents.push(signal.reason);
        parents.extend(signal.parent_reasons.iter().cloned());
    }
    CancellationToken {
        cancelled: Arc::new(AtomicBool::new(false)),
        linked: Arc::new(linked),
        reason: Arc::new(std::sync::Mutex::new(None)),
        parent_reasons: Arc::new(parents),
    }
}

/// 创建 AbortController。
///
/// # 返回值
/// 返回新的AbortController实例
pub fn create_abort_controller() -> AbortController {
    AbortController::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_timeout_is_timed_out() {
        let control = QueryControl::with_timeout(Duration::ZERO);
        assert!(control.is_timed_out_before_start());
    }

    #[test]
    fn cancellation_token_basic() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn abort_controller_basic() {
        let controller = AbortController::new();
        assert!(!controller.is_aborted());
        controller.abort();
        assert!(controller.is_aborted());
        assert!(controller.token().is_cancelled());
    }

    #[test]
    fn combine_signals() {
        let token1 = CancellationToken::new();
        let token2 = CancellationToken::new();
        let combined = super::combine_signals(vec![token1.clone(), token2.clone()]);
        assert!(!combined.is_cancelled());
        token1.cancel();
        assert!(combined.is_cancelled());
    }

    #[test]
    fn cancelled_token_is_cancelled() {
        let token = CancellationToken::cancelled();
        assert!(token.is_cancelled());
    }

    #[test]
    fn child_token_shares_parent_state() {
        let parent = CancellationToken::new();
        let child = parent.child_token();
        assert!(!child.is_cancelled());
        parent.cancel();
        assert!(child.is_cancelled());
    }

    #[test]
    fn nested_child_observes_root_cancellation() {
        let root = CancellationToken::new();
        let child = root.child_token();
        let grandchild = child.child_token();
        root.cancel();
        assert!(grandchild.is_cancelled());
    }

    #[test]
    fn combined_token_observes_linked_ancestor_without_polling() {
        let root = CancellationToken::new();
        let child = root.child_token();
        let combined = super::combine_signals(vec![child]);
        root.cancel();
        assert!(combined.is_cancelled());
    }

    #[test]
    fn query_control_default_not_cancelled() {
        let control = QueryControl::default();
        assert!(!control.cancelled);
        assert!(!control.is_cancelled());
        assert!(!control.is_timed_out_before_start());
    }

    #[test]
    fn query_control_cancelled() {
        let control = QueryControl::cancelled();
        assert!(control.cancelled);
        assert!(control.is_cancelled());
    }

    #[test]
    fn query_control_observes_runtime_cancellation_token() {
        let token = CancellationToken::new();
        let control = QueryControl::with_cancellation_token(token.clone());
        assert!(!control.is_cancelled());
        token.cancel();
        assert!(control.is_cancelled());
    }

    #[test]
    fn cancellation_token_equality_uses_observable_state() {
        let token_a = CancellationToken::new();
        let token_b = CancellationToken::new();
        assert_eq!(token_a, token_b);
        token_a.cancel();
        assert_ne!(token_a, token_b);
        token_b.cancel();
        assert_eq!(token_a, token_b);
    }

    #[test]
    fn query_control_equality_uses_control_fields_and_token_state() {
        let token_a = CancellationToken::new();
        let token_b = CancellationToken::new();
        let control_a = QueryControl::with_cancellation_token(token_a.clone());
        let control_b = QueryControl::with_cancellation_token(token_b.clone());
        assert_eq!(control_a, control_b);
        token_a.cancel();
        assert_ne!(control_a, control_b);

        let timed_a = QueryControl::with_timeout(Duration::from_secs(1));
        let timed_b = QueryControl::with_timeout(Duration::from_secs(2));
        assert_ne!(timed_a, timed_b);
    }

    #[test]
    fn create_abort_controller_returns_new() {
        let controller = create_abort_controller();
        assert!(!controller.is_aborted());
    }

    #[test]
    fn cancel_reason_defaults_to_user_and_first_reason_wins() {
        let token = CancellationToken::new();
        assert_eq!(token.cancel_reason(), None);
        token.cancel();
        assert_eq!(token.cancel_reason(), Some(CancelReason::User));
        token.cancel_with(CancelReason::Timeout);
        assert_eq!(token.cancel_reason(), Some(CancelReason::User));

        let timed = CancellationToken::new();
        timed.cancel_with(CancelReason::Timeout);
        assert!(timed.is_cancelled());
        assert_eq!(timed.cancel_reason(), Some(CancelReason::Timeout));
    }

    #[test]
    fn child_and_combined_tokens_inherit_parent_cancel_reason() {
        let parent = CancellationToken::new();
        let child = parent.child_token();
        let sibling = child.sibling_token();
        let combined = super::combine_signals(vec![parent.clone()]);
        assert_eq!(child.cancel_reason(), None);

        parent.cancel_with(CancelReason::Timeout);
        assert!(child.is_cancelled());
        assert_eq!(child.cancel_reason(), Some(CancelReason::Timeout));
        assert_eq!(sibling.cancel_reason(), Some(CancelReason::Timeout));
        assert_eq!(combined.cancel_reason(), Some(CancelReason::Timeout));
    }
}
