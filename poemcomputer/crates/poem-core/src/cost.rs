//! PoemAI 费用追踪和计算模块。
//!
//! 提供模型使用量统计、定价和费用计算功能。
//!
//! 文件名称：cost.rs
//! 作者：JensenLi
//! 时间：2026/6

use std::collections::HashMap;

/// 模型使用量结构体。
///
/// 记录模型的各种token使用情况。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelUsage {
    /// 输入 token 数。
    pub input_tokens: u64,
    /// 输出 token 数。
    pub output_tokens: u64,
    /// 缓存创建 token 数。
    pub cache_creation_input_tokens: u64,
    /// 缓存读取 token 数。
    pub cache_read_input_tokens: u64,
}

impl ModelUsage {
    /// 创建使用量。
    ///
    /// # 参数
    /// - `input_tokens`: 输入token数
    /// - `output_tokens`: 输出token数
    ///
    /// # 返回值
    /// 返回ModelUsage实例
    pub fn new(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            input_tokens,
            output_tokens,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
        }
    }

    /// 累加使用量。
    ///
    /// # 参数
    /// - `self`: 当前的使用量对象
    /// - `other`: 要累加的使用量
    ///
    /// # 功能说明
    /// 将other的使用量累加到self中
    pub fn accumulate(&mut self, other: &ModelUsage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_creation_input_tokens += other.cache_creation_input_tokens;
        self.cache_read_input_tokens += other.cache_read_input_tokens;
    }

    /// 返回总 token 数。
    ///
    /// # 返回值
    /// 返回输入和输出token的总和
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

/// 模型定价结构体（每百万 token 美元）。
///
/// 定义模型各种token的价格。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPricing {
    /// 输入 token 价格（$/M tokens）。
    pub input_price_per_million: f64,
    /// 输出 token 价格（$/M tokens）。
    pub output_price_per_million: f64,
    /// 缓存创建价格（$/M tokens）。
    pub cache_creation_price_per_million: f64,
    /// 缓存读取价格（$/M tokens）。
    pub cache_read_price_per_million: f64,
}

impl ModelPricing {
    /// 创建模型定价。
    ///
    /// # 参数
    /// - `input`: 输入token价格
    /// - `output`: 输出token价格
    ///
    /// # 返回值
    /// 返回ModelPricing实例
    pub fn new(input: f64, output: f64) -> Self {
        Self {
            input_price_per_million: input,
            output_price_per_million: output,
            cache_creation_price_per_million: 0.0,
            cache_read_price_per_million: 0.0,
        }
    }

    /// 设置缓存定价。
    ///
    /// # 参数
    /// - `self`: 当前的定价对象
    /// - `cache_creation`: 缓存创建价格
    /// - `cache_read`: 缓存读取价格
    ///
    /// # 返回值
    /// 返回带有缓存定价的对象
    ///
    /// # 功能说明
    /// 参考 TS utils/modelCost.ts 的 promptCacheWriteTokens 和 promptCacheReadTokens。
    pub fn with_cache_prices(mut self, cache_creation: f64, cache_read: f64) -> Self {
        self.cache_creation_price_per_million = cache_creation;
        self.cache_read_price_per_million = cache_read;
        self
    }

    /// 计算使用量的费用（美元）。
    ///
    /// # 参数
    /// - `self`: 定价对象
    /// - `usage`: 使用量对象
    ///
    /// # 返回值
    /// 返回总费用（美元）
    pub fn calculate_cost(&self, usage: &ModelUsage) -> f64 {
        // 计算输入token费用
        let input_cost = (usage.input_tokens as f64 / 1_000_000.0) * self.input_price_per_million;
        // 计算输出token费用
        let output_cost =
            (usage.output_tokens as f64 / 1_000_000.0) * self.output_price_per_million;
        // 计算缓存创建费用
        let cache_creation_cost = (usage.cache_creation_input_tokens as f64 / 1_000_000.0)
            * self.cache_creation_price_per_million;
        let cache_read_cost = (usage.cache_read_input_tokens as f64 / 1_000_000.0)
            * self.cache_read_price_per_million;
        input_cost + output_cost + cache_creation_cost + cache_read_cost
    }
}

/// 默认模型定价。
///
/// 参考 TS utils/modelCost.ts MODEL_COSTS 映射表。
/// 定价层级：
/// - Opus 4/4.1: $15/$75 (input/output per M tokens)
/// - Opus 4.5/4.6: $5/$25
/// - Sonnet 系列: $3/$15
/// - Haiku 3.5: $0.8/$4
/// - Haiku 4.5: $1/$5
pub fn default_pricing(model: &str) -> ModelPricing {
    // 精确匹配优先，避免子串匹配歧义
    // Opus 4.5/4.6: $5/$25 (输入/输出 per M tokens)
    if model.contains("opus-4-5")
        || model.contains("opus-4.5")
        || model.contains("opus-4-6")
        || model.contains("opus-4.6")
    {
        return ModelPricing::new(5.0, 25.0).with_cache_prices(6.25, 0.5);
    }
    // Opus 4/4.1: $15/$75
    if model.contains("opus-4") || model.contains("opus-4.1") {
        return ModelPricing::new(15.0, 75.0).with_cache_prices(18.75, 1.5);
    }
    // Haiku 4.5: $1/$5
    if model.contains("haiku-4-5")
        || model.contains("haiku-4.5")
        || model.contains("haiku-4-6")
        || model.contains("haiku-4.6")
    {
        return ModelPricing::new(1.0, 5.0).with_cache_prices(1.25, 0.1);
    }
    // Haiku 3.5: $0.8/$4
    if model.contains("haiku") {
        return ModelPricing::new(0.8, 4.0).with_cache_prices(1.0, 0.08);
    }
    // Sonnet 系列: $3/$15
    if model.contains("sonnet") {
        return ModelPricing::new(3.0, 15.0).with_cache_prices(3.75, 0.3);
    }
    // 默认: Sonnet 定价
    ModelPricing::new(3.0, 15.0).with_cache_prices(3.75, 0.3)
}

/// 成本追踪器。
#[derive(Debug, Clone)]
pub struct CostTracker {
    /// 按模型累计的使用量。
    usage_by_model: HashMap<String, ModelUsage>,
    /// 按模型的定价。
    pricing: HashMap<String, ModelPricing>,
    /// 总费用上限（美元）。
    budget_limit: Option<f64>,
}

impl CostTracker {
    /// 创建成本追踪器。
    pub fn new() -> Self {
        Self {
            usage_by_model: HashMap::new(),
            pricing: HashMap::new(),
            budget_limit: None,
        }
    }

    /// 设置预算上限。
    pub fn with_budget_limit(mut self, limit: f64) -> Self {
        self.budget_limit = Some(limit);
        self
    }

    /// 注册模型定价。
    pub fn register_pricing(&mut self, model: impl Into<String>, pricing: ModelPricing) {
        self.pricing.insert(model.into(), pricing);
    }

    /// 记录使用量。
    pub fn record_usage(&mut self, model: &str, usage: &ModelUsage) {
        let entry = self.usage_by_model.entry(model.to_string()).or_default();
        entry.accumulate(usage);
    }

    /// 获取模型使用量。
    pub fn get_usage(&self, model: &str) -> Option<&ModelUsage> {
        self.usage_by_model.get(model)
    }

    /// 获取总使用量。
    pub fn total_usage(&self) -> ModelUsage {
        let mut total = ModelUsage::default();
        for usage in self.usage_by_model.values() {
            total.accumulate(usage);
        }
        total
    }

    /// 获取总费用（美元）。
    pub fn total_cost(&self) -> f64 {
        let mut total = 0.0;
        for (model, usage) in &self.usage_by_model {
            let pricing = self
                .pricing
                .get(model)
                .cloned()
                .unwrap_or_else(|| default_pricing(model));
            total += pricing.calculate_cost(usage);
        }
        total
    }

    /// 检查是否超出预算。
    pub fn is_over_budget(&self) -> bool {
        match self.budget_limit {
            Some(limit) => self.total_cost() > limit,
            None => false,
        }
    }

    /// 返回明确配置的预算上限（美元），未配置时为 None。
    pub fn budget_limit(&self) -> Option<f64> {
        self.budget_limit
    }

    /// 返回剩余预算（美元）。
    pub fn remaining_budget(&self) -> Option<f64> {
        self.budget_limit.map(|limit| limit - self.total_cost())
    }
}

impl Default for CostTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_accumulate() {
        let mut usage = ModelUsage::new(100, 50);
        usage.accumulate(&ModelUsage::new(200, 100));
        assert_eq!(usage.input_tokens, 300);
        assert_eq!(usage.output_tokens, 150);
    }

    #[test]
    fn pricing_calculation() {
        let pricing = ModelPricing::new(3.0, 15.0);
        let usage = ModelUsage::new(1_000_000, 1_000_000);
        let cost = pricing.calculate_cost(&usage);
        assert!((cost - 18.0).abs() < 0.01);
    }

    #[test]
    fn cost_tracker_budget() {
        let mut tracker = CostTracker::new().with_budget_limit(10.0);
        tracker.register_pricing("test", ModelPricing::new(3.0, 15.0));
        assert!(!tracker.is_over_budget());
        tracker.record_usage("test", &ModelUsage::new(10_000_000, 10_000_000));
        assert!(tracker.is_over_budget());
    }

    #[test]
    fn cost_tracker_remaining_budget() {
        let mut tracker = CostTracker::new().with_budget_limit(100.0);
        tracker.register_pricing("test", ModelPricing::new(3.0, 15.0));
        tracker.record_usage("test", &ModelUsage::new(1_000_000, 1_000_000));
        let remaining = tracker.remaining_budget().unwrap();
        assert!((remaining - 82.0).abs() < 0.01);
    }

    #[test]
    fn cost_tracker_no_budget_limit() {
        let tracker = CostTracker::new();
        assert!(!tracker.is_over_budget());
        assert!(tracker.remaining_budget().is_none());
    }

    #[test]
    fn cost_tracker_total_usage() {
        let mut tracker = CostTracker::new();
        tracker.record_usage("model-a", &ModelUsage::new(100, 50));
        tracker.record_usage("model-b", &ModelUsage::new(200, 100));
        let total = tracker.total_usage();
        assert_eq!(total.input_tokens, 300);
        assert_eq!(total.output_tokens, 150);
    }

    #[test]
    fn cost_tracker_default_pricing() {
        // Opus 4/4.1: $15/$75
        let pricing = default_pricing("claude-opus-4-20250514");
        assert_eq!(pricing.input_price_per_million, 15.0);
        assert_eq!(pricing.output_price_per_million, 75.0);

        // Opus 4.5/4.6: $5/$25
        let pricing = default_pricing("claude-opus-4-5-20251101");
        assert_eq!(pricing.input_price_per_million, 5.0);
        assert_eq!(pricing.output_price_per_million, 25.0);

        let pricing = default_pricing("claude-opus-4-6");
        assert_eq!(pricing.input_price_per_million, 5.0);
        assert_eq!(pricing.output_price_per_million, 25.0);

        // Sonnet: $3/$15
        let pricing = default_pricing("claude-sonnet-4-20250514");
        assert_eq!(pricing.input_price_per_million, 3.0);

        // Haiku 4.5: $1/$5
        let pricing = default_pricing("claude-haiku-4-5-20251001");
        assert_eq!(pricing.input_price_per_million, 1.0);
        assert_eq!(pricing.output_price_per_million, 5.0);

        // Haiku 3.5: $0.8/$4
        let pricing = default_pricing("claude-3-5-haiku-20241022");
        assert_eq!(pricing.input_price_per_million, 0.8);
        assert_eq!(pricing.output_price_per_million, 4.0);
    }

    #[test]
    fn pricing_with_cache_prices() {
        let pricing = ModelPricing::new(5.0, 25.0).with_cache_prices(6.25, 0.5);
        assert_eq!(pricing.cache_creation_price_per_million, 6.25);
        assert_eq!(pricing.cache_read_price_per_million, 0.5);
    }

    #[test]
    fn pricing_cache_cost_calculation() {
        let pricing = ModelPricing::new(5.0, 25.0).with_cache_prices(6.25, 0.5);
        let usage = ModelUsage {
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cache_creation_input_tokens: 200_000,
            cache_read_input_tokens: 300_000,
        };
        let cost = pricing.calculate_cost(&usage);
        // input: 1M * $5 = $5
        // output: 0.5M * $25 = $12.5
        // cache_creation: 0.2M * $6.25 = $1.25
        // cache_read: 0.3M * $0.5 = $0.15
        let expected = 5.0 + 12.5 + 1.25 + 0.15;
        assert!((cost - expected).abs() < 0.01);
    }

    #[test]
    fn model_usage_accumulate_with_cache() {
        let mut usage = ModelUsage::new(100, 50);
        usage.cache_creation_input_tokens = 10;
        usage.cache_read_input_tokens = 20;
        let mut other = ModelUsage::new(200, 100);
        other.cache_creation_input_tokens = 30;
        other.cache_read_input_tokens = 40;
        usage.accumulate(&other);
        assert_eq!(usage.cache_creation_input_tokens, 40);
        assert_eq!(usage.cache_read_input_tokens, 60);
    }
}
