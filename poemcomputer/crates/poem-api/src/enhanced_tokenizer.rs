//! 改进的Token估算算法。
//!
//! 基于分析报告，实现更准确的Token估算：
//! - 多语言支持（中英文混合）
//! - 代码Token估算
//! - 工具调用Token估算
//! - 图片Token估算
//!
//! 文件名称：enhanced_tokenizer.rs
//! 作者：JensenLi
//! 时间：2026/6

/// Token估算器。
pub struct EnhancedTokenEstimator {
    /// 英文单词平均Token比例（约0.25）。
    english_ratio: f64,
    /// 中文字符Token比例（约0.5-0.6）。
    chinese_ratio: f64,
    /// 代码Token比例（约0.3-0.4）。
    code_ratio: f64,
    /// 工具调用基础Token。
    tool_call_base: u32,
    /// 图片Token估算（低分辨率）。
    image_tokens_low: u32,
    /// 图片Token估算（高分辨率）。
    image_tokens_high: u32,
}

impl Default for EnhancedTokenEstimator {
    fn default() -> Self {
        Self {
            english_ratio: 0.25,
            chinese_ratio: 0.55,
            code_ratio: 0.35,
            tool_call_base: 10,
            image_tokens_low: 85,
            image_tokens_high: 1105,
        }
    }
}

impl EnhancedTokenEstimator {
    /// 创建新的估算器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 估算文本Token数。
    pub fn estimate_text(&self, text: &str) -> TokenEstimate {
        let mut estimate = TokenEstimate::default();

        // 分析文本组成
        let analysis = self.analyze_text(text);

        // 英文Token
        estimate.english_tokens = (analysis.english_chars as f64 * self.english_ratio) as u32;

        // 中文Token
        estimate.chinese_tokens = (analysis.chinese_chars as f64 * self.chinese_ratio) as u32;

        // 代码Token
        estimate.code_tokens = (analysis.code_chars as f64 * self.code_ratio) as u32;

        // 数字和符号
        estimate.symbol_tokens = (analysis.symbols / 2).max(1) as u32;

        // 总计
        estimate.total = estimate.english_tokens
            + estimate.chinese_tokens
            + estimate.code_tokens
            + estimate.symbol_tokens;

        estimate
    }

    /// 估算工具调用Token数。
    pub fn estimate_tool_call(
        &self,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> TokenEstimate {
        let mut estimate = TokenEstimate::default();

        // 基础Token（工具名 + JSON结构）
        estimate.base_tokens = self.tool_call_base;

        // 工具名Token
        estimate.english_tokens = self.estimate_text(tool_name).total;

        // 参数Token
        let args_str = serde_json::to_string(arguments).unwrap_or_default();
        estimate.code_tokens = self.estimate_text(&args_str).total;

        estimate.total = estimate.base_tokens + estimate.english_tokens + estimate.code_tokens;

        estimate
    }

    /// 估算图片Token数。
    pub fn estimate_image(&self, width: u32, height: u32, detail: ImageDetail) -> TokenEstimate {
        let mut estimate = TokenEstimate::default();

        match detail {
            ImageDetail::Low => {
                estimate.total = self.image_tokens_low;
            }
            ImageDetail::High | ImageDetail::Auto => {
                // 高分辨率模式：基于tiles计算
                let tiles = self.calculate_tiles(width, height);
                // 每个tile约170 tokens，加上基础85
                estimate.total = self
                    .image_tokens_high
                    .max(self.image_tokens_low + (tiles as u32 * 170));
            }
        }

        estimate.image_tokens = Some(estimate.total);
        estimate
    }

    /// 估算消息列表Token数。
    pub fn estimate_messages(&self, messages: &[crate::Message]) -> TokenEstimate {
        let mut estimate = TokenEstimate::default();

        for msg in messages {
            let msg_estimate = self.estimate_message(msg);
            estimate.total += msg_estimate.total;
            estimate.english_tokens += msg_estimate.english_tokens;
            estimate.chinese_tokens += msg_estimate.chinese_tokens;
            estimate.code_tokens += msg_estimate.code_tokens;
        }

        // 添加消息结构开销（每条消息约4 tokens）
        estimate.base_tokens = (messages.len() * 4) as u32;
        estimate.total += estimate.base_tokens;

        estimate
    }

    /// 估算单条消息Token数。
    fn estimate_message(&self, message: &crate::Message) -> TokenEstimate {
        let mut estimate = TokenEstimate::default();

        // 角色
        estimate.base_tokens = 1;

        // 内容 - Message.content 是 Vec<ContentBlock>
        for block in &message.content {
            match block {
                poem_protocol::ContentBlock::Text { text } => {
                    let text_estimate = self.estimate_text(text);
                    estimate.english_tokens += text_estimate.english_tokens;
                    estimate.chinese_tokens += text_estimate.chinese_tokens;
                    estimate.code_tokens += text_estimate.code_tokens;
                    estimate.symbol_tokens += text_estimate.symbol_tokens;
                }
                poem_protocol::ContentBlock::Image { .. } => {
                    // 图片Token
                    estimate.image_tokens =
                        Some(estimate.image_tokens.unwrap_or(0) + self.image_tokens_low);
                }
                _ => {}
            }
        }

        estimate.total = estimate.english_tokens
            + estimate.chinese_tokens
            + estimate.code_tokens
            + estimate.symbol_tokens
            + estimate.base_tokens
            + estimate.image_tokens.unwrap_or(0);

        estimate
    }

    /// 分析文本组成。
    fn analyze_text(&self, text: &str) -> TextAnalysis {
        let mut analysis = TextAnalysis::default();

        for ch in text.chars() {
            if Self::is_chinese_char(ch) {
                analysis.chinese_chars += 1;
            } else if ch.is_ascii_alphabetic() {
                analysis.english_chars += 1;
            } else if Self::is_code_char(ch) {
                analysis.code_chars += 1;
            } else if !ch.is_whitespace() {
                analysis.symbols += 1;
            }
        }

        analysis
    }

    /// 判断是否为中文字符。
    fn is_chinese_char(ch: char) -> bool {
        matches!(ch,
            '\u{4E00}'..='\u{9FFF}' |    // CJK统一汉字
            '\u{3400}'..='\u{4DBF}' |    // CJK扩展A
            '\u{20000}'..='\u{2A6DF}' |  // CJK扩展B
            '\u{2A700}'..='\u{2B73F}' |  // CJK扩展C
            '\u{2B740}'..='\u{2B81F}' |  // CJK扩展D
            '\u{2B820}'..='\u{2CEAF}' |  // CJK扩展E
            '\u{F900}'..='\u{FAFF}' |    // CJK兼容汉字
            '\u{2F800}'..='\u{2FA1F}'    // CJK兼容补充
        )
    }

    /// 判断是否为代码字符。
    fn is_code_char(ch: char) -> bool {
        matches!(
            ch,
            '{' | '}'
                | '['
                | ']'
                | '('
                | ')'
                | ';'
                | ':'
                | '='
                | '+'
                | '-'
                | '*'
                | '/'
                | '<'
                | '>'
                | '!'
                | '&'
                | '|'
                | '^'
                | '~'
                | '%'
                | '@'
                | '#'
                | '$'
                | '\\'
        )
    }

    /// 计算图片tiles数量。
    fn calculate_tiles(&self, width: u32, height: u32) -> usize {
        // 每个tile 512x512
        let tiles_x = (width as f64 / 512.0).ceil() as usize;
        let tiles_y = (height as f64 / 512.0).ceil() as usize;

        // 最大tiles数量限制
        let max_tiles = 4;
        (tiles_x * tiles_y).min(max_tiles)
    }
}

/// Token估算结果。
#[derive(Debug, Clone, Default)]
pub struct TokenEstimate {
    /// 总Token数。
    pub total: u32,
    /// 英文Token数。
    pub english_tokens: u32,
    /// 中文Token数。
    pub chinese_tokens: u32,
    /// 代码Token数。
    pub code_tokens: u32,
    /// 符号Token数。
    pub symbol_tokens: u32,
    /// 基础Token数。
    pub base_tokens: u32,
    /// 图片Token数。
    pub image_tokens: Option<u32>,
}

/// 文本分析结果。
#[derive(Debug, Clone, Default)]
struct TextAnalysis {
    /// 英文字符数。
    english_chars: usize,
    /// 中文字符数。
    chinese_chars: usize,
    /// 代码字符数。
    code_chars: usize,
    /// 符号数。
    symbols: usize,
}

/// 图片细节级别。
#[derive(Debug, Clone, Copy)]
pub enum ImageDetail {
    /// 低分辨率。
    Low,
    /// 高分辨率。
    High,
    /// 自动。
    Auto,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_estimate_english_text() {
        let estimator = EnhancedTokenEstimator::new();
        let estimate = estimator.estimate_text("Hello world, this is a test.");

        // 英文约0.25比例
        assert!(estimate.english_tokens > 0);
        assert!(estimate.total > 0);
    }

    #[test]
    fn test_estimate_chinese_text() {
        let estimator = EnhancedTokenEstimator::new();
        let estimate = estimator.estimate_text("你好世界，这是一个测试。");

        // 中文约0.55比例
        assert!(estimate.chinese_tokens > 0);
        assert!(estimate.total > 0);
    }

    #[test]
    fn test_estimate_mixed_text() {
        let estimator = EnhancedTokenEstimator::new();
        let estimate = estimator.estimate_text("Hello 世界, this is 测试。");

        assert!(estimate.english_tokens > 0);
        assert!(estimate.chinese_tokens > 0);
    }

    #[test]
    fn test_estimate_code() {
        let estimator = EnhancedTokenEstimator::new();
        let estimate = estimator.estimate_text("fn main() { println!(\"Hello\"); }");

        assert!(estimate.code_tokens > 0);
    }

    #[test]
    fn test_estimate_tool_call() {
        let estimator = EnhancedTokenEstimator::new();
        let args = serde_json::json!({
            "path": "/home/user/file.txt",
            "encoding": "utf-8"
        });

        let estimate = estimator.estimate_tool_call("Read", &args);

        assert!(estimate.total > 0);
        assert!(estimate.base_tokens >= 10);
    }

    #[test]
    fn test_estimate_image_low() {
        let estimator = EnhancedTokenEstimator::new();
        let estimate = estimator.estimate_image(800, 600, ImageDetail::Low);

        assert_eq!(estimate.total, 85);
    }

    #[test]
    fn test_estimate_image_high() {
        let estimator = EnhancedTokenEstimator::new();
        let estimate = estimator.estimate_image(1024, 1024, ImageDetail::High);

        // 高分辨率模式应该有更多tokens
        assert!(estimate.total > 85);
    }
}
