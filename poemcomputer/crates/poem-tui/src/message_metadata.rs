//! 消息元数据组件。
//!
//! 提供消息时间戳、模型标签、token 使用等元数据的渲染。

use crate::{TextStyle, TuiColor, UiNode};

/// 消息时间戳。
#[derive(Debug, Clone, PartialEq)]
pub struct MessageTimestamp {
    /// 时间戳文本。
    pub display: String,
    /// 相对时间。
    pub relative: String,
}

impl MessageTimestamp {
    /// 创建时间戳。
    pub fn new(display: impl Into<String>, relative: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            relative: relative.into(),
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        UiNode::styled_text(
            format!("{} ({})", self.display, self.relative),
            TextStyle::dim(),
        )
    }
}

/// 消息模型标签。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelLabel {
    /// 模型名称。
    pub model: String,
    /// 是否使用快速模式。
    pub fast_mode: bool,
    /// effort 级别。
    pub effort: Option<String>,
}

impl ModelLabel {
    /// 创建模型标签。
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            fast_mode: false,
            effort: None,
        }
    }

    /// 设置快速模式。
    pub fn with_fast_mode(mut self, fast: bool) -> Self {
        self.fast_mode = fast;
        self
    }

    /// 设置 effort。
    pub fn with_effort(mut self, effort: impl Into<String>) -> Self {
        self.effort = Some(effort.into());
        self
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut parts = vec![UiNode::styled_text(&self.model, TextStyle::dim())];

        if self.fast_mode {
            parts.push(UiNode::styled_text(
                " ⚡",
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        if let Some(ref effort) = self.effort {
            parts.push(UiNode::styled_text(
                format!(" [{}]", effort),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }
}

/// 消息 token 使用信息。
#[derive(Debug, Clone, PartialEq)]
pub struct MessageTokenUsage {
    /// 输入 token。
    pub input_tokens: u64,
    /// 输出 token。
    pub output_tokens: u64,
    /// 缓存 token。
    pub cached_tokens: u64,
    /// 成本。
    pub cost: Option<f64>,
}

impl MessageTokenUsage {
    /// 创建 token 使用。
    pub fn new(input: u64, output: u64) -> Self {
        Self {
            input_tokens: input,
            output_tokens: output,
            cached_tokens: 0,
            cost: None,
        }
    }

    /// 总 token 数。
    pub fn total(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    /// 格式化 token 数量。
    fn format_tokens(tokens: u64) -> String {
        if tokens >= 1_000_000 {
            format!("{:.1}M", tokens as f64 / 1_000_000.0)
        } else if tokens >= 1_000 {
            format!("{:.1}K", tokens as f64 / 1_000.0)
        } else {
            format!("{}", tokens)
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut parts = vec![UiNode::styled_text(
            format!(
                "{}↑ {}↓",
                Self::format_tokens(self.input_tokens),
                Self::format_tokens(self.output_tokens)
            ),
            TextStyle::dim(),
        )];

        if self.cached_tokens > 0 {
            parts.push(UiNode::styled_text(
                format!(" ({} cached)", Self::format_tokens(self.cached_tokens)),
                TextStyle::color(TuiColor::Success),
            ));
        }

        if let Some(cost) = self.cost {
            parts.push(UiNode::styled_text(
                format!(" ${:.4}", cost),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        UiNode::row(parts)
    }
}

/// 消息元数据组合。
#[derive(Debug, Clone, PartialEq)]
pub struct MessageMetadata {
    /// 时间戳。
    pub timestamp: Option<MessageTimestamp>,
    /// 模型标签。
    pub model: Option<ModelLabel>,
    /// Token 使用。
    pub token_usage: Option<MessageTokenUsage>,
}

impl MessageMetadata {
    /// 创建空元数据。
    pub fn new() -> Self {
        Self {
            timestamp: None,
            model: None,
            token_usage: None,
        }
    }

    /// 渲染元数据行。
    pub fn render(&self) -> UiNode {
        let mut parts = Vec::new();

        if let Some(ref ts) = self.timestamp {
            parts.push(ts.render());
        }

        if let Some(ref model) = self.model {
            if !parts.is_empty() {
                parts.push(UiNode::styled_text(" · ", TextStyle::dim()));
            }
            parts.push(model.render());
        }

        if let Some(ref usage) = self.token_usage {
            if !parts.is_empty() {
                parts.push(UiNode::styled_text(" · ", TextStyle::dim()));
            }
            parts.push(usage.render());
        }

        if parts.is_empty() {
            UiNode::EmptyLine
        } else {
            UiNode::row(parts)
        }
    }
}

impl Default for MessageMetadata {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_timestamp_new() {
        let ts = MessageTimestamp::new("2024-01-15 10:30", "2 hours ago");
        assert_eq!(ts.display, "2024-01-15 10:30");
        assert_eq!(ts.relative, "2 hours ago");
    }

    #[test]
    fn model_label_new() {
        let label = ModelLabel::new("claude-sonnet")
            .with_fast_mode(true)
            .with_effort("high");
        assert_eq!(label.model, "claude-sonnet");
        assert!(label.fast_mode);
        assert_eq!(label.effort.as_deref(), Some("high"));
    }

    #[test]
    fn token_usage_new() {
        let usage = MessageTokenUsage::new(1000, 500);
        assert_eq!(usage.total(), 1500);
    }

    #[test]
    fn token_usage_format() {
        assert_eq!(MessageTokenUsage::format_tokens(500), "500");
        assert_eq!(MessageTokenUsage::format_tokens(5000), "5.0K");
        assert_eq!(MessageTokenUsage::format_tokens(1_500_000), "1.5M");
    }

    #[test]
    fn message_metadata_empty() {
        let meta = MessageMetadata::new();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&meta.render());
        assert!(output.trim().is_empty());
    }

    #[test]
    fn message_metadata_full() {
        let mut meta = MessageMetadata::new();
        meta.timestamp = Some(MessageTimestamp::new("10:30", "just now"));
        meta.model = Some(ModelLabel::new("gpt-4").with_fast_mode(true));
        meta.token_usage = Some(MessageTokenUsage::new(1000, 500));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&meta.render());
        assert!(output.contains("10:30"));
        assert!(output.contains("gpt-4"));
    }

    #[test]
    fn model_label_render() {
        let label = ModelLabel::new("claude-opus");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&label.render());
        assert!(output.contains("claude-opus"));
    }

    #[test]
    fn token_usage_with_cache() {
        let mut usage = MessageTokenUsage::new(1000, 500);
        usage.cached_tokens = 300;
        usage.cost = Some(0.01);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&usage.render());
        assert!(output.contains("cached"));
        assert!(output.contains("$0.01"));
    }
}
