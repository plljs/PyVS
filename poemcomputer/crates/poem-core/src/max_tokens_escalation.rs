//! PoemAI 最大输出token升级管理器模块。
//!
//! 对齐旧实现 `query.ts` 中的 max_output_tokens 升级逻辑。
//! 当模型输出达到 max_tokens 时，逐步升级限制以获取完整响应。
//!
//! 文件名称：max_tokens_escalation.rs
//! 作者：JensenLi
//! 时间：2026/6

/// 默认最大输出 token 数阶梯。
///
/// 对应旧实现中的升级序列：8k → 16k → 32k → 64k。
const ESCALATION_STEPS: &[u32] = &[8192, 16384, 32768, 65536];

/// 最大输出 token 升级管理器结构体。
///
/// 管理 max_output_tokens 的升级阶梯，当模型输出被截断时逐步提升限制。
/// 对齐旧实现 `query.ts` 中的 maxOutputTokensRecovery 逻辑。
#[derive(Debug, Clone)]
pub struct MaxTokensEscalation {
    /// 当前升级阶梯索引。
    current_index: usize,
    /// 升级阶梯列表。
    steps: Vec<u32>,
    /// 当前使用的 max_tokens 值。
    current_max_tokens: u32,
    /// 实际升级次数。
    escalation_count: usize,
}

impl MaxTokensEscalation {
    /// 创建最大输出 token 升级管理器。
    ///
    /// # 参数
    /// - `initial_max_tokens`: 初始 max_tokens 值
    ///
    /// # 返回值
    /// 返回MaxTokensEscalation实例，使用默认升级阶梯
    pub fn new(initial_max_tokens: u32) -> Self {
        Self {
            current_index: 0,
            steps: ESCALATION_STEPS.to_vec(),
            current_max_tokens: initial_max_tokens,
            escalation_count: 0,
        }
    }

    /// 使用自定义升级阶梯创建管理器。
    ///
    /// # 参数
    /// - `initial_max_tokens`: 初始 max_tokens 值
    /// - `steps`: 自定义升级阶梯列表
    ///
    /// # 返回值
    /// 返回MaxTokensEscalation实例
    pub fn with_steps(initial_max_tokens: u32, steps: Vec<u32>) -> Self {
        Self {
            current_index: 0,
            steps,
            current_max_tokens: initial_max_tokens,
            escalation_count: 0,
        }
    }

    /// 获取下一个升级的 max_tokens 值。
    ///
    /// # 参数
    /// - `self`: 升级管理器对象
    ///
    /// # 返回值
    /// 返回Option<u32>，升级后的max_tokens值；阶梯用尽时返回None
    ///
    /// # 功能说明
    /// 遍历升级阶梯，找到第一个大于当前值的阶梯值并升级。
    pub fn escalate(&mut self) -> Option<u32> {
        // 遍历剩余阶梯
        while self.current_index < self.steps.len() {
            let next_value = self.steps[self.current_index];
            self.current_index += 1;

            // 只有当阶梯值大于当前值时才升级
            if next_value > self.current_max_tokens {
                self.current_max_tokens = next_value;
                self.escalation_count += 1;
                return Some(self.current_max_tokens);
            }
        }

        // 阶梯已用尽
        None
    }

    /// 返回当前 max_tokens 值。
    ///
    /// # 返回值
    /// 返回当前的max_tokens值
    pub fn current_max_tokens(&self) -> u32 {
        self.current_max_tokens
    }

    /// 判断是否还有升级空间。
    ///
    /// # 返回值
    /// 如果还能升级返回true，否则返回false
    ///
    /// # 功能说明
    /// 只有当剩余阶梯中存在大于当前 max_tokens 的值时才返回 `true`。
    pub fn can_escalate(&self) -> bool {
        // 检查剩余阶梯中是否有大于当前值的
        self.steps[self.current_index..]
            .iter()
            .any(|&step| step > self.current_max_tokens)
    }

    /// 返回已升级次数。
    ///
    /// # 返回值
    /// 返回已执行的升级次数
    pub fn escalation_count(&self) -> usize {
        self.escalation_count
    }

    /// 重置到初始状态。
    ///
    /// # 参数
    /// - `self`: 升级管理器对象
    /// - `initial_max_tokens`: 新的初始max_tokens值
    ///
    /// # 功能说明
    /// 将所有状态重置，用于新一轮查询
    pub fn reset(&mut self, initial_max_tokens: u32) {
        self.current_index = 0;
        self.current_max_tokens = initial_max_tokens;
        self.escalation_count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验初始状态。
    #[test]
    fn initial_state() {
        let escalation = MaxTokensEscalation::new(8192);
        assert_eq!(escalation.current_max_tokens(), 8192);
        assert!(escalation.can_escalate());
        assert_eq!(escalation.escalation_count(), 0);
    }

    /// 校验升级阶梯正确执行。
    #[test]
    fn escalation_steps_work() {
        let mut escalation = MaxTokensEscalation::new(8192);
        assert_eq!(escalation.escalate(), Some(16384));
        assert_eq!(escalation.current_max_tokens(), 16384);
        assert_eq!(escalation.escalation_count(), 1);

        assert_eq!(escalation.escalate(), Some(32768));
        assert_eq!(escalation.current_max_tokens(), 32768);
        assert_eq!(escalation.escalation_count(), 2);

        assert_eq!(escalation.escalate(), Some(65536));
        assert_eq!(escalation.current_max_tokens(), 65536);
        assert_eq!(escalation.escalation_count(), 3);
    }

    /// 校验阶梯用尽返回 None。
    #[test]
    fn escalation_exhausted() {
        let mut escalation = MaxTokensEscalation::new(8192);
        for _ in 0..4 {
            escalation.escalate();
        }
        assert_eq!(escalation.escalate(), None);
        assert!(!escalation.can_escalate());
    }

    /// 校验自定义阶梯。
    #[test]
    fn custom_steps() {
        let mut escalation = MaxTokensEscalation::with_steps(1000, vec![2000, 4000, 8000]);
        assert_eq!(escalation.escalate(), Some(2000));
        assert_eq!(escalation.escalate(), Some(4000));
        assert_eq!(escalation.escalate(), Some(8000));
        assert_eq!(escalation.escalate(), None);
    }

    /// 校验跳过不大于当前值的阶梯。
    #[test]
    fn skips_lower_steps() {
        let mut escalation = MaxTokensEscalation::with_steps(10000, vec![5000, 8000, 16000]);
        // 5000 和 8000 都小于 10000，应该跳过
        assert_eq!(escalation.escalate(), Some(16000));
    }

    /// 校验重置功能。
    #[test]
    fn reset_works() {
        let mut escalation = MaxTokensEscalation::new(8192);
        escalation.escalate();
        escalation.escalate();
        assert_eq!(escalation.escalation_count(), 2);
        escalation.reset(4096);
        assert_eq!(escalation.current_max_tokens(), 4096);
        assert_eq!(escalation.escalation_count(), 0);
        assert!(escalation.can_escalate());
    }

    /// 校验初始值高于所有阶梯时不能升级。
    #[test]
    fn initial_higher_than_all_steps() {
        let mut escalation = MaxTokensEscalation::with_steps(100000, vec![8192, 16384]);
        assert!(!escalation.can_escalate());
        assert_eq!(escalation.escalate(), None);
    }
}
