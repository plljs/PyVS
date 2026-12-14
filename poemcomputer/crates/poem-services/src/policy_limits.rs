//! 策略限制服务。
//!
//! 本模块对齐 TS `services/policyLimits/`，提供策略限制功能。

use serde::{Deserialize, Serialize};

/// 告警级别。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertLevel {
    /// 信息。
    Info,
    /// 警告。
    Warning,
    /// 严重。
    Critical,
}

/// 告警阈值。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertThreshold {
    /// 告警级别。
    pub level: AlertLevel,
    /// 触发阈值（百分比 0-100）。
    pub threshold_percent: u8,
    /// 是否已触发。
    pub triggered: bool,
}

/// 限制类型。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LimitType {
    /// Token 限制。
    TokenLimit,
    /// 请求限制。
    RequestLimit,
    /// 工具调用限制。
    ToolCallLimit,
    /// 会话时长限制。
    SessionDurationLimit,
    /// 自定义限制。
    Custom(String),
}

/// 策略限制。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyLimit {
    /// 限制类型。
    pub limit_type: LimitType,
    /// 限制值。
    pub value: u64,
    /// 当前使用量。
    pub current: u64,
    /// 是否启用。
    pub enabled: bool,
    /// 告警阈值。
    pub alert_thresholds: Vec<AlertThreshold>,
    /// 是否动态调整。
    pub dynamic: bool,
    /// 最小值。
    pub min_value: u64,
    /// 最大值。
    pub max_value: u64,
}

impl PolicyLimit {
    /// 创建新的限制。
    pub fn new(limit_type: LimitType, value: u64) -> Self {
        Self {
            limit_type,
            value,
            current: 0,
            enabled: true,
            alert_thresholds: Vec::new(),
            dynamic: false,
            min_value: 0,
            max_value: u64::MAX,
        }
    }

    /// 设置告警阈值。
    pub fn with_alert(mut self, level: AlertLevel, threshold_percent: u8) -> Self {
        self.alert_thresholds.push(AlertThreshold {
            level,
            threshold_percent,
            triggered: false,
        });
        self
    }

    /// 设置动态调整范围。
    pub fn with_dynamic(mut self, min: u64, max: u64) -> Self {
        self.dynamic = true;
        self.min_value = min;
        self.max_value = max;
        self
    }

    /// 是否已达到限制。
    pub fn is_reached(&self) -> bool {
        self.enabled && self.current >= self.value
    }

    /// 剩余量。
    pub fn remaining(&self) -> u64 {
        if self.enabled {
            self.value.saturating_sub(self.current)
        } else {
            u64::MAX
        }
    }

    /// 使用率（百分比）。
    pub fn usage_percent(&self) -> f64 {
        if self.value == 0 {
            0.0
        } else {
            (self.current as f64 / self.value as f64) * 100.0
        }
    }

    /// 检查告警。
    pub fn check_alerts(&mut self) -> Vec<AlertLevel> {
        let percent = self.usage_percent() as u8;
        let mut triggered = Vec::new();
        for threshold in &mut self.alert_thresholds {
            if !threshold.triggered && percent >= threshold.threshold_percent {
                threshold.triggered = true;
                triggered.push(threshold.level.clone());
            }
        }
        triggered
    }

    /// 动态调整限制值。
    pub fn adjust_value(&mut self, new_value: u64) {
        if self.dynamic {
            self.value = new_value.clamp(self.min_value, self.max_value);
        }
    }

    /// 重置使用量。
    pub fn reset(&mut self) {
        self.current = 0;
        for threshold in &mut self.alert_thresholds {
            threshold.triggered = false;
        }
    }
}

/// 策略限制配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyLimitsConfig {
    /// 限制列表。
    pub limits: Vec<PolicyLimit>,
    /// 是否启用全局限制。
    pub global_enabled: bool,
}

impl Default for PolicyLimitsConfig {
    fn default() -> Self {
        Self {
            limits: vec![
                PolicyLimit::new(LimitType::TokenLimit, 1_000_000)
                    .with_alert(AlertLevel::Warning, 80)
                    .with_alert(AlertLevel::Critical, 95),
                PolicyLimit::new(LimitType::RequestLimit, 1000).with_alert(AlertLevel::Warning, 90),
            ],
            global_enabled: true,
        }
    }
}

/// 策略限制服务。
#[derive(Debug)]
pub struct PolicyLimitsService {
    /// 配置。
    config: PolicyLimitsConfig,
    /// 使用历史。
    usage_history: Vec<(LimitType, u64, chrono::DateTime<chrono::Utc>)>,
}

impl PolicyLimitsService {
    /// 创建策略限制服务。
    pub fn new(config: PolicyLimitsConfig) -> Self {
        Self {
            config,
            usage_history: Vec::new(),
        }
    }

    /// 检查是否可以执行。
    pub fn can_execute(&self) -> bool {
        if !self.config.global_enabled {
            return true;
        }
        !self.config.limits.iter().any(|l| l.is_reached())
    }

    /// 获取限制。
    pub fn get_limit(&self, limit_type: &LimitType) -> Option<&PolicyLimit> {
        self.config
            .limits
            .iter()
            .find(|l| &l.limit_type == limit_type)
    }

    /// 获取可变限制。
    pub fn get_limit_mut(&mut self, limit_type: &LimitType) -> Option<&mut PolicyLimit> {
        self.config
            .limits
            .iter_mut()
            .find(|l| &l.limit_type == limit_type)
    }

    /// 更新使用量。
    pub fn update_usage(&mut self, limit_type: &LimitType, increment: u64) {
        let mut current = 0;
        if let Some(limit) = self
            .config
            .limits
            .iter_mut()
            .find(|l| &l.limit_type == limit_type)
        {
            limit.current += increment;
            current = limit.current;
        }
        if current > 0 {
            self.usage_history
                .push((limit_type.clone(), current, chrono::Utc::now()));
        }
    }

    /// 检查所有告警。
    pub fn check_alerts(&mut self) -> Vec<(LimitType, AlertLevel)> {
        let mut alerts = Vec::new();
        for limit in &mut self.config.limits {
            let triggered = limit.check_alerts();
            for level in triggered {
                alerts.push((limit.limit_type.clone(), level));
            }
        }
        alerts
    }

    /// 动态调整限制。
    pub fn adjust_limit(&mut self, limit_type: &LimitType, new_value: u64) {
        if let Some(limit) = self.get_limit_mut(limit_type) {
            limit.adjust_value(new_value);
        }
    }

    /// 重置所有限制。
    pub fn reset_all(&mut self) {
        for limit in &mut self.config.limits {
            limit.reset();
        }
    }

    /// 重置特定限制。
    pub fn reset(&mut self, limit_type: &LimitType) {
        if let Some(limit) = self.get_limit_mut(limit_type) {
            limit.reset();
        }
    }

    /// 添加限制。
    pub fn add_limit(&mut self, limit: PolicyLimit) {
        self.config.limits.push(limit);
    }

    /// 移除限制。
    pub fn remove_limit(&mut self, limit_type: &LimitType) -> bool {
        let len_before = self.config.limits.len();
        self.config.limits.retain(|l| &l.limit_type != limit_type);
        self.config.limits.len() < len_before
    }

    /// 获取所有限制。
    pub fn limits(&self) -> &[PolicyLimit] {
        &self.config.limits
    }

    /// 获取使用历史。
    pub fn usage_history(&self) -> &[(LimitType, u64, chrono::DateTime<chrono::Utc>)] {
        &self.usage_history
    }

    /// 获取最接近限制的类型。
    pub fn most_used(&self) -> Option<&PolicyLimit> {
        self.config
            .limits
            .iter()
            .filter(|l| l.enabled)
            .max_by(|a, b| {
                a.usage_percent()
                    .partial_cmp(&b.usage_percent())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_limit_check() {
        let limit = PolicyLimit::new(LimitType::TokenLimit, 100);
        let limit = PolicyLimit {
            current: 50,
            ..limit
        };
        assert!(!limit.is_reached());
        assert_eq!(limit.remaining(), 50);
        assert_eq!(limit.usage_percent(), 50.0);
    }

    #[test]
    fn policy_limits_service() {
        let config = PolicyLimitsConfig::default();
        let mut service = PolicyLimitsService::new(config);
        assert!(service.can_execute());
        service.update_usage(&LimitType::TokenLimit, 500_000);
        assert!(service.can_execute());
    }

    #[test]
    fn policy_limit_alerts() {
        let config = PolicyLimitsConfig {
            limits: vec![
                PolicyLimit::new(LimitType::TokenLimit, 100)
                    .with_alert(AlertLevel::Warning, 80)
                    .with_alert(AlertLevel::Critical, 95),
            ],
            global_enabled: true,
        };
        let mut service = PolicyLimitsService::new(config);
        service.update_usage(&LimitType::TokenLimit, 85);
        let alerts = service.check_alerts();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].1, AlertLevel::Warning);
    }

    #[test]
    fn policy_limit_dynamic() {
        let config = PolicyLimitsConfig {
            limits: vec![PolicyLimit::new(LimitType::TokenLimit, 100).with_dynamic(50, 200)],
            global_enabled: true,
        };
        let mut service = PolicyLimitsService::new(config);
        service.adjust_limit(&LimitType::TokenLimit, 300);
        let limit = service.get_limit(&LimitType::TokenLimit).unwrap();
        assert_eq!(limit.value, 200); // clamped to max
    }

    #[test]
    fn policy_limit_reset() {
        let config = PolicyLimitsConfig {
            limits: vec![PolicyLimit::new(LimitType::TokenLimit, 100)],
            global_enabled: true,
        };
        let mut service = PolicyLimitsService::new(config);
        service.update_usage(&LimitType::TokenLimit, 50);
        service.reset(&LimitType::TokenLimit);
        let limit = service.get_limit(&LimitType::TokenLimit).unwrap();
        assert_eq!(limit.current, 0);
    }

    #[test]
    fn policy_limit_most_used() {
        let config = PolicyLimitsConfig {
            limits: vec![
                PolicyLimit::new(LimitType::TokenLimit, 100),
                PolicyLimit::new(LimitType::RequestLimit, 100),
            ],
            global_enabled: true,
        };
        let mut service = PolicyLimitsService::new(config);
        service.update_usage(&LimitType::TokenLimit, 80);
        service.update_usage(&LimitType::RequestLimit, 30);
        let most = service.most_used().unwrap();
        assert_eq!(most.limit_type, LimitType::TokenLimit);
    }
}
