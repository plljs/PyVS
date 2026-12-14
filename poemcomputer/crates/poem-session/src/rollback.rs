//! 共享的回滚计划和审计数据。
//!
//! CLI 和 GUI 使用相同的回滚警告和结果词汇。
//! 执行仍由应用层负责，因为它需要访问活动运行时、工作区策略和会话实现。

use serde::{Deserialize, Serialize};

/// 工具或命令产生的效果的可逆性分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackReversibility {
    /// 该效果具有完整的前后快照，可以恢复。
    Reversible,
    /// 只有在资源未更改的情况下，该效果才能恢复。
    ReversibleIfUnchanged,
    /// 已知该效果没有支持的自动逆操作。
    Irreversible,
    /// 无法安全分类该效果。
    Unknown,
    /// 该操作未创建有状态的效果。
    NotApplicable,
}

/// 回滚执行前显示的警告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackWarning {
    /// 产生该效果的工具或命令。
    pub tool_name: String,
    /// 人类可读的资源描述。
    pub resource: String,
    /// 为什么该效果无法自动恢复。
    pub reason: String,
    /// 必须由人工执行的操作。
    pub manual_action: String,
    /// 执行器使用的分类。
    pub reversibility: RollbackReversibility,
}

impl RollbackWarning {
    /// 使用常见的不可逆/未知字段构造一个警告。
    pub fn new(
        tool_name: impl Into<String>,
        resource: impl Into<String>,
        reason: impl Into<String>,
        manual_action: impl Into<String>,
        reversibility: RollbackReversibility,
    ) -> Self {
        Self {
            tool_name: tool_name.into(),
            resource: resource.into(),
            reason: reason.into(),
            manual_action: manual_action.into(),
            reversibility,
        }
    }
}

/// 从稳定目标生成的只读回滚预览。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackPlan {
    /// 会话标识符。
    pub session_id: String,
    /// 稳定的目标消息标识符。
    pub target_message_id: String,
    /// 将被移除的消息数量。
    pub removed_message_count: usize,
    /// 可恢复的文件状态数量。
    pub restorable_file_count: usize,
    /// 所有需要人工审查的操作。
    pub warnings: Vec<RollbackWarning>,
    /// 可用时提供乐观并发代数/校验和。
    pub expected_generation: Option<String>,
    /// 严格模式下，是否必须在修改任何内容之前停止执行。
    pub requires_manual_intervention: bool,
}

/// 已执行回滚的结果状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackStatus {
    /// 所有计划的可逆效果和转录更改已完成。
    Completed,
    /// 已应用部分可逆效果，而其他效果被阻止。
    Partial,
    /// 由于安全前置条件失败，未开始任何修改。
    Blocked,
    /// 执行已开始但失败。
    Failed,
    /// 用户在执行前取消。
    Cancelled,
}
