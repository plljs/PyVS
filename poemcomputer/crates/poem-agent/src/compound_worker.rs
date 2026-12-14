//! Compound AI集成的Agent Worker配置和类型。
//!
//! 扩展AgentWorker以支持Compound AI多模型绑定。
//! 根据workflow阶段自动选择合适的模型执行。

use crate::worker::AgentWorkerConfig;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// ============================================================================
// 本地定义Compound AI相关类型
// ============================================================================

/// Workflow阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkflowPhase {
    Thinking,
    Execution,
    Critique,
    Compaction,
}

/// 模型配置。
#[derive(Debug, Clone)]
pub struct ModelConfig {
    pub model_id: String,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
}

/// 模型使用统计。
#[derive(Debug, Clone, Default)]
pub struct ModelUsageStats {
    pub call_count: u64,
    pub total_tokens: u64,
    pub total_cost: f64,
    pub total_time_ms: u64,
}

/// Compound AI Manager。
#[derive(Debug)]
pub struct CompoundAIManager {
    phase_models: HashMap<WorkflowPhase, ModelConfig>,
    agent_models: HashMap<String, ModelConfig>,
    stats: HashMap<WorkflowPhase, ModelUsageStats>,
    current_phase: WorkflowPhase,
}

impl CompoundAIManager {
    pub fn new() -> Self {
        Self {
            phase_models: HashMap::new(),
            agent_models: HashMap::new(),
            stats: HashMap::new(),
            current_phase: WorkflowPhase::Execution,
        }
    }

    pub fn set_phase_model(&mut self, phase: WorkflowPhase, config: ModelConfig) {
        self.phase_models.insert(phase, config);
    }

    pub fn set_agent_model(&mut self, agent_name: &str, config: ModelConfig) {
        self.agent_models.insert(agent_name.to_string(), config);
    }

    pub fn get_model_for_phase(&self, phase: WorkflowPhase) -> ModelConfig {
        self.phase_models
            .get(&phase)
            .cloned()
            .unwrap_or_else(|| ModelConfig {
                model_id: "claude-sonnet-4".to_string(),
                max_tokens: None,
                temperature: None,
            })
    }

    pub fn get_model_for_agent(&self, agent_name: &str) -> ModelConfig {
        self.agent_models
            .get(agent_name)
            .cloned()
            .unwrap_or_else(|| self.get_model_for_phase(self.current_phase))
    }

    pub fn enter_thinking_phase(&mut self) {
        self.current_phase = WorkflowPhase::Thinking;
    }

    pub fn enter_critique_phase(&mut self) {
        self.current_phase = WorkflowPhase::Critique;
    }

    pub fn return_to_execution(&mut self) {
        self.current_phase = WorkflowPhase::Execution;
    }

    pub fn record_call(&mut self, phase: WorkflowPhase, tokens: u64, cost: f64, time_ms: u64) {
        let stats = self.stats.entry(phase).or_default();
        stats.call_count = stats.call_count.saturating_add(1);
        stats.total_tokens = stats.total_tokens.saturating_add(tokens);
        if cost.is_finite() {
            stats.total_cost = (stats.total_cost + cost).max(0.0);
        }
        stats.total_time_ms = stats.total_time_ms.saturating_add(time_ms);
    }

    pub fn get_stats(&self) -> HashMap<WorkflowPhase, ModelUsageStats> {
        self.stats.clone()
    }

    pub fn current_phase(&self) -> WorkflowPhase {
        self.current_phase
    }
}

impl Default for CompoundAIManager {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// 成本计算
// ============================================================================

#[derive(Debug, Clone)]
pub struct ModelPricing {
    pub input_price_per_million: f64,
    pub output_price_per_million: f64,
}

#[derive(Debug, Clone)]
pub struct ModelUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl ModelUsage {
    pub fn new(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            input_tokens,
            output_tokens,
        }
    }
}

impl ModelPricing {
    pub fn calculate_cost(&self, usage: &ModelUsage) -> f64 {
        (usage.input_tokens as f64 / 1_000_000.0) * self.input_price_per_million
            + (usage.output_tokens as f64 / 1_000_000.0) * self.output_price_per_million
    }
}

pub fn default_pricing(model: &str) -> ModelPricing {
    if model.contains("opus-4-5")
        || model.contains("opus-4.5")
        || model.contains("opus-4-6")
        || model.contains("opus-4.6")
    {
        ModelPricing {
            input_price_per_million: 5.0,
            output_price_per_million: 25.0,
        }
    } else if model.contains("opus-4") || model.contains("opus-4.1") {
        ModelPricing {
            input_price_per_million: 15.0,
            output_price_per_million: 75.0,
        }
    } else if model.contains("haiku-4-5")
        || model.contains("haiku-4.5")
        || model.contains("haiku-4-6")
        || model.contains("haiku-4.6")
    {
        ModelPricing {
            input_price_per_million: 1.0,
            output_price_per_million: 5.0,
        }
    } else if model.contains("haiku") {
        ModelPricing {
            input_price_per_million: 0.8,
            output_price_per_million: 4.0,
        }
    } else if model.contains("sonnet") {
        ModelPricing {
            input_price_per_million: 3.0,
            output_price_per_million: 15.0,
        }
    } else {
        ModelPricing {
            input_price_per_million: 3.0,
            output_price_per_million: 15.0,
        }
    }
}

// ============================================================================
// 复合代理工作器配置
// ============================================================================

/// Compound AI集成的Agent Worker配置。
#[derive(Debug, Clone)]
pub struct CompoundAgentWorkerConfig {
    pub base_config: AgentWorkerConfig,
    pub compound_ai_manager: Option<Arc<Mutex<CompoundAIManager>>>,
    pub agent_name: Option<String>,
}

impl CompoundAgentWorkerConfig {
    pub fn new(base_config: AgentWorkerConfig) -> Self {
        Self {
            base_config,
            compound_ai_manager: None,
            agent_name: None,
        }
    }

    pub fn with_compound_ai(mut self, manager: Arc<Mutex<CompoundAIManager>>) -> Self {
        self.compound_ai_manager = Some(manager);
        self
    }

    pub fn with_agent_name(mut self, name: String) -> Self {
        self.agent_name = Some(name);
        self
    }
}

// ============================================================================
// 思考上下文
// ============================================================================

/// Thinking阶段判断上下文。
#[derive(Debug, Clone)]
pub struct ThinkingContext {
    pub needs_deep_analysis: bool,
    pub complexity_score: f32,
    pub has_multiple_steps: bool,
}

impl Default for ThinkingContext {
    fn default() -> Self {
        Self {
            needs_deep_analysis: false,
            complexity_score: 0.0,
            has_multiple_steps: false,
        }
    }
}

// ============================================================================
// 测试
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compound_ai_manager() {
        let mut manager = CompoundAIManager::new();
        manager.set_phase_model(
            WorkflowPhase::Thinking,
            ModelConfig {
                model_id: "claude-opus-4".to_string(),
                max_tokens: Some(10000),
                temperature: None,
            },
        );

        let model = manager.get_model_for_phase(WorkflowPhase::Thinking);
        assert_eq!(model.model_id, "claude-opus-4");
    }

    #[test]
    fn test_pricing() {
        let pricing = default_pricing("claude-opus-4");
        assert_eq!(pricing.input_price_per_million, 15.0);

        let usage = ModelUsage::new(1_000_000, 500_000);
        let cost = pricing.calculate_cost(&usage);
        assert!((cost - 52.5).abs() < 0.01);
    }

    #[test]
    fn test_workflow_phases() {
        let mut manager = CompoundAIManager::new();
        assert_eq!(manager.current_phase(), WorkflowPhase::Execution);

        manager.enter_thinking_phase();
        assert_eq!(manager.current_phase(), WorkflowPhase::Thinking);

        manager.return_to_execution();
        assert_eq!(manager.current_phase(), WorkflowPhase::Execution);
    }
}
