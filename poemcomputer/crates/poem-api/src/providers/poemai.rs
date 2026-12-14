//! PoemAI 模型 provider。
//!
//! 本模块提供 PoemAI 平台的模型 provider 实现，使用 Anthropic 兼容的 Messages API。
//! 支持 SSE 流式响应、工具调用、extended thinking 和自动重试。

use crate::provider::{RealModelProvider, RealProviderConfig};
use crate::{ApiError, ModelProvider, ModelRequest, ModelStreamResponse};
use std::time::Duration;

/// PoemAI provider 配置。
///
/// 该结构保存连接 PoemAI 平台所需的配置字段。
#[derive(Debug, Clone)]
pub struct PoemAIConfig {
    /// API 基础 URL（默认 `https://api.anthropic.com`）。
    ///
    /// 可替换为兼容 Anthropic Messages API 的代理或本地测试服务。
    pub base_url: String,
    /// API key。
    pub api_key: String,
    /// 默认模型名称。
    pub model: String,
    /// 请求超时时间。
    pub timeout: Duration,
    /// 最大重试次数。
    pub max_retries: u32,
    /// 最大输出 token 数。
    pub max_tokens: u32,
    /// 调试模式：启用详细日志输出到 stderr。
    pub debug_mode: bool,
}

impl PoemAIConfig {
    /// 构造 PoemAI 配置。
    ///
    /// `api_key` 是认证密钥；`model` 是默认模型名称。
    /// 返回值使用默认 base_url 和超时。
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: "https://api.anthropic.com".to_string(),
            api_key: api_key.into(),
            model: model.into(),
            timeout: Duration::from_secs(300),
            max_retries: 3,
            max_tokens: 16384,
            debug_mode: false,
        }
    }

    /// 设置 base URL。
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// 设置请求超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 设置最大重试次数。
    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    /// 设置最大输出 token 数。
    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    /// 设置调试模式。
    pub fn with_debug_mode(mut self, debug_mode: bool) -> Self {
        self.debug_mode = debug_mode;
        self
    }

    /// 转换为 RealProviderConfig。
    fn into_real_config(self) -> RealProviderConfig {
        RealProviderConfig {
            custom_reasoning_effort: None,
            provider_name: "poemai".to_string(),
            base_url: self.base_url,
            api_key: self.api_key,
            api_format: Some("auto".to_string()),
            api_version: "2023-06-01".to_string(),
            model: self.model,
            timeout: self.timeout,
            proxy_url: None,
            max_retries: self.max_retries,
            retry_interval: Duration::from_millis(5000),
            max_tokens: self.max_tokens,
            temperature: None,
            top_p: None,
            extra_headers: std::collections::HashMap::new(),
            debug_mode: self.debug_mode,
        }
    }
}

/// PoemAI 模型 provider。
///
/// 使用 Anthropic Messages API 的真实 provider。
/// 内部委托给 `RealModelProvider`，提供 PoemAI 平台特定的默认配置。
#[derive(Debug, Clone)]
pub struct PoemAIProvider {
    /// 内部真实 provider。
    inner: RealModelProvider,
}

impl PoemAIProvider {
    /// 创建 PoemAI provider。
    ///
    /// `config` 是 PoemAI 配置；返回值不立即连接网络。
    pub fn new(config: PoemAIConfig) -> Result<Self, ApiError> {
        let real_config = config.into_real_config();
        let inner = RealModelProvider::new(real_config)?;
        Ok(Self { inner })
    }

    /// 返回配置脱敏摘要。
    pub fn render_redacted_config(&self) -> String {
        self.inner.render_redacted_config()
    }

    /// 异步执行流式请求。
    ///
    /// `request` 是模型请求；返回值包含查询事件和 usage。
    pub async fn stream_message_async(
        &self,
        request: ModelRequest,
    ) -> Result<ModelStreamResponse, ApiError> {
        self.inner.stream_message_async(request).await
    }
}

impl ModelProvider for PoemAIProvider {
    fn name(&self) -> &'static str {
        "poemai"
    }

    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        self.inner.stream_message(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poemai_config_defaults() {
        let config = PoemAIConfig::new("test-key", "claude-sonnet-4-20250514");
        assert_eq!(config.base_url, "https://api.anthropic.com");
        assert_eq!(config.api_key, "test-key");
        assert_eq!(config.model, "claude-sonnet-4-20250514");
        assert_eq!(config.max_retries, 3);
        assert_eq!(config.max_tokens, 16384);
    }

    #[test]
    fn poemai_config_builder() {
        let config = PoemAIConfig::new("key", "model")
            .with_base_url("http://localhost:8080")
            .with_timeout(Duration::from_secs(60))
            .with_max_retries(5)
            .with_max_tokens(8192);

        assert_eq!(config.base_url, "http://localhost:8080");
        assert_eq!(config.timeout, Duration::from_secs(60));
        assert_eq!(config.max_retries, 5);
        assert_eq!(config.max_tokens, 8192);
    }

    #[test]
    fn poemai_provider_creation() {
        let config = PoemAIConfig::new("test-key", "test-model");
        let provider = PoemAIProvider::new(config);
        assert!(provider.is_ok());
    }

    #[test]
    fn poemai_provider_name() {
        let config = PoemAIConfig::new("test-key", "test-model");
        let provider = PoemAIProvider::new(config).unwrap();
        assert_eq!(provider.name(), "poemai");
    }

    #[test]
    fn poemai_provider_redacted_config() {
        let config = PoemAIConfig::new("sk-secret-123", "test-model");
        let provider = PoemAIProvider::new(config).unwrap();
        let summary = provider.render_redacted_config();
        assert!(summary.contains("<redacted>"));
        assert!(!summary.contains("sk-secret-123"));
    }

    #[test]
    fn poemai_config_into_real_config() {
        let config = PoemAIConfig::new("key", "model")
            .with_base_url("http://localhost:8080")
            .with_max_tokens(4096);
        let real = config.into_real_config();
        assert_eq!(real.provider_name, "poemai");
        assert_eq!(real.base_url, "http://localhost:8080");
        assert_eq!(real.max_tokens, 4096);
    }
}
