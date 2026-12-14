//! 模型族提示词静态段。
//!
//! 每个子模块只暴露 5 个 `&'static str` 常量，对应 [`super::FamilyPrompt`] 的字段。
//! 文本面向 PoemAI 的实际工具与命令，不直接照搬上游产品名。

#[path = "claude.rs"]
pub mod anthropic;
pub mod generic;
pub mod gpt;
