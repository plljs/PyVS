//! PoemAI API 类型定义模块。
//!
//! 本 crate 提供模型 provider 抽象、测试 provider 和 HTTP provider 边界。
//! HTTP provider 使用 reqwest 发起 HTTP 请求，支持 SSE 流式响应和自动重试；
//! 测试 provider 仅用于单元测试和 fixture。
//!
//! 文件名称：$filename
//! 作者：JensenLi
//! 时间：2026/6
//! 模型 extended thinking 配置。
//!
//! 本模块对齐 TS `utils/thinking.ts`，集中管理 thinking 的启用状态、预算和 API 参数渲染。
//! `ThinkingConfig` 只描述请求意图，实际是否被 provider 发送由请求构造逻辑决定。

/// Thinking 模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingMode {
    /// 关闭 thinking。
    #[default]
    Off,
    /// 开启 thinking（标准模式）。
    On,
    /// 开启 thinking（深度思考模式）。
    Deep,
}

impl ThinkingMode {
    /// 判断是否开启 thinking。
    pub fn is_enabled(&self) -> bool {
        matches!(self, ThinkingMode::On | ThinkingMode::Deep)
    }

    /// 获取 thinking 预算 token 数。
    pub fn budget_tokens(&self) -> u64 {
        match self {
            ThinkingMode::Off => 0,
            ThinkingMode::On => 10_000,
            ThinkingMode::Deep => 30_000,
        }
    }
}

/// Thinking 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingConfig {
    /// Thinking 模式。
    pub mode: ThinkingMode,
    /// 是否在响应中包含 thinking 内容。
    pub include_thinking: bool,
}

impl ThinkingConfig {
    /// 创建 thinking 配置。
    pub fn new(mode: ThinkingMode) -> Self {
        Self {
            mode,
            include_thinking: true,
        }
    }

    /// 创建关闭 thinking 的配置。
    pub fn off() -> Self {
        Self::new(ThinkingMode::Off)
    }

    /// 创建开启 thinking 的配置。
    pub fn on() -> Self {
        Self::new(ThinkingMode::On)
    }

    /// 创建深度思考配置。
    pub fn deep() -> Self {
        Self::new(ThinkingMode::Deep)
    }

    /// 判断是否开启 thinking。
    pub fn is_enabled(&self) -> bool {
        self.mode.is_enabled()
    }

    /// 获取 thinking 预算 token 数。
    pub fn budget_tokens(&self) -> u64 {
        self.mode.budget_tokens()
    }

    /// 渲染为 API 请求参数。
    pub fn to_api_param(&self) -> Option<String> {
        if self.is_enabled() {
            Some(format!(
                r#"{{"type":"enabled","budget_tokens":{}}}"#,
                self.budget_tokens()
            ))
        } else {
            None
        }
    }
}

impl Default for ThinkingConfig {
    fn default() -> Self {
        Self::off()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_mode_budget() {
        assert_eq!(ThinkingMode::Off.budget_tokens(), 0);
        assert_eq!(ThinkingMode::On.budget_tokens(), 10_000);
        assert_eq!(ThinkingMode::Deep.budget_tokens(), 30_000);
    }

    #[test]
    fn thinking_mode_enabled() {
        assert!(!ThinkingMode::Off.is_enabled());
        assert!(ThinkingMode::On.is_enabled());
        assert!(ThinkingMode::Deep.is_enabled());
    }

    #[test]
    fn thinking_config_api_param() {
        let config = ThinkingConfig::off();
        assert_eq!(config.to_api_param(), None);

        let config = ThinkingConfig::on();
        let param = config.to_api_param().unwrap();
        assert!(param.contains("10000"));

        let config = ThinkingConfig::deep();
        let param = config.to_api_param().unwrap();
        assert!(param.contains("30000"));
    }
}
