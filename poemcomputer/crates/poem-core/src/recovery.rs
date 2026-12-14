//! PoemAI 恢复管理器模块。
//!
//! 处理各种错误恢复场景，对齐旧实现 query.ts 中的恢复逻辑。
//! 包括 max_output_tokens 恢复和 prompt_too_long 恢复。
//!
//! 文件名称：recovery.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::constants::MAX_OUTPUT_TOKENS_RECOVERY_LIMIT;
use poem_protocol::Message;

/// 恢复动作枚举。
///
/// 描述恢复管理器建议的下一步操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryAction {
    /// 不需要恢复。
    None,
    /// 继续查询（模型继续生成）。
    Continue,
    /// 需要先压缩上下文再重试。
    CompactThenRetry,
    /// 不能恢复，必须终止。
    Stop,
}

/// 恢复管理器结构体。
///
/// 处理 max_output_tokens 和 prompt_too_long 两种错误恢复场景。
/// 对齐旧实现 query.ts 中的 maxOutputTokensRecovery 和 promptTooLong 处理逻辑。
#[derive(Debug, Clone)]
pub struct RecoveryManager {
    /// 最大输出 token 恢复计数。
    max_output_recovery_count: u32,
    /// Prompt 过长恢复计数。
    prompt_too_long_recovery_count: u32,
    /// 最大输出恢复限制（默认3次）。
    max_output_limit: u32,
    /// 最大 prompt 过长恢复限制（默认2次）。
    prompt_too_long_limit: u32,
}

impl RecoveryManager {
    /// 创建恢复管理器。
    ///
    /// # 返回值
    /// 返回初始化为零次恢复的RecoveryManager实例
    pub fn new() -> Self {
        Self {
            max_output_recovery_count: 0,
            prompt_too_long_recovery_count: 0,
            max_output_limit: MAX_OUTPUT_TOKENS_RECOVERY_LIMIT,
            prompt_too_long_limit: 2,
        }
    }

    /// 处理 max_output_tokens 错误。
    ///
    /// # 参数
    /// - `self`: 恢复管理器对象
    /// # 返回值
    /// 返回RecoveryAction枚举：Continue表示继续生成，Stop表示恢复次数用尽
    ///
    /// # 功能说明
    /// 当恢复次数未达上限时，增加计数并返回Continue。
    pub fn handle_max_output(&mut self) -> RecoveryAction {
        // 检查是否达到恢复上限
        if self.max_output_recovery_count >= self.max_output_limit {
            return RecoveryAction::Stop;
        }

        // 增加恢复计数
        self.max_output_recovery_count += 1;
        RecoveryAction::Continue
    }

    /// 处理 prompt_too_long 错误。
    ///
    /// # 参数
    /// - `self`: 恢复管理器对象
    /// - `_messages`: 当前消息列表
    ///
    /// # 返回值
    /// 返回RecoveryAction枚举：CompactThenRetry需要压缩后重试，Stop表示恢复次数用尽
    ///
    /// # 功能说明
    /// 当恢复次数未达上限时，增加计数并返回CompactThenRetry。
    pub fn handle_prompt_too_long(&mut self, _messages: &[Message]) -> RecoveryAction {
        // 检查是否达到恢复上限
        if self.prompt_too_long_recovery_count >= self.prompt_too_long_limit {
            return RecoveryAction::Stop;
        }

        // 增加恢复计数
        self.prompt_too_long_recovery_count += 1;
        RecoveryAction::CompactThenRetry
    }

    /// 重置所有恢复计数。
    ///
    /// # 参数
    /// - `self`: 恢复管理器对象
    ///
    /// # 功能说明
    /// 将所有恢复计数清零，用于新一轮查询开始
    pub fn reset(&mut self) {
        self.max_output_recovery_count = 0;
        self.prompt_too_long_recovery_count = 0;
    }

    /// 返回 max_output 恢复次数。
    pub fn max_output_count(&self) -> u32 {
        self.max_output_recovery_count
    }

    /// 返回 prompt_too_long 恢复次数。
    pub fn prompt_too_long_count(&self) -> u32 {
        self.prompt_too_long_recovery_count
    }

    /// 判断 max_output 恢复是否已用尽。
    pub fn is_max_output_exhausted(&self) -> bool {
        self.max_output_recovery_count >= self.max_output_limit
    }

    /// 判断 prompt_too_long 恢复是否已用尽。
    pub fn is_prompt_too_long_exhausted(&self) -> bool {
        self.prompt_too_long_recovery_count >= self.prompt_too_long_limit
    }
}

impl Default for RecoveryManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 max_output 第一次恢复返回 Continue。
    #[test]
    fn handle_max_output_first_returns_continue() {
        let mut mgr = RecoveryManager::new();
        let action = mgr.handle_max_output();
        assert_eq!(action, RecoveryAction::Continue);
        assert_eq!(mgr.max_output_count(), 1);
    }

    /// 校验 max_output 恢复次数用尽返回 Stop。
    #[test]
    fn handle_max_output_exhausted_returns_stop() {
        let mut mgr = RecoveryManager::new();
        for _ in 0..MAX_OUTPUT_TOKENS_RECOVERY_LIMIT {
            assert_eq!(mgr.handle_max_output(), RecoveryAction::Continue);
        }
        assert_eq!(mgr.handle_max_output(), RecoveryAction::Stop);
        assert!(mgr.is_max_output_exhausted());
    }

    /// 校验 prompt_too_long 第一次恢复返回 CompactThenRetry。
    #[test]
    fn handle_prompt_too_long_first_returns_compact() {
        let mut mgr = RecoveryManager::new();
        let action = mgr.handle_prompt_too_long(&[]);
        assert_eq!(action, RecoveryAction::CompactThenRetry);
        assert_eq!(mgr.prompt_too_long_count(), 1);
    }

    /// 校验 prompt_too_long 恢复次数用尽返回 Stop。
    #[test]
    fn handle_prompt_too_long_exhausted_returns_stop() {
        let mut mgr = RecoveryManager::new();
        assert_eq!(
            mgr.handle_prompt_too_long(&[]),
            RecoveryAction::CompactThenRetry
        );
        assert_eq!(
            mgr.handle_prompt_too_long(&[]),
            RecoveryAction::CompactThenRetry
        );
        assert_eq!(mgr.handle_prompt_too_long(&[]), RecoveryAction::Stop);
        assert!(mgr.is_prompt_too_long_exhausted());
    }

    /// 校验 reset 重置所有计数。
    #[test]
    fn reset_clears_all_counts() {
        let mut mgr = RecoveryManager::new();
        mgr.handle_max_output();
        mgr.handle_prompt_too_long(&[]);
        assert_eq!(mgr.max_output_count(), 1);
        assert_eq!(mgr.prompt_too_long_count(), 1);
        mgr.reset();
        assert_eq!(mgr.max_output_count(), 0);
        assert_eq!(mgr.prompt_too_long_count(), 0);
    }

    /// 校验默认构造。
    #[test]
    fn default_creates_fresh_manager() {
        let mgr = RecoveryManager::default();
        assert_eq!(mgr.max_output_count(), 0);
        assert_eq!(mgr.prompt_too_long_count(), 0);
    }
}
