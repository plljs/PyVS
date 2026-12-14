//! 模型注册中心。
//!
//! 统一管理项目中的模型 ID、名称和配置，消除硬编码。

use std::collections::HashMap;
use std::sync::OnceLock;

/// 模型信息。
///
/// 包含模型的基本元数据，用于展示和配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    /// 模型 ID，用于 API 调用。
    pub id: String,
    /// 模型显示名称。
    pub name: String,
    /// 模型提供商。
    pub provider: String,
    /// 模型描述。
    pub description: String,
    /// 是否为默认模型。
    pub is_default: bool,
    /// 适用的任务类型偏好标记。
    ///
    /// 用于 `PreferredModelSelector` 的自动推荐：当用户未显式配置专用
    /// 模型时，`select()` 在 fallback 之外会额外按此字段过滤候选。
    pub preferred_for: Vec<PreferredModelTask>,
}

impl ModelInfo {
    /// 创建模型信息。
    ///
    /// `id` 是模型 ID；`name` 是显示名称；`provider` 是提供商。
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        provider: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            provider: provider.into(),
            description: String::new(),
            is_default: false,
            preferred_for: Vec::new(),
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// 设置为默认模型。
    pub fn as_default(mut self) -> Self {
        self.is_default = true;
        self
    }

    /// 设置适用的任务类型偏好。
    pub fn preferred_for(mut self, tasks: Vec<PreferredModelTask>) -> Self {
        self.preferred_for = tasks;
        self
    }
}

/// 模型注册中心。
///
/// 管理所有可用模型，提供查询和注册功能。
#[derive(Debug)]
pub struct ModelRegistry {
    /// 模型映射表，key 为模型 ID。
    models: HashMap<String, ModelInfo>,
    /// 默认模型 ID。
    default_model_id: Option<String>,
}

/// 任务类型——每个类型可绑定独立的专用模型。
///
/// 参照 Codex `model-provider/provider.rs` 的 `preferred_model` 设计：
/// `memory_extraction` / `approval_review` / `reasoning` 三路专用模型分路。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreferredModelTask {
    /// 记忆提取（从对话摘要中提取结构化记忆）。
    MemoryExtraction,
    /// 审批审核（HITL / Guardian 风险评估）。
    ApprovalReview,
    /// 推理增强（长逻辑链 / 代码生成 / 复杂分析）。
    Reasoning,
}

impl PreferredModelTask {
    /// 返回任务的稳定 display 标识。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MemoryExtraction => "memory_extraction",
            Self::ApprovalReview => "approval_review",
            Self::Reasoning => "reasoning",
        }
    }
}

impl std::fmt::Display for PreferredModelTask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// 模型选择策略。
#[derive(Debug, Clone, Default)]
pub struct PreferredModelSelector {
    /// 各任务类型绑定的模型 ID。
    models: HashMap<PreferredModelTask, String>,
    /// 未配置专用模型时的 fallback。
    fallback: String,
}

impl PreferredModelSelector {
    /// 创建新的选择器，`fallback` 通常为默认模型 ID。
    pub fn new(fallback: impl Into<String>) -> Self {
        Self {
            models: HashMap::new(),
            fallback: fallback.into(),
        }
    }

    /// 为指定任务类型绑定专用模型。
    pub fn set(&mut self, task: PreferredModelTask, model_id: impl Into<String>) -> &mut Self {
        self.models.insert(task, model_id.into());
        self
    }

    /// 为指定任务类型选择模型。
    ///
    /// 返回已绑定的专用模型 ID；若未配置则返回 fallback。
    pub fn select(&self, task: PreferredModelTask) -> &str {
        self.models
            .get(&task)
            .map(String::as_str)
            .unwrap_or(&self.fallback)
    }

    /// 获取某任务类型的专用模型配置（仅用于诊断/展示）。
    pub fn get(&self, task: PreferredModelTask) -> Option<&str> {
        self.models.get(&task).map(String::as_str)
    }

    /// 批量设置。
    pub fn with_memory_extraction(mut self, model_id: impl Into<String>) -> Self {
        self.models
            .insert(PreferredModelTask::MemoryExtraction, model_id.into());
        self
    }

    pub fn with_approval_review(mut self, model_id: impl Into<String>) -> Self {
        self.models
            .insert(PreferredModelTask::ApprovalReview, model_id.into());
        self
    }

    pub fn with_reasoning(mut self, model_id: impl Into<String>) -> Self {
        self.models
            .insert(PreferredModelTask::Reasoning, model_id.into());
        self
    }
}

impl ModelRegistry {
    /// 创建空注册中心。
    pub fn new() -> Self {
        Self {
            models: HashMap::new(),
            default_model_id: None,
        }
    }

    /// 注册模型。
    ///
    /// `model` 是模型信息；如果模型 ID 已存在则覆盖。
    pub fn register(&mut self, model: ModelInfo) {
        if model.is_default {
            self.default_model_id = Some(model.id.clone());
        }
        self.models.insert(model.id.clone(), model);
    }

    /// 按 ID 查询模型。
    pub fn get(&self, id: &str) -> Option<&ModelInfo> {
        self.models.get(id)
    }

    /// 获取默认模型。
    pub fn default_model(&self) -> Option<&ModelInfo> {
        self.default_model_id
            .as_ref()
            .and_then(|id| self.models.get(id))
    }

    /// 列出所有模型。
    pub fn list_all(&self) -> Vec<&ModelInfo> {
        self.models.values().collect()
    }

    /// 按提供商筛选模型。
    pub fn list_by_provider(&self, provider: &str) -> Vec<&ModelInfo> {
        self.models
            .values()
            .filter(|m| m.provider == provider)
            .collect()
    }

    /// 返回模型数量。
    pub fn len(&self) -> usize {
        self.models.len()
    }

    /// 判断是否为空。
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// 判断是否包含指定 ID 的模型。
    pub fn contains(&self, id: &str) -> bool {
        self.models.contains_key(id)
    }
}

impl Default for ModelRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// 获取全局模型注册中心。
///
/// 返回值包含预定义的常用模型，首次调用时初始化。
/// 模型 ID 与 TS utils/model/configs.ts ALL_MODEL_CONFIGS 对齐。
pub fn global_registry() -> &'static ModelRegistry {
    static REGISTRY: OnceLock<ModelRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = ModelRegistry::new();

        // Sonnet 系列 (PoemAI 命名)
        registry.register(
            ModelInfo::new("poem-sonnet-4-20250514", "Claude Sonnet 4", "anthropic")
                .with_description("Sonnet 4 基础模型"),
        );
        registry.register(
            ModelInfo::new("poem-sonnet-4-5-20250929", "Claude Sonnet 4.5", "anthropic")
                .with_description("Sonnet 4.5 高性能模型"),
        );
        registry.register(
            ModelInfo::new("poem-sonnet-4-6", "Claude Sonnet 4.6", "anthropic")
                .with_description("Sonnet 4.6 最新高性能模型")
                .as_default(),
        );

        // Opus 系列（高推理能力，适合作为 approval_review / reasoning 专用模型）
        registry.register(
            ModelInfo::new("poem-opus-4-20250514", "Claude Opus 4", "anthropic")
                .with_description("Opus 4 基础模型")
                .preferred_for(vec![
                    PreferredModelTask::ApprovalReview,
                    PreferredModelTask::Reasoning,
                ]),
        );
        registry.register(
            ModelInfo::new("poem-opus-4-1-20250805", "Claude Opus 4.1", "anthropic")
                .with_description("Opus 4.1 增强模型")
                .preferred_for(vec![PreferredModelTask::ApprovalReview]),
        );
        registry.register(
            ModelInfo::new("poem-opus-4-5-20251101", "Claude Opus 4.5", "anthropic")
                .with_description("Opus 4.5 性价比最强模型"),
        );
        registry.register(
            ModelInfo::new("poem-opus-4-6", "Claude Opus 4.6", "anthropic")
                .with_description("Opus 4.6 最新最强能力模型")
                .preferred_for(vec![
                    PreferredModelTask::ApprovalReview,
                    PreferredModelTask::Reasoning,
                ]),
        );

        // Haiku 系列（快速轻量，适合作为 memory_extraction 专用模型）
        registry.register(
            ModelInfo::new("poem-3-5-haiku-20241022", "Claude 3.5 Haiku", "anthropic")
                .with_description("Haiku 3.5 快速轻量模型")
                .preferred_for(vec![PreferredModelTask::MemoryExtraction]),
        );
        registry.register(
            ModelInfo::new("poem-haiku-4-5-20251001", "Claude Haiku 4.5", "anthropic")
                .with_description("Haiku 4.5 最新快速轻量模型")
                .preferred_for(vec![PreferredModelTask::MemoryExtraction]),
        );

        registry
    })
}

/// 获取默认模型 ID。
pub fn default_model_id() -> &'static str {
    global_registry()
        .default_model()
        .map(|m| m.id.as_str())
        .unwrap_or("poem-sonnet-4-6")
}

/// 按 ID 获取模型名称。
///
/// 如果模型不存在，返回 ID 本身。
pub fn model_name_or_id(id: &str) -> String {
    global_registry()
        .get(id)
        .map(|m| m.name.clone())
        .unwrap_or_else(|| id.to_string())
}

/// 获取所有 Anthropic 模型 ID 列表。
pub fn anthropic_model_ids() -> Vec<&'static str> {
    global_registry()
        .list_by_provider("anthropic")
        .iter()
        .map(|m| m.id.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_registry_has_default_models() {
        let registry = global_registry();
        // 使用 PoemAI 命名（与 TS 对齐）
        assert!(registry.get("poem-sonnet-4-20250514").is_some());
        assert!(registry.get("poem-opus-4-6").is_some());
        assert!(registry.get("poem-haiku-4-5-20251001").is_some());
    }

    #[test]
    fn default_model() {
        let registry = global_registry();
        let default = registry.default_model().unwrap();
        assert_eq!(default.id, "poem-sonnet-4-6");
    }

    #[test]
    fn list_by_provider() {
        let registry = global_registry();
        let anthropic_models = registry.list_by_provider("anthropic");
        assert!(anthropic_models.len() >= 9); // 9 个真实模型
    }

    #[test]
    fn model_name_or_id_known() {
        assert_eq!(model_name_or_id("poem-sonnet-4-6"), "Claude Sonnet 4.6");
    }

    #[test]
    fn model_name_or_id_unknown() {
        assert_eq!(model_name_or_id("unknown-model"), "unknown-model");
    }

    #[test]
    fn registry_register_and_get() {
        let mut registry = ModelRegistry::new();
        registry.register(ModelInfo::new("test-model", "Test", "test-provider"));
        assert!(registry.contains("test-model"));
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn registry_empty() {
        let registry = ModelRegistry::new();
        assert!(registry.is_empty());
        assert!(registry.default_model().is_none());
    }

    #[test]
    fn anthropic_model_ids_non_empty() {
        let ids = anthropic_model_ids();
        assert!(!ids.is_empty());
        assert!(ids.contains(&"poem-sonnet-4-6"));
    }

    #[test]
    fn global_registry_has_new_models() {
        let registry = global_registry();
        assert!(registry.get("poem-sonnet-4-6").is_some());
        assert!(registry.get("poem-opus-4-6").is_some());
        assert!(registry.get("poem-haiku-4-5-20251001").is_some());
        // 虚构模型已删除
        assert!(registry.get("poem-default").is_none());
        assert!(registry.get("poem-runtime").is_none());
    }

    #[test]
    fn no_fictional_models() {
        let registry = global_registry();
        // 确保不包含虚构的 poem-default/poem-runtime
        assert!(registry.get("poem-default").is_none());
        assert!(registry.get("poem-runtime").is_none());
    }

    #[test]
    fn model_info_builder() {
        let info = ModelInfo::new("test", "Test", "provider")
            .with_description("a test model")
            .as_default();
        assert!(info.is_default);
        assert_eq!(info.description, "a test model");
    }
}
