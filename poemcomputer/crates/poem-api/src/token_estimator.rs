//! Token 估算器。
//!
//! 本模块对齐 TS `services/tokenEstimation.ts`，根据文本长度、消息结构和内容块类型
//! 提供快速的 token 粗略估算。结果用于预算和提前截断，不等同于 provider 的最终计费值。

use poem_protocol::Message;

/// Token 估算器配置。
#[derive(Debug, Clone)]
pub struct TokenEstimatorConfig {
    /// 每个 token 平均字符数（英文约 4，中文约 1.5）。
    pub chars_per_token: f64,
    /// 消息开销 token 数（role、分隔符等）。
    pub message_overhead_tokens: u64,
    /// 系统提示固定开销。
    pub system_prompt_overhead: u64,
}

impl Default for TokenEstimatorConfig {
    fn default() -> Self {
        Self {
            chars_per_token: 3.5,
            message_overhead_tokens: 4,
            system_prompt_overhead: 100,
        }
    }
}

/// Token 估算器。
#[derive(Debug, Clone)]
pub struct TokenEstimator {
    /// 配置。
    config: TokenEstimatorConfig,
}

impl TokenEstimator {
    /// 创建 token 估算器。
    pub fn new(config: TokenEstimatorConfig) -> Self {
        Self { config }
    }

    /// 创建默认估算器。
    pub fn default_estimator() -> Self {
        Self::new(TokenEstimatorConfig::default())
    }

    /// 估算文本的 token 数。
    pub fn estimate_text(&self, text: &str) -> u64 {
        let chars = text.chars().count() as f64;
        (chars / self.config.chars_per_token).ceil() as u64
    }

    /// 估算消息列表的 token 数。
    pub fn estimate_messages(&self, messages: &[Message]) -> u64 {
        let mut total = self.config.system_prompt_overhead;
        for message in messages {
            total += self.config.message_overhead_tokens;
            for block in &message.content {
                total += match block {
                    poem_protocol::ContentBlock::Text { text } => self.estimate_text(text),
                    poem_protocol::ContentBlock::ToolUse {
                        name, input_json, ..
                    } => self.estimate_text(name) + self.estimate_text(input_json),
                    poem_protocol::ContentBlock::ToolResult { content, .. } => {
                        self.estimate_text(content)
                    }
                    poem_protocol::ContentBlock::ToolResultBlocks { content, .. } => content
                        .iter()
                        .map(|block| match block {
                            poem_protocol::ToolResultContentBlock::Text { text } => {
                                self.estimate_text(text)
                            }
                            poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                                self.estimate_text(tool_name) + 4
                            }
                            poem_protocol::ToolResultContentBlock::Image { data, .. } => {
                                ((data.len() as u64) / 1024).clamp(256, 8192)
                            }
                        })
                        .sum(),
                    poem_protocol::ContentBlock::Image { data, .. } => {
                        // Encoded media bytes are not text tokens. Bound the estimate so an
                        // 8 MB photograph cannot trigger millions of fictitious text tokens.
                        ((data.len() as u64) / 1024).clamp(256, 8192)
                    }
                    poem_protocol::ContentBlock::Thinking { thinking, state } => {
                        // Opaque reasoning is real replay input even when its visible summary is empty.
                        let visible = self.estimate_text(thinking);
                        state
                            .as_ref()
                            .map(|state| self.estimate_text(&state.value.to_string()).max(visible))
                            .unwrap_or(visible)
                    }
                    poem_protocol::ContentBlock::Audio { data, .. } => {
                        ((data.len() as u64) / 512).clamp(1024, 32768)
                    }
                    poem_protocol::ContentBlock::Document { data, .. } => {
                        (data.len() as f64 / self.config.chars_per_token) as u64
                    }
                };
            }
        }
        total
    }

    /// 估算请求的总 token 数（输入 + 预估输出）。
    pub fn estimate_request(&self, messages: &[Message], max_output_tokens: u64) -> (u64, u64) {
        let input_tokens = self.estimate_messages(messages);
        let output_tokens = max_output_tokens.min(input_tokens * 2);
        (input_tokens, output_tokens)
    }
}

/// 快速估算文本 token 数（无配置版本）。
pub fn quick_estimate(text: &str) -> u64 {
    let estimator = TokenEstimator::default_estimator();
    estimator.estimate_text(text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn encoded_media_is_not_counted_as_millions_of_text_tokens() {
        let messages = vec![poem_protocol::Message::new(
            poem_protocol::MessageRole::User,
            vec![
                poem_protocol::ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: "A".repeat(8 * 1024 * 1024),
                    detail: None,
                },
                poem_protocol::ContentBlock::Audio {
                    media_type: "audio/wav".into(),
                    data: "A".repeat(20 * 1024 * 1024),
                },
            ],
        )];
        assert!(super::TokenEstimator::default_estimator().estimate_messages(&messages) < 42000);
    }
    use super::*;
    use poem_protocol::{Message, MessageRole};

    #[test]
    fn opaque_reasoning_is_counted_even_without_a_visible_summary() {
        let estimator = TokenEstimator::default_estimator();
        let empty = vec![Message::new(MessageRole::Assistant, vec![])];
        let opaque = vec![Message::new(
            MessageRole::Assistant,
            vec![poem_protocol::ContentBlock::Thinking {
                thinking: String::new(),
                state: Some(poem_protocol::ProviderReasoningState {
                    format: "openai_responses".into(),
                    scope: String::new(),
                    value: serde_json::json!({"encrypted_content":"a".repeat(4096)}),
                }),
            }],
        )];
        assert!(estimator.estimate_messages(&opaque) > estimator.estimate_messages(&empty) + 500);
    }

    #[test]
    fn estimate_text_tokens() {
        let estimator = TokenEstimator::default_estimator();
        // 35 字符 / 3.5 = 10 tokens
        assert_eq!(
            estimator.estimate_text("hello world this is a test message!"),
            10
        );
    }

    #[test]
    fn estimate_chinese_text() {
        let estimator = TokenEstimator::default_estimator();
        // 中文字符每个约 1 token
        let tokens = estimator.estimate_text("你好世界");
        assert!((1..=2).contains(&tokens));
    }

    #[test]
    fn estimate_messages_tokens() {
        let estimator = TokenEstimator::default_estimator();
        let messages = vec![
            Message::text(MessageRole::User, "hello"),
            Message::text(MessageRole::Assistant, "hi there"),
        ];
        let tokens = estimator.estimate_messages(&messages);
        assert!(tokens > 0);
        // 应该包含系统开销 + 消息开销 + 内容
        assert!(tokens >= 100); // system_prompt_overhead
    }

    #[test]
    fn quick_estimate_works() {
        assert!(quick_estimate("test") > 0);
    }
}
