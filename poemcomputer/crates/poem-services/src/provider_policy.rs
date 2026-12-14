//! Provider 策略服务。
//!
//! 本模块对齐 TS `services/providerPolicy/`，提供 provider 路由策略和管理。

use serde::{Deserialize, Serialize};
use std::time::Duration;

// ─── Provider Types ──────────────────────────────────────────────────────────

/// Provider 类型。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProviderType {
    Anthropic,
    OpenAI,
    Bedrock,
    Vertex,
    Foundry,
    Custom(String),
}

/// Provider 健康状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HealthStatus {
    /// 健康。
    Healthy,
    /// 降级。
    Degraded,
    /// 不健康。
    Unhealthy,
    /// 未知。
    Unknown,
}

// ─── Provider Config ─────────────────────────────────────────────────────────

/// Provider 配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// Provider 类型。
    pub provider_type: ProviderType,
    /// API 密钥。
    pub api_key: Option<String>,
    /// 基础 URL。
    pub base_url: String,
    /// 优先级（越小越优先）。
    pub priority: u32,
    /// 是否启用。
    pub enabled: bool,
    /// 最大并发请求数。
    pub max_concurrent: Option<u32>,
    /// 请求超时（秒）。
    pub timeout_secs: Option<u64>,
    /// 速率限制（每秒请求数）。
    pub rate_limit_rps: Option<u32>,
}

// ─── Provider Health ─────────────────────────────────────────────────────────

/// Provider 健康信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderHealth {
    /// 状态。
    pub status: HealthStatus,
    /// 成功请求数。
    pub success_count: u64,
    /// 失败请求数。
    pub failure_count: u64,
    /// 连续失败数。
    pub consecutive_failures: u32,
    /// 平均延迟。
    pub avg_latency_ms: u64,
    /// 最后检查时间。
    pub last_check: Option<chrono::DateTime<chrono::Utc>>,
    /// 最后错误。
    pub last_error: Option<String>,
}

impl Default for ProviderHealth {
    fn default() -> Self {
        Self {
            status: HealthStatus::Unknown,
            success_count: 0,
            failure_count: 0,
            consecutive_failures: 0,
            avg_latency_ms: 0,
            last_check: None,
            last_error: None,
        }
    }
}

impl ProviderHealth {
    /// 成功率。
    pub fn success_rate(&self) -> f64 {
        let total = self.success_count + self.failure_count;
        if total == 0 {
            return 1.0;
        }
        self.success_count as f64 / total as f64
    }

    /// 记录成功。
    pub fn record_success(&mut self, latency: Duration) {
        self.success_count += 1;
        self.consecutive_failures = 0;
        // 指数移动平均
        let new_latency = latency.as_millis() as u64;
        self.avg_latency_ms = if self.avg_latency_ms == 0 {
            new_latency
        } else {
            (self.avg_latency_ms * 7 + new_latency) / 8
        };
        self.status = HealthStatus::Healthy;
        self.last_check = Some(chrono::Utc::now());
    }

    /// 记录失败。
    pub fn record_failure(&mut self, error: &str) {
        self.failure_count += 1;
        self.consecutive_failures += 1;
        self.last_error = Some(error.to_string());
        self.last_check = Some(chrono::Utc::now());

        // 根据连续失败数更新状态
        self.status = match self.consecutive_failures {
            0..=2 => HealthStatus::Degraded,
            3..=5 => HealthStatus::Unhealthy,
            _ => HealthStatus::Unhealthy,
        };
    }

    /// 是否可用（熔断器）。
    pub fn is_available(&self) -> bool {
        self.consecutive_failures < 10
    }
}

// ─── Provider Strategy ───────────────────────────────────────────────────────

/// Provider 策略。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProviderStrategy {
    /// 优先级路由。
    Priority,
    /// 轮询。
    RoundRobin,
    /// 随机。
    Random,
    /// 故障转移。
    Failover,
    /// 加权路由（基于健康状态）。
    WeightedHealth,
}

// ─── Provider Entry ──────────────────────────────────────────────────────────

/// Provider 条目（配置 + 健康状态）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderEntry {
    /// 配置。
    pub config: ProviderConfig,
    /// 健康信息。
    pub health: ProviderHealth,
    /// 权重（用于加权路由）。
    pub weight: f64,
}

// ─── Provider Policy Service ─────────────────────────────────────────────────

/// Provider 策略服务。
#[derive(Debug)]
pub struct ProviderPolicyService {
    /// Provider 列表。
    providers: Vec<ProviderEntry>,
    /// 策略。
    strategy: ProviderStrategy,
    /// 当前索引（用于轮询）。
    current_index: usize,
}

impl ProviderPolicyService {
    /// 创建 Provider 策略服务。
    pub fn new(strategy: ProviderStrategy) -> Self {
        Self {
            providers: Vec::new(),
            strategy,
            current_index: 0,
        }
    }

    /// 添加 Provider。
    pub fn add_provider(&mut self, config: ProviderConfig) {
        self.providers.push(ProviderEntry {
            config,
            health: ProviderHealth::default(),
            weight: 1.0,
        });
    }

    /// 获取下一个 Provider。
    pub fn next_provider(&mut self) -> Option<&ProviderConfig> {
        let available: Vec<(usize, &ProviderEntry)> = self
            .providers
            .iter()
            .enumerate()
            .filter(|(_, p)| p.config.enabled && p.health.is_available())
            .collect();

        if available.is_empty() {
            return None;
        }

        let index = match self.strategy {
            ProviderStrategy::Priority => available
                .iter()
                .min_by_key(|(_, p)| p.config.priority)
                .map(|(i, _)| *i)?,
            ProviderStrategy::RoundRobin => {
                let (i, _) = available[self.current_index % available.len()];
                self.current_index += 1;
                i
            }
            ProviderStrategy::Random => {
                use rand::Rng;
                let mut rng = rand::thread_rng();
                let idx = rng.gen_range(0..available.len());
                available[idx].0
            }
            ProviderStrategy::Failover => available.first().map(|(i, _)| *i)?,
            ProviderStrategy::WeightedHealth => {
                // 基于健康状态和权重选择
                let total_weight: f64 = available
                    .iter()
                    .map(|(_, p)| p.weight * p.health.success_rate())
                    .sum();
                if total_weight <= 0.0 {
                    return available.first().map(|(_, p)| &p.config);
                }
                use rand::Rng;
                let mut rng = rand::thread_rng();
                let mut roll = rng.gen_range(0.0..total_weight);
                let mut selected = available[0].0;
                for (i, p) in &available {
                    roll -= p.weight * p.health.success_rate();
                    if roll <= 0.0 {
                        selected = *i;
                        break;
                    }
                }
                selected
            }
        };

        self.providers.get(index).map(|p| &p.config)
    }

    /// 记录 Provider 成功。
    pub fn record_success(&mut self, provider_type: &ProviderType, latency: Duration) {
        if let Some(entry) = self
            .providers
            .iter_mut()
            .find(|p| &p.config.provider_type == provider_type)
        {
            entry.health.record_success(latency);
            // 根据延迟调整权重
            entry.weight = if entry.health.avg_latency_ms < 500 {
                2.0
            } else if entry.health.avg_latency_ms < 2000 {
                1.0
            } else {
                0.5
            };
        }
    }

    /// 记录 Provider 失败。
    pub fn record_failure(&mut self, provider_type: &ProviderType, error: &str) {
        if let Some(entry) = self
            .providers
            .iter_mut()
            .find(|p| &p.config.provider_type == provider_type)
        {
            entry.health.record_failure(error);
            // 降低权重
            entry.weight *= 0.8;
            if entry.weight < 0.1 {
                entry.weight = 0.1;
            }
        }
    }

    /// 获取 Provider 数量。
    pub fn provider_count(&self) -> usize {
        self.providers.len()
    }

    /// 获取可用 Provider 数量。
    pub fn available_count(&self) -> usize {
        self.providers
            .iter()
            .filter(|p| p.config.enabled && p.health.is_available())
            .count()
    }

    /// 获取 Provider 健康信息。
    pub fn health(&self, provider_type: &ProviderType) -> Option<&ProviderHealth> {
        self.providers
            .iter()
            .find(|p| &p.config.provider_type == provider_type)
            .map(|p| &p.health)
    }

    /// 获取所有 Provider 状态。
    pub fn all_providers(&self) -> &Vec<ProviderEntry> {
        &self.providers
    }

    /// 禁用 Provider。
    pub fn disable_provider(&mut self, provider_type: &ProviderType) {
        if let Some(entry) = self
            .providers
            .iter_mut()
            .find(|p| &p.config.provider_type == provider_type)
        {
            entry.config.enabled = false;
        }
    }

    /// 启用 Provider。
    pub fn enable_provider(&mut self, provider_type: &ProviderType) {
        if let Some(entry) = self
            .providers
            .iter_mut()
            .find(|p| &p.config.provider_type == provider_type)
        {
            entry.config.enabled = true;
        }
    }

    /// 重置 Provider 健康状态。
    pub fn reset_health(&mut self, provider_type: &ProviderType) {
        if let Some(entry) = self
            .providers
            .iter_mut()
            .find(|p| &p.config.provider_type == provider_type)
        {
            entry.health = ProviderHealth::default();
            entry.weight = 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_test_providers(service: &mut ProviderPolicyService) {
        service.add_provider(ProviderConfig {
            provider_type: ProviderType::Anthropic,
            api_key: None,
            base_url: "https://api.anthropic.com".to_string(),
            priority: 1,
            enabled: true,
            max_concurrent: None,
            timeout_secs: None,
            rate_limit_rps: None,
        });
        service.add_provider(ProviderConfig {
            provider_type: ProviderType::OpenAI,
            api_key: None,
            base_url: "https://api.openai.com".to_string(),
            priority: 2,
            enabled: true,
            max_concurrent: None,
            timeout_secs: None,
            rate_limit_rps: None,
        });
    }

    #[test]
    fn priority_routing() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::Priority);
        add_test_providers(&mut service);
        let provider = service.next_provider().unwrap();
        assert_eq!(provider.provider_type, ProviderType::Anthropic);
    }

    #[test]
    fn round_robin_routing() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::RoundRobin);
        add_test_providers(&mut service);
        let p1 = service.next_provider().unwrap().provider_type.clone();
        let p2 = service.next_provider().unwrap().provider_type.clone();
        assert_ne!(p1, p2);
    }

    #[test]
    fn failover_routing() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::Failover);
        add_test_providers(&mut service);
        let provider = service.next_provider().unwrap();
        assert_eq!(provider.provider_type, ProviderType::Anthropic);
    }

    #[test]
    fn health_tracking() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::Priority);
        add_test_providers(&mut service);

        service.record_success(&ProviderType::Anthropic, Duration::from_millis(100));
        service.record_success(&ProviderType::Anthropic, Duration::from_millis(200));
        service.record_failure(&ProviderType::OpenAI, "timeout");

        let anthropic_health = service.health(&ProviderType::Anthropic).unwrap();
        assert_eq!(anthropic_health.success_count, 2);
        assert_eq!(anthropic_health.status, HealthStatus::Healthy);

        let openai_health = service.health(&ProviderType::OpenAI).unwrap();
        assert_eq!(openai_health.failure_count, 1);
    }

    #[test]
    fn circuit_breaker() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::Priority);
        add_test_providers(&mut service);

        // 连续失败 10 次触发熔断
        for _ in 0..10 {
            service.record_failure(&ProviderType::Anthropic, "error");
        }

        assert_eq!(service.available_count(), 1); // Only OpenAI available
        let provider = service.next_provider().unwrap();
        assert_eq!(provider.provider_type, ProviderType::OpenAI);
    }

    #[test]
    fn disable_enable_provider() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::Priority);
        add_test_providers(&mut service);

        service.disable_provider(&ProviderType::Anthropic);
        assert_eq!(service.available_count(), 1);

        service.enable_provider(&ProviderType::Anthropic);
        assert_eq!(service.available_count(), 2);
    }

    #[test]
    fn reset_health() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::Priority);
        add_test_providers(&mut service);

        service.record_failure(&ProviderType::Anthropic, "error");
        service.reset_health(&ProviderType::Anthropic);

        let health = service.health(&ProviderType::Anthropic).unwrap();
        assert_eq!(health.failure_count, 0);
        assert_eq!(health.status, HealthStatus::Unknown);
    }

    #[test]
    fn no_available_providers() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::Priority);
        assert!(service.next_provider().is_none());
    }

    #[test]
    fn weighted_health_routing() {
        let mut service = ProviderPolicyService::new(ProviderStrategy::WeightedHealth);
        add_test_providers(&mut service);

        // 让 Anthropic 变慢
        for _ in 0..5 {
            service.record_success(&ProviderType::Anthropic, Duration::from_millis(5000));
        }
        // 让 OpenAI 快
        for _ in 0..5 {
            service.record_success(&ProviderType::OpenAI, Duration::from_millis(50));
        }

        // 应该偏向 OpenAI
        let mut openai_count = 0;
        for _ in 0..100 {
            if let Some(p) = service.next_provider()
                && p.provider_type == ProviderType::OpenAI
            {
                openai_count += 1;
            }
        }
        assert!(
            openai_count > 50,
            "Expected OpenAI to be selected more often, got {}",
            openai_count
        );
    }
}
