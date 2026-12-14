//! LLM Provider 适配器。
//!
//! 将 poem-api 的 ModelProvider 适配到 Agent Runner 的 LlmProvider trait。

use crate::subagents::runner::{
    LlmError, LlmProvider, LlmResponse, StopReason, TokenUsage, ToolCall,
};
use async_trait::async_trait;
use poem_api::ModelStreamResponse;
use std::sync::Arc;

/// 简化的 LLM Provider trait（不需要 Send + Sync）。
///
/// 用于内部适配，避免 ModelProvider 的 Send + Sync 约束问题。
pub trait SimpleLlmProvider {
    /// 发送消息并获取响应。
    fn complete(
        &self,
        messages: &[serde_json::Value],
        tools: Option<&[serde_json::Value]>,
    ) -> Result<LlmResponse, LlmError>;
}

/// 测试用的模拟 Provider。
#[cfg(test)]
pub struct MockLlmProvider {
    response: LlmResponse,
}

#[cfg(test)]
impl MockLlmProvider {
    /// 创建新的模拟 Provider。
    pub fn new(response: LlmResponse) -> Self {
        Self { response }
    }

    /// 创建简单的文本响应 Provider。
    pub fn simple_text(content: &str) -> Self {
        Self {
            response: LlmResponse {
                content: content.to_string(),
                tool_calls: Vec::new(),
                usage: TokenUsage::new(100, 50),
                stop_reason: StopReason::EndTurn,
            },
        }
    }

    /// 创建带工具调用的 Provider。
    pub fn with_tool_call(tool_name: &str) -> Self {
        Self {
            response: LlmResponse {
                content: String::new(),
                tool_calls: vec![ToolCall {
                    id: "call_1".to_string(),
                    name: tool_name.to_string(),
                    arguments: serde_json::json!({}),
                }],
                usage: TokenUsage::new(100, 50),
                stop_reason: StopReason::ToolUse,
            },
        }
    }
}

#[cfg(test)]
impl SimpleLlmProvider for MockLlmProvider {
    fn complete(
        &self,
        _messages: &[serde_json::Value],
        _tools: Option<&[serde_json::Value]>,
    ) -> Result<LlmResponse, LlmError> {
        Ok(self.response.clone())
    }
}

/// 使用 Arc 包装的 Send + Sync Provider。
pub struct ThreadSafeProvider<P: SimpleLlmProvider + Send + Sync> {
    inner: Arc<P>,
}

impl<P: SimpleLlmProvider + Send + Sync> ThreadSafeProvider<P> {
    pub fn new(provider: Arc<P>) -> Self {
        // Arc 共享同一个 provider，确保适配器可安全地跨异步任务使用。
        Self { inner: provider }
    }
}

#[async_trait]
impl<P: SimpleLlmProvider + Send + Sync> LlmProvider for ThreadSafeProvider<P> {
    async fn complete(
        &self,
        messages: &[serde_json::Value],
        tools: Option<&[serde_json::Value]>,
    ) -> Result<LlmResponse, LlmError> {
        self.inner.complete(messages, tools) // 保持同步 provider 的错误原样返回给 runner。
    }
}

/// 转换 ModelStreamResponse 到 LlmResponse。
pub fn convert_response(response: ModelStreamResponse) -> LlmResponse {
    // 从事件中提取内容
    let mut content = String::new();
    let mut tool_calls = Vec::new();

    for event in &response.events {
        match event {
            poem_protocol::QueryEvent::AssistantDelta { text } => {
                content.push_str(text);
            }
            poem_protocol::QueryEvent::ToolStarted { tool_use } => {
                // 输入 JSON 无法解析时保留 Null，避免单个坏参数中断整条响应转换。
                let args =
                    serde_json::from_str(&tool_use.input_json).unwrap_or(serde_json::Value::Null);
                tool_calls.push(ToolCall {
                    id: tool_use.id.as_str().to_string(),
                    name: tool_use.name.clone(),
                    arguments: args,
                });
            }
            _ => {}
        }
    }

    // 工具调用优先表明模型要求继续执行工具；否则按 token 使用量推断是否达到上限。
    let stop_reason = if !tool_calls.is_empty() {
        StopReason::ToolUse
    } else if response.usage.output_tokens >= response.usage.input_tokens / 2 {
        StopReason::MaxTokens
    } else {
        StopReason::EndTurn
    };

    LlmResponse {
        content,
        tool_calls,
        usage: TokenUsage {
            input: response.usage.input_tokens as u64,
            output: response.usage.output_tokens as u64,
        },
        stop_reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stop_reason_default() {
        let response = LlmResponse {
            content: "Hello".to_string(),
            tool_calls: Vec::new(),
            usage: TokenUsage::new(100, 50),
            stop_reason: StopReason::EndTurn,
        };

        assert!(matches!(response.stop_reason, StopReason::EndTurn));
    }

    #[test]
    fn test_tool_call_creation() {
        let tool_call = ToolCall {
            id: "call_123".to_string(),
            name: "Read".to_string(),
            arguments: serde_json::json!({"path": "/test"}),
        };

        assert_eq!(tool_call.name, "Read");
    }

    #[test]
    fn test_mock_provider() {
        let provider = MockLlmProvider::simple_text("Hello");
        let response = provider.complete(&[], None).unwrap();
        assert_eq!(response.content, "Hello");
    }

    #[test]
    fn test_thread_safe_provider() {
        let mock = Arc::new(MockLlmProvider::simple_text("Test"));
        let provider = ThreadSafeProvider::new(mock);
        // 这会验证其实现了 LlmProvider（Send + Sync）
        let _boxed: Arc<dyn LlmProvider> = Arc::new(provider);
    }
}
