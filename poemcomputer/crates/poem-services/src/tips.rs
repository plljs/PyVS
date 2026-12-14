//! 提示服务。
//!
//! 本模块对齐 TS `services/tips/`，提供提示功能。

use serde::{Deserialize, Serialize};

// ─── Tip Types ───────────────────────────────────────────────────────────────

/// 提示类别。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TipCategory {
    /// 通用提示。
    General,
    /// 快捷键。
    Keyboard,
    /// 工具使用。
    ToolUsage,
    /// 工作流。
    Workflow,
    /// 性能。
    Performance,
    /// 安全。
    Security,
    /// 自定义。
    Custom(String),
}

/// 提示。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tip {
    /// 提示 ID。
    pub id: String,
    /// 提示文本。
    pub text: String,
    /// 类别。
    pub category: TipCategory,
    /// 优先级。
    pub priority: u32,
    /// 条件（何时显示）。
    pub condition: Option<String>,
    /// 最大显示次数。
    pub max_show_count: usize,
    /// 是否是命令提示。
    pub is_command: bool,
}

// ─── Tip History ─────────────────────────────────────────────────────────────

/// 提示历史。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TipHistory {
    /// 已显示的提示 ID 和次数。
    pub shown: std::collections::HashMap<String, usize>,
    /// 已忽略的提示 ID。
    pub dismissed: Vec<String>,
    /// 最后显示时间。
    pub last_shown_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 每个提示最后显示的日期（YYYY-MM-DD 格式）。
    pub last_shown_day: std::collections::HashMap<String, String>,
}

// ─── Tip Scheduler ───────────────────────────────────────────────────────────

/// 提示调度策略。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TipScheduleStrategy {
    /// 每次会话显示一次。
    OncePerSession,
    /// 每天显示一次。
    OncePerDay,
    /// 每 N 次交互显示一次。
    EveryNInteractions(usize),
    /// 基于优先级。
    PriorityBased,
}

// ─── Tip Config ──────────────────────────────────────────────────────────────

/// 提示配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TipConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 最大显示次数。
    pub max_show_count: usize,
    /// 调度策略。
    pub schedule_strategy: TipScheduleStrategy,
    /// 提示间隔（秒）。
    pub interval_secs: u64,
}

impl Default for TipConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_show_count: 3,
            schedule_strategy: TipScheduleStrategy::OncePerSession,
            interval_secs: 300,
        }
    }
}

// ─── Tip Service ─────────────────────────────────────────────────────────────

/// 提示服务。
#[derive(Debug)]
pub struct TipService {
    /// 配置。
    config: TipConfig,
    /// 提示列表。
    tips: Vec<Tip>,
    /// 历史。
    history: TipHistory,
    /// 交互计数。
    interaction_count: usize,
}

impl TipService {
    /// 创建提示服务。
    pub fn new(config: TipConfig) -> Self {
        Self {
            config,
            tips: Vec::new(),
            history: TipHistory::default(),
            interaction_count: 0,
        }
    }

    /// 获取配置。
    pub fn config(&self) -> &TipConfig {
        &self.config
    }

    /// 添加提示。
    pub fn add_tip(&mut self, tip: Tip) {
        self.tips.push(tip);
    }

    /// 批量添加提示。
    pub fn add_tips(&mut self, tips: Vec<Tip>) {
        self.tips.extend(tips);
    }

    /// 获取下一个提示。
    pub fn next_tip(&mut self) -> Option<&Tip> {
        if !self.config.enabled {
            return None;
        }

        self.interaction_count += 1;

        // 检查间隔
        if let Some(last_shown) = self.history.last_shown_at {
            let elapsed = chrono::Utc::now() - last_shown;
            if elapsed.num_seconds() < self.config.interval_secs as i64 {
                return None;
            }
        }

        // 按调度策略过滤
        let candidates: Vec<&Tip> = self
            .tips
            .iter()
            .filter(|t| {
                // 未被忽略
                !self.history.dismissed.contains(&t.id)
                // 未超过显示次数
                && self.history.shown.get(&t.id).copied().unwrap_or(0) < t.max_show_count
            })
            .collect();

        match self.config.schedule_strategy {
            TipScheduleStrategy::OncePerSession => candidates
                .into_iter()
                .filter(|t| !self.history.shown.contains_key(&t.id))
                .min_by_key(|t| t.priority),
            TipScheduleStrategy::OncePerDay => {
                let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
                candidates
                    .into_iter()
                    .filter(|t| self.history.last_shown_day.get(&t.id) != Some(&today))
                    .min_by_key(|t| t.priority)
            }
            TipScheduleStrategy::EveryNInteractions(n) => {
                if self.interaction_count.is_multiple_of(n) {
                    candidates.into_iter().min_by_key(|t| t.priority)
                } else {
                    None
                }
            }
            TipScheduleStrategy::PriorityBased => candidates.into_iter().min_by_key(|t| t.priority),
        }
    }

    /// 标记提示为已显示。
    pub fn mark_shown(&mut self, tip_id: &str) {
        *self.history.shown.entry(tip_id.to_string()).or_insert(0) += 1;
        let now = chrono::Utc::now();
        self.history.last_shown_at = Some(now);
        self.history
            .last_shown_day
            .insert(tip_id.to_string(), now.format("%Y-%m-%d").to_string());
    }

    /// 忽略提示。
    pub fn dismiss(&mut self, tip_id: &str) {
        self.history.dismissed.push(tip_id.to_string());
    }

    /// 重置历史。
    pub fn reset_history(&mut self) {
        self.history = TipHistory::default();
        self.interaction_count = 0;
    }

    /// 获取历史。
    pub fn history(&self) -> &TipHistory {
        &self.history
    }

    /// 获取提示数量。
    pub fn tip_count(&self) -> usize {
        self.tips.len()
    }

    /// 获取未显示的提示数。
    pub fn unseen_count(&self) -> usize {
        self.tips
            .iter()
            .filter(|t| !self.history.shown.contains_key(&t.id))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_tip(id: &str, priority: u32) -> Tip {
        Tip {
            id: id.to_string(),
            text: format!("Tip {}", id),
            category: TipCategory::General,
            priority,
            condition: None,
            max_show_count: 3,
            is_command: false,
        }
    }

    #[test]
    fn tip_service_basic() {
        let config = TipConfig::default();
        let mut service = TipService::new(config);
        service.add_tip(test_tip("tip1", 1));
        service.add_tip(test_tip("tip2", 2));
        let tip = service.next_tip().unwrap();
        assert_eq!(tip.id, "tip1");
        service.mark_shown("tip1");
    }

    #[test]
    fn tip_service_priority() {
        let config = TipConfig::default();
        let mut service = TipService::new(config);
        service.add_tip(test_tip("low", 10));
        service.add_tip(test_tip("high", 1));
        let tip = service.next_tip().unwrap();
        assert_eq!(tip.id, "high");
    }

    #[test]
    fn tip_service_max_show_count() {
        let config = TipConfig::default();
        let mut service = TipService::new(config);
        service.add_tip(test_tip("tip1", 1));
        for _ in 0..3 {
            service.mark_shown("tip1");
        }
        // 已达到最大显示次数
        assert!(service.next_tip().is_none());
    }

    #[test]
    fn tip_service_dismiss() {
        let config = TipConfig::default();
        let mut service = TipService::new(config);
        service.add_tip(test_tip("tip1", 1));
        service.dismiss("tip1");
        assert!(service.next_tip().is_none());
    }

    #[test]
    fn tip_service_disabled() {
        let config = TipConfig {
            enabled: false,
            ..Default::default()
        };
        let mut service = TipService::new(config);
        service.add_tip(test_tip("tip1", 1));
        assert!(service.next_tip().is_none());
    }

    #[test]
    fn tip_service_every_n_interactions() {
        let config = TipConfig {
            schedule_strategy: TipScheduleStrategy::EveryNInteractions(3),
            interval_secs: 0,
            ..Default::default()
        };
        let mut service = TipService::new(config);
        service.add_tip(test_tip("tip1", 1));

        // 第1、2次交互不显示
        assert!(service.next_tip().is_none());
        assert!(service.next_tip().is_none());
        // 第3次交互显示
        assert!(service.next_tip().is_some());
    }

    #[test]
    fn tip_service_unseen_count() {
        let config = TipConfig::default();
        let mut service = TipService::new(config);
        service.add_tip(test_tip("tip1", 1));
        service.add_tip(test_tip("tip2", 2));
        assert_eq!(service.unseen_count(), 2);
        service.mark_shown("tip1");
        assert_eq!(service.unseen_count(), 1);
    }

    #[test]
    fn tip_service_reset() {
        let config = TipConfig::default();
        let mut service = TipService::new(config);
        service.add_tip(test_tip("tip1", 1));
        service.mark_shown("tip1");
        service.reset_history();
        assert_eq!(service.unseen_count(), 1);
    }
}
