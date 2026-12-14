//! Auto Dream 服务。
//!
//! 本模块对齐 TS `services/autoDream/`，提供自动梦境/整合功能。

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};

/// 触发条件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TriggerCondition {
    /// 空闲时触发。
    OnIdle,
    /// 定时触发（间隔秒数）。
    Interval(u64),
    /// 会话结束时触发。
    OnSessionEnd,
    /// 手动触发。
    Manual,
    /// 记忆数量达到阈值。
    MemoryThreshold(usize),
}

/// 整合类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConsolidationType {
    /// 完整整合。
    Full,
    /// 增量整合。
    Incremental,
    /// 选择性整合。
    Selective(Vec<String>),
}

/// 整合记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsolidationRecord {
    /// 整合 ID。
    pub id: String,
    /// 整合类型。
    pub consolidation_type: ConsolidationType,
    /// 开始时间。
    pub started_at: chrono::DateTime<chrono::Utc>,
    /// 结束时间。
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 整合的记忆数。
    pub memories_consolidated: usize,
    /// 是否成功。
    pub success: bool,
    /// 错误信息。
    pub error: Option<String>,
}

/// 整合统计。
#[derive(Debug, Clone, Default)]
pub struct ConsolidationStats {
    /// 总整合次数。
    pub total: usize,
    /// 成功次数。
    pub success: usize,
    /// 失败次数。
    pub failed: usize,
    /// 总整合记忆数。
    pub total_memories: usize,
    /// 总耗时（秒）。
    pub total_duration_secs: u64,
}

/// Auto Dream 配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoDreamConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 整合锁定时间（秒）。
    pub consolidation_lock_secs: u64,
    /// 最大整合次数。
    pub max_consolidations: usize,
    /// 触发条件。
    pub trigger: TriggerCondition,
    /// 默认整合类型。
    pub consolidation_type: ConsolidationType,
    /// 是否保留原始记忆。
    pub keep_original: bool,
}

impl Default for AutoDreamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            consolidation_lock_secs: 300,
            max_consolidations: 5,
            trigger: TriggerCondition::Manual,
            consolidation_type: ConsolidationType::Full,
            keep_original: true,
        }
    }
}

/// 整合状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConsolidationState {
    /// 空闲。
    Idle,
    /// 锁定中。
    Locked,
    /// 整合中。
    Consolidating,
    /// 完成。
    Completed,
    /// 失败。
    Failed(String),
}

/// Auto Dream 服务。
#[derive(Debug)]
pub struct AutoDreamService {
    /// 配置。
    config: AutoDreamConfig,
    /// 当前状态。
    state: ConsolidationState,
    /// 整合次数。
    consolidation_count: usize,
    /// 整合历史。
    history: Vec<ConsolidationRecord>,
    /// 统计。
    stats: ConsolidationStats,
    /// 最后整合时间。
    last_consolidation: Option<chrono::DateTime<chrono::Utc>>,
}

impl AutoDreamService {
    /// 创建 Auto Dream 服务。
    pub fn new(config: AutoDreamConfig) -> Self {
        Self {
            config,
            state: ConsolidationState::Idle,
            consolidation_count: 0,
            history: Vec::new(),
            stats: ConsolidationStats::default(),
            last_consolidation: None,
        }
    }

    /// 获取当前状态。
    pub fn state(&self) -> &ConsolidationState {
        &self.state
    }

    /// 是否可以整合。
    pub fn can_consolidate(&self) -> bool {
        if !self.config.enabled || self.state != ConsolidationState::Idle {
            return false;
        }
        if self.consolidation_count >= self.config.max_consolidations {
            return false;
        }
        // 检查间隔触发
        if let TriggerCondition::Interval(secs) = self.config.trigger
            && let Some(last) = self.last_consolidation
        {
            let elapsed = chrono::Utc::now().signed_duration_since(last).num_seconds() as u64;
            if elapsed < secs {
                return false;
            }
        }
        true
    }

    /// 检查是否应该触发（基于条件）。
    pub fn should_trigger(&self, idle_duration_secs: u64, memory_count: usize) -> bool {
        if !self.config.enabled {
            return false;
        }
        match &self.config.trigger {
            TriggerCondition::OnIdle => idle_duration_secs > 60,
            TriggerCondition::Interval(_) => self.can_consolidate(),
            TriggerCondition::MemoryThreshold(threshold) => memory_count >= *threshold,
            TriggerCondition::Manual => false,
            TriggerCondition::OnSessionEnd => false,
        }
    }

    /// 开始整合。
    pub fn start_consolidation(&mut self) -> Option<String> {
        if !self.can_consolidate() {
            return None;
        }
        self.state = ConsolidationState::Consolidating;
        self.consolidation_count += 1;
        let id = format!("consolidation_{}", chrono::Utc::now().timestamp_millis());

        let record = ConsolidationRecord {
            id: id.clone(),
            consolidation_type: self.config.consolidation_type.clone(),
            started_at: chrono::Utc::now(),
            completed_at: None,
            memories_consolidated: 0,
            success: false,
            error: None,
        };
        self.history.push(record);
        Some(id)
    }

    /// 完成整合。
    pub fn complete_consolidation(&mut self, id: &str, memories_consolidated: usize) {
        self.state = ConsolidationState::Completed;
        self.last_consolidation = Some(chrono::Utc::now());

        if let Some(record) = self.history.iter_mut().find(|r| r.id == id) {
            record.completed_at = Some(chrono::Utc::now());
            record.memories_consolidated = memories_consolidated;
            record.success = true;
        }

        self.stats.total += 1;
        self.stats.success += 1;
        self.stats.total_memories += memories_consolidated;
    }

    /// 标记整合失败。
    pub fn fail_consolidation(&mut self, id: &str, error: String) {
        self.state = ConsolidationState::Failed(error.clone());

        if let Some(record) = self.history.iter_mut().find(|r| r.id == id) {
            record.completed_at = Some(chrono::Utc::now());
            record.success = false;
            record.error = Some(error);
        }

        self.stats.total += 1;
        self.stats.failed += 1;
    }

    /// 重置状态。
    pub fn reset(&mut self) {
        self.state = ConsolidationState::Idle;
    }

    /// 获取整合历史。
    pub fn history(&self) -> &[ConsolidationRecord] {
        &self.history
    }

    /// 获取统计。
    pub fn stats(&self) -> &ConsolidationStats {
        &self.stats
    }

    /// 获取最后整合时间。
    pub fn last_consolidation(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        self.last_consolidation
    }

    /// 获取剩余整合次数。
    pub fn remaining_consolidations(&self) -> usize {
        self.config
            .max_consolidations
            .saturating_sub(self.consolidation_count)
    }

    /// 更新配置。
    pub fn update_config(&mut self, config: AutoDreamConfig) {
        self.config = config;
    }

    /// 设置触发条件。
    pub fn set_trigger(&mut self, trigger: TriggerCondition) {
        self.config.trigger = trigger;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_dream_disabled_by_default() {
        let config = AutoDreamConfig::default();
        let service = AutoDreamService::new(config);
        assert!(!service.can_consolidate());
    }

    #[test]
    fn auto_dream_consolidation_flow() {
        let config = AutoDreamConfig {
            enabled: true,
            ..Default::default()
        };
        let mut service = AutoDreamService::new(config);
        assert!(service.can_consolidate());
        let id = service.start_consolidation().unwrap();
        assert_eq!(service.state(), &ConsolidationState::Consolidating);
        service.complete_consolidation(&id, 5);
        assert_eq!(service.state(), &ConsolidationState::Completed);
        assert_eq!(service.stats().total_memories, 5);
    }

    #[test]
    fn auto_dream_max_consolidations() {
        let config = AutoDreamConfig {
            enabled: true,
            max_consolidations: 1,
            ..Default::default()
        };
        let mut service = AutoDreamService::new(config);
        let id = service.start_consolidation().unwrap();
        service.complete_consolidation(&id, 1);
        service.reset();
        assert!(!service.can_consolidate());
    }

    #[test]
    fn auto_dream_trigger_condition() {
        let config = AutoDreamConfig {
            enabled: true,
            trigger: TriggerCondition::MemoryThreshold(10),
            ..Default::default()
        };
        let service = AutoDreamService::new(config);
        assert!(!service.should_trigger(0, 5));
        assert!(service.should_trigger(0, 15));
    }

    #[test]
    fn auto_dream_history() {
        let config = AutoDreamConfig {
            enabled: true,
            ..Default::default()
        };
        let mut service = AutoDreamService::new(config);
        let id = service.start_consolidation().unwrap();
        service.complete_consolidation(&id, 3);
        assert_eq!(service.history().len(), 1);
        assert!(service.history()[0].success);
    }

    #[test]
    fn auto_dream_failure() {
        let config = AutoDreamConfig {
            enabled: true,
            ..Default::default()
        };
        let mut service = AutoDreamService::new(config);
        let id = service.start_consolidation().unwrap();
        service.fail_consolidation(&id, "timeout".to_string());
        assert_eq!(
            service.state(),
            &ConsolidationState::Failed("timeout".to_string())
        );
        assert_eq!(service.stats().failed, 1);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 整合代理运行时
// ─────────────────────────────────────────────────────────────────────────────

/// 整合执行器 trait。
///
/// 对齐 TS `runForkedAgent`，负责执行后台梦境整合 agent。
pub trait ConsolidationAgentRuntime: Send + Sync {
    /// 执行整合 agent。
    ///
    /// `prompt` 是整合提示词；`memories` 是待整合的记忆列表。
    /// 返回整合后的摘要文本。
    fn execute_consolidation(&self, prompt: &str, memories: &[String]) -> Result<String, String>;
}

/// 构建整合提示词。
///
/// 对齐 TS `consolidationPrompt.ts`。
pub fn build_consolidation_prompt(
    memories: &[String],
    consolidation_type: &ConsolidationType,
) -> String {
    let memories_text = memories
        .iter()
        .enumerate()
        .map(|(i, m)| format!("{}. {}", i + 1, m))
        .collect::<Vec<_>>()
        .join("\n");

    let type_desc = match consolidation_type {
        ConsolidationType::Full => t("services.fullConsolidationDescription"),
        ConsolidationType::Incremental => t("services.incrementalConsolidationDescription"),
        ConsolidationType::Selective(keys) => t_with_params(
            "services.selectiveConsolidation",
            &[("keys", &keys.join(", "))],
        ),
    };

    t_with_params(
        "services.consolidationPrompt",
        &[("type", &type_desc), ("memories", &memories_text)],
    )
}

impl AutoDreamService {
    /// 执行整合（使用注入的 agent runtime）。
    ///
    /// 该方法会：
    /// 1. 检查是否可以整合
    /// 2. 构建整合提示词
    /// 3. 通过 agent runtime 执行整合
    /// 4. 记录整合结果
    pub fn consolidate_with_runtime(
        &mut self,
        memories: &[String],
        runtime: &dyn ConsolidationAgentRuntime,
    ) -> Result<String, String> {
        if memories.is_empty() {
            return Err(t("services.noMemoriesToConsolidate").to_string());
        }

        let id = self
            .start_consolidation()
            .ok_or_else(|| t("services.cannotStartConsolidation").to_string())?;

        let prompt = build_consolidation_prompt(memories, &self.config.consolidation_type);

        match runtime.execute_consolidation(&prompt, memories) {
            Ok(summary) => {
                self.complete_consolidation(&id, memories.len());
                Ok(summary)
            }
            Err(error) => {
                self.fail_consolidation(&id, error.clone());
                Err(error)
            }
        }
    }
}
