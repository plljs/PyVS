//! System prompt construction for PoemAI.
//!
//! Architecture mirrors TS `prompts.ts` (~900 lines) and Codex `build_prompt`:
//!
//! - **Static sections**: core identity, capabilities, constraints, tool guidance,
//!   risk-action policy, output style — all `const &str` (cacheable, global scope).
//!   定义在 [`static_sections`] 子模块。
//! - **Dynamic boundary**: `SYSTEM_PROMPT_DYNAMIC_BOUNDARY` separates cacheable
//!   static content from per-session content (tools/skills/MCP/memory/output_style).
//! - **Dynamic sections**: 条件渲染的会话相关 section，定义在 [`dynamic_sections`] 子模块。
//!
//! # 重要：生产路径
//!
//! 本模块仅提供**静态/动态段常量**与边界标记。真正的系统提示拼接由 `poem-cli` 的
//! `build_default_system_prompt_with_mcp_providers` 完成,该函数实现了完整的 section 缓存、
//! MCP instructions 注入、运行时状态填充等生产逻辑。GUI/TUI 均通过该路径共享实现。
//!
//! 历史上曾有 `build_system_prompt`/`SectionContext` 等装配器,但因未被生产调用且内容
//! 弱于 CLI 路径,已在 2026-08-08 删除以消除双轨死代码陷阱。

mod dynamic_sections;
mod families;
pub mod family;
pub mod model_refresh;
mod static_sections;

// 模型族提示词：按 provider/model 选择 Claude / GPT / 通用三套静态段。
pub use family::{FamilyPrompt, ModelFamily, detect_family};

// 重导出 section 常量，保持外部 `poem_core::prompts::SECTION_ROLE` 等路径可用。
pub use dynamic_sections::{
    SECTION_BRIEF, SECTION_CYBER_RISK, SECTION_DECK_FRAMEWORK, SECTION_FUNCTION_RESULT_CLEARING,
    SECTION_MEDIA_CONTRACT, SECTION_PROACTIVE, SECTION_SCRATCHPAD, SECTION_SESSION_GUIDANCE,
    SECTION_TOKEN_BUDGET,
};
pub use static_sections::{
    SECTION_CAPABILITIES, SECTION_CONSTRAINTS, SECTION_DESIGN_CONTENT, SECTION_DESIGN_IDENTITY,
    SECTION_DESIGN_OUTPUT, SECTION_FRONTEND_TECH, SECTION_MEMORY_GUIDELINES, SECTION_OUTPUT_STYLE,
    SECTION_RISK_ACTIONS, SECTION_ROLE, SECTION_SAFETY_RECOVERY, SECTION_SECURITY,
    SECTION_TOOLS_GUIDELINES, STATIC_SECTIONS,
};

// ─────────────────────────────────────────────────────────────────────────────
// Constants
// ─────────────────────────────────────────────────────────────────────────────

/// 分隔可缓存（全局作用域）静态内容与会话特定动态内容的边界标记。
/// 对齐 TS `__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__`。
/// 此标记之前的内容可使用 Anthropic `cache_scope: "global"`。
/// 此标记之后的内容包含用户/会话特定内容，不得在全局作用域下缓存。
pub const SYSTEM_PROMPT_DYNAMIC_BOUNDARY: &str =
    poem_agent::builtin_prompts::RUNTIME_CONTEXT_BOUNDARY;

/// 将系统提示按动态边界切分为可缓存块。
///
/// 对齐 TS `splitSysPromptPrefix` + `cacheScope:'global'`：
/// - 边界之前的静态前缀使用 `cache_scope: "global"`（跨会话缓存命中）；
/// - 边界之后的动态后缀（MCP/skills/memory/append）不缓存，仅标 `ephemeral`。
/// - 无边界时无法证明内容是公共静态段，不声明全局缓存范围。
///
/// 返回 `(blocks, plain_text)`：
/// - `blocks` 为结构化 system 数组，可直接注入 `ModelRequest::with_system_blocks`；
/// - `plain_text` 为剥离边界标记后的纯文本，供不使用结构化块的兼容路径使用。
///
/// 生产拼装由 `poem-cli` 的 `render_system_prompt_sections` 完成（边界已嵌入文本），
/// 本函数只负责把拼好的文本按边界切块，不重复拼装逻辑。
pub fn build_system_blocks(system_prompt: &str) -> (Vec<poem_api::SystemPromptBlock>, String) {
    let plain_text = system_prompt
        .replace(SYSTEM_PROMPT_DYNAMIC_BOUNDARY, "")
        .trim()
        .to_string();
    let mut blocks = Vec::new();
    if let Some((static_part, dynamic_part)) =
        system_prompt.split_once(SYSTEM_PROMPT_DYNAMIC_BOUNDARY)
    {
        let static_part = static_part.trim();
        let dynamic_part = dynamic_part.trim();
        if !static_part.is_empty() {
            blocks.push(poem_api::SystemPromptBlock::text_with_cache(
                static_part.to_string(),
                poem_api::CacheControl::ephemeral_with_scope(poem_api::CacheScope::Global),
            ));
        }
        if !dynamic_part.is_empty() {
            blocks.push(poem_api::SystemPromptBlock::text(dynamic_part.to_string()));
        }
    } else if !system_prompt.trim().is_empty() {
        blocks.push(poem_api::SystemPromptBlock::text(
            system_prompt.trim().to_string(),
        ));
    }
    (blocks, plain_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_boundary_and_marks_static_prefix_global() {
        let (blocks, plain) = build_system_blocks(&format!(
            "static instructions\n\n{}\n\ndynamic per-session\n\nmemory",
            SYSTEM_PROMPT_DYNAMIC_BOUNDARY
        ));
        assert_eq!(blocks.len(), 2);
        // 静态前缀带 global cache scope
        let static_block = &blocks[0];
        assert_eq!(static_block.text, "static instructions");
        let cache = static_block.cache_control.as_ref().expect("static cached");
        assert_eq!(cache.scope, Some(poem_api::CacheScope::Global));
        // 动态后缀无 cache_control
        let dynamic_block = &blocks[1];
        assert_eq!(dynamic_block.text, "dynamic per-session\n\nmemory");
        assert!(dynamic_block.cache_control.is_none());
        // 纯文本剥离边界（两侧空行残留为连续换行）
        assert_eq!(
            plain,
            "static instructions\n\n\n\ndynamic per-session\n\nmemory"
        );
    }

    #[test]
    fn without_boundary_does_not_mark_custom_prompt_global() {
        let (blocks, plain) = build_system_blocks("plain system prompt");
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "plain system prompt");
        assert!(blocks[0].cache_control.is_none());
        assert_eq!(plain, "plain system prompt");
    }

    #[test]
    fn empty_prompt_yields_no_blocks() {
        let (blocks, plain) = build_system_blocks("   ");
        assert!(blocks.is_empty());
        assert!(plain.is_empty());
    }
}
