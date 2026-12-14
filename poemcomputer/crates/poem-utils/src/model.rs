//! 模型工具函数。
//!
//! 本模块对齐 TS `utils/model.ts`，提供模型操作工具。
//! 模型 ID 和名称通过 model_registry 统一管理。

use crate::model_registry::{self, ModelInfo as RegistryModelInfo};
use serde::{Deserialize, Serialize};

/// 模型信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    /// 模型 ID。
    pub id: String,
    /// 模型名称。
    pub name: String,
    /// 最大 token 数。
    pub max_tokens: u64,
    /// 是否支持工具调用。
    pub supports_tools: bool,
    /// 是否支持视觉。
    pub supports_vision: bool,
    /// 是否支持流式。
    pub supports_streaming: bool,
}

/// 模型配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConfig {
    /// 模型 ID。
    pub model_id: String,
    /// 温度。
    pub temperature: Option<f64>,
    /// 最大 token 数。
    pub max_tokens: Option<u64>,
    /// Top P。
    pub top_p: Option<f64>,
}

/// 从注册中心模型信息转换为本地模型信息。
fn from_registry(info: &RegistryModelInfo) -> ModelInfo {
    ModelInfo {
        id: info.id.clone(),
        name: info.name.clone(),
        max_tokens: 8192,
        supports_tools: true,
        supports_vision: true,
        supports_streaming: true,
    }
}

/// 获取默认模型。
pub fn default_model() -> ModelInfo {
    let registry = model_registry::global_registry();
    registry
        .default_model()
        .map(from_registry)
        .unwrap_or_else(|| ModelInfo {
            id: model_registry::default_model_id().to_string(),
            name: model_registry::default_model_id().to_string(),
            max_tokens: 8192,
            supports_tools: true,
            supports_vision: true,
            supports_streaming: true,
        })
}

/// 获取可用模型列表。
pub fn available_models() -> Vec<ModelInfo> {
    let registry = model_registry::global_registry();
    registry
        .list_by_provider("anthropic")
        .iter()
        .map(|m| from_registry(m))
        .collect()
}

/// 根据 ID 获取模型。
pub fn get_model_by_id(model_id: &str) -> Option<ModelInfo> {
    let registry = model_registry::global_registry();
    registry.get(model_id).map(from_registry)
}

/// 判断模型是否支持工具调用。
pub fn supports_tools(model_id: &str) -> bool {
    get_model_by_id(model_id)
        .map(|m| m.supports_tools)
        .unwrap_or(false)
}

/// 判断模型是否支持视觉。
pub fn supports_vision(model_id: &str) -> bool {
    get_model_by_id(model_id)
        .map(|m| m.supports_vision)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_model() {
        let model = default_model();
        assert_eq!(model.id, model_registry::default_model_id());
        assert!(model.supports_tools);
    }

    #[test]
    fn test_available_models() {
        let models = available_models();
        assert!(!models.is_empty());
    }

    #[test]
    fn test_get_model_by_id() {
        let model = get_model_by_id("poem-opus-4-20250514").unwrap();
        assert_eq!(model.name, "Claude Opus 4");
    }
}
