//! PoemAI 核心常量定义模块。
//!
//! 集中管理项目中的常量定义，避免重复定义。
//!
//! 文件名称：constants.rs
//! 作者：JensenLi
//! 时间：2026/6

/// 最大输出恢复限制。
///
/// 对应旧实现 query.ts 中的 MAX_OUTPUT_TOKENS_RECOVERY_LIMIT = 3。
/// 当模型输出达到 max_tokens 时，查询循环可以尝试恢复最多 3 次。
pub const MAX_OUTPUT_TOKENS_RECOVERY_LIMIT: u32 = 3;

/// 最大工具循环轮数。
///
/// 防止模型陷入无限工具调用循环。
/// 可通过环境变量 POEM_MAX_TOOL_LOOP_TURNS 覆盖。
/// 默认无限制（u32::MAX），与 TS 版本 maxTurns=undefined 行为一致。
/// 当环境变量设为 0 时也表示无限制。
pub const MAX_TOOL_LOOP_TURNS: u32 = u32::MAX;

/// 获取有效的最大工具循环轮数。
///
/// 优先使用环境变量 POEM_MAX_TOOL_LOOP_TURNS，否则返回 u32::MAX（无限制）。
/// 当环境变量值为 0 时也视为无限制。
pub fn effective_max_tool_loop_turns() -> u32 {
    std::env::var("POEM_MAX_TOOL_LOOP_TURNS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n != 0) // 0 表示无限制
        .unwrap_or(u32::MAX) // 未设置或解析失败时也无限制
}

/// 默认查询超时时间（秒）。
pub const DEFAULT_QUERY_TIMEOUT_SECS: u64 = 300;

/// 默认工具超时时间（秒）。
pub const DEFAULT_TOOL_TIMEOUT_SECS: u64 = 30;

/// 默认最大输出 token 数。
pub const DEFAULT_MAX_TOKENS: u32 = 16384;

/// max_output_tokens slot-reservation 默认上限。
///
/// 对应旧实现 `utils/context.ts` 中的 `CAPPED_DEFAULT_MAX_TOKENS = 8_000`。
pub const CAPPED_DEFAULT_MAX_TOKENS: usize = 8_000;

/// max_output_tokens 升级重试目标。
///
/// 对应旧实现 `utils/context.ts` 中的 `ESCALATED_MAX_TOKENS = 64_000`。
pub const ESCALATED_MAX_TOKENS: usize = 64_000;

/// Prompt 过长错误消息标识列表。
///
/// 包含各模型 provider 可能返回的 prompt 过长错误消息模式。
pub const PROMPT_TOO_LONG_PATTERNS: &[&str] = &[
    "prompt is too long",
    "context_length_exceeded",
    "request too large",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_limit_is_three() {
        assert_eq!(MAX_OUTPUT_TOKENS_RECOVERY_LIMIT, 3);
    }

    #[test]
    fn tool_loop_turns_is_eight() {
        assert_eq!(MAX_TOOL_LOOP_TURNS, u32::MAX);
    }

    #[test]
    fn default_timeout_is_reasonable() {
        assert!(DEFAULT_QUERY_TIMEOUT_SECS >= 60);
        assert!(DEFAULT_TOOL_TIMEOUT_SECS >= 10);
    }

    #[test]
    fn prompt_too_long_patterns_non_empty() {
        assert!(!PROMPT_TOO_LONG_PATTERNS.is_empty());
        assert!(PROMPT_TOO_LONG_PATTERNS.contains(&"prompt is too long"));
    }
}
