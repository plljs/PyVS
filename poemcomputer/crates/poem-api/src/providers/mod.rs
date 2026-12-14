//! 模型 provider 注册表。
//!
//! 本模块提供 provider 注册和查找能力，支持按名称检索已注册的 provider。

pub mod poemai;

// 公共 provider 抽象和请求/响应类型；注册表只依赖这些稳定边界，不关心具体 provider 实现。
use crate::{ApiError, ModelProvider, ModelRequest, ModelStreamResponse};
use poem_i18n::t_with_params;

/// provider 注册表。
///
/// 管理已注册的模型 provider 实例，支持按名称查找。
/// 注册表不拥有 provider 的生命周期，只保存引用。
pub struct ProviderRegistry<'a> {
    /// 已注册的 provider 列表（名称, 引用）。
    providers: Vec<(&'a str, &'a dyn ModelProvider)>,
}

impl<'a> ProviderRegistry<'a> {
    /// 创建空的 provider 注册表。
    pub fn new() -> Self {
        Self {
            providers: Vec::new(),
        }
    }

    /// 注册一个 provider。
    ///
    /// `provider` 是要注册的 provider 实例。
    /// 如果已存在同名 provider，会被替换。
    pub fn register(&mut self, provider: &'a dyn ModelProvider) {
        let name = provider.name();
        self.providers.retain(|(n, _)| *n != name);
        self.providers.push((name, provider));
    }

    /// 按名称查找 provider。
    ///
    /// `name` 是 provider 名称；返回值是 provider 引用（如果存在）。
    pub fn get(&self, name: &str) -> Option<&'a dyn ModelProvider> {
        self.providers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, p)| *p)
    }

    /// 返回所有已注册的 provider 名称。
    pub fn names(&self) -> Vec<&'a str> {
        self.providers.iter().map(|(n, _)| *n).collect()
    }

    /// 返回已注册 provider 数量。
    pub fn len(&self) -> usize {
        self.providers.len()
    }

    /// 判断注册表是否为空。
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

impl<'a> Default for ProviderRegistry<'a> {
    fn default() -> Self {
        Self::new()
    }
}

/// 使用注册表中的 provider 执行请求。
///
/// `registry` 是 provider 注册表；`provider_name` 是要使用的 provider 名称；
/// `request` 是模型请求。当 provider 不存在时返回 `ApiError::ProviderUnavailable`。
pub fn dispatch_request(
    registry: &ProviderRegistry,
    provider_name: &str,
    request: ModelRequest,
) -> Result<ModelStreamResponse, ApiError> {
    let provider = registry
        .get(provider_name)
        .ok_or_else(|| ApiError::ProviderUnavailable {
            reason: t_with_params(
                "api.providerNotRegistered",
                &[("provider_name", provider_name)],
            ),
        })?;
    provider.stream_message(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MockModelProvider;
    use poem_protocol::{Message, MessageRole, SessionId};

    #[test]
    fn registry_register_and_get() {
        let provider = MockModelProvider::new();
        let mut registry = ProviderRegistry::new();
        registry.register(&provider);

        assert_eq!(registry.len(), 1);
        assert!(registry.get("mock").is_some());
        assert!(registry.get("nonexistent").is_none());
    }

    #[test]
    fn registry_names() {
        let provider = MockModelProvider::new();
        let mut registry = ProviderRegistry::new();
        registry.register(&provider);

        let names = registry.names();
        assert_eq!(names, vec!["mock"]);
    }

    #[test]
    fn registry_replaces_same_name() {
        let provider1 = MockModelProvider::new();
        let provider2 = MockModelProvider::new();
        let mut registry = ProviderRegistry::new();
        registry.register(&provider1);
        registry.register(&provider2);

        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn dispatch_request_finds_provider() {
        let provider = MockModelProvider::new();
        let mut registry = ProviderRegistry::new();
        registry.register(&provider);

        let request = ModelRequest::new(
            SessionId::new("session-dispatch").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();

        let response = dispatch_request(&registry, "mock", request);
        assert!(response.is_ok());
    }

    #[test]
    fn dispatch_request_missing_provider() {
        let registry = ProviderRegistry::new();
        let request = ModelRequest::new(
            SessionId::new("session-dispatch-miss").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();

        let result = dispatch_request(&registry, "nonexistent", request);
        assert!(result.is_err());
    }
}
