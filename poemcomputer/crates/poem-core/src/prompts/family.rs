//! 按模型族选择系统提示词的静态段。
//!
//! 不同模型族对系统提示词的结构偏好差异很大：
//!
//! - **Claude 族**：沿用 Claude Code 的分片结构（角色 → 任务执行 → 谨慎执行 →
//!   工具使用 → 语气与代码引用），强调"按用户目标协作、自行判断"。
//! - **GPT 族**：沿用 Codex 的结构（授权判断 → 自主与持久 → 人格与写作 →
//!   计划 → 任务执行 → 校验 → 最终答复格式），强调"先做完可评审的工作再请求许可"。
//! - **其余模型**：沿用 opencode 的通用结构（语气 → 主动性 → 遵循既有约定 →
//!   代码风格 → 任务执行 → 工具使用策略 → 代码引用），强调"极简输出"。
//!
//! 三族共享 PoemAI 自己的动态段（Skills / MCP / 任务 / 多 Agent / 沙盒 /
//! 环境 / 版本控制 / 输出约束），这些段由 `poem-cli` 的装配函数追加，不在本模块。

use super::families;

/// 系统提示词的模型族。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelFamily {
    /// Claude 家族（claude-*、anthropic、sonnet/opus/haiku 别名）。
    Anthropic,
    /// GPT 家族（gpt-*、o1/o3/o4 推理系列、codex、chatgpt）。
    Gpt,
    /// 其余模型（gemini / kimi / qwen / deepseek / 本地模型等）。
    Generic,
}

impl ModelFamily {
    /// 稳定的族名，用于日志、指纹与配置键。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "claude",
            Self::Gpt => "gpt",
            Self::Generic => "generic",
        }
    }
}

impl std::fmt::Display for ModelFamily {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 依据模型 ID 判定所属提示词族。
///
/// 判定只看模型标识的形态，不做任何网络或配置查询，因此可以在提示词装配、
/// 日志、UI 展示等任意位置低成本调用。
///
/// 判定顺序很重要：`codex` 前缀（`gpt-5-codex`）同时包含 `gpt` 与 `codex`，
/// 但两者都归入 GPT 族；`claude` 别名（`sonnet`/`opus`/`haiku`）需要单独匹配，
/// 因为部分网关只暴露别名而不暴露 `claude-` 前缀。
pub fn detect_family(model_id: &str) -> ModelFamily {
    match poem_agent::builtin_prompts::family(model_id) {
        "claude" => ModelFamily::Anthropic,
        "gpt" => ModelFamily::Gpt,
        _ => ModelFamily::Generic,
    }
}

/// 某一模型族的全部静态段。
///
/// 所有字段都是编译期常量，可安全参与 prompt 缓存指纹；运行时会话相关信息
/// （模型名、工作目录、沙盒状态等）由 `Environment` 等动态段承载。
#[derive(Debug, Clone, Copy)]
pub struct FamilyPrompt {
    /// 所属族。
    pub family: ModelFamily,
    /// 角色与身份。
    pub role: &'static str,
    /// 任务执行准则。
    pub doing_tasks: &'static str,
    /// 工作原则：授权边界、可逆性、风险动作。
    pub working_principles: &'static str,
    /// 工具使用准则。
    pub tools: &'static str,
    /// 语气、沟通与代码引用风格。
    pub style: &'static str,
}

impl FamilyPrompt {
    /// 按族取静态段。
    pub fn for_family(family: ModelFamily) -> Self {
        match family {
            ModelFamily::Anthropic => Self {
                family,
                role: families::anthropic::ROLE,
                doing_tasks: families::anthropic::DOING_TASKS,
                working_principles: families::anthropic::WORKING_PRINCIPLES,
                tools: families::anthropic::TOOLS,
                style: families::anthropic::STYLE,
            },
            ModelFamily::Gpt => Self {
                family,
                role: families::gpt::ROLE,
                doing_tasks: families::gpt::DOING_TASKS,
                working_principles: families::gpt::WORKING_PRINCIPLES,
                tools: families::gpt::TOOLS,
                style: families::gpt::STYLE,
            },
            ModelFamily::Generic => Self {
                family,
                role: families::generic::ROLE,
                doing_tasks: families::generic::DOING_TASKS,
                working_principles: families::generic::WORKING_PRINCIPLES,
                tools: families::generic::TOOLS,
                style: families::generic::STYLE,
            },
        }
    }

    /// 按模型 ID 直接取静态段。
    pub fn for_model(model_id: &str) -> Self {
        let prompt = poem_agent::builtin_prompts::for_model(model_id);
        Self {
            family: detect_family(model_id),
            role: &prompt.role,
            doing_tasks: &prompt.doing_tasks,
            working_principles: &prompt.working_principles,
            tools: &prompt.tools,
            style: &prompt.style,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_claude_family() {
        for id in [
            "claude-sonnet-4-5",
            "claude-opus-4-1",
            "anthropic/claude-3-7-sonnet",
            "sonnet",
            "opus",
            "haiku",
            "us.anthropic.claude-sonnet-4-5",
        ] {
            assert_eq!(detect_family(id), ModelFamily::Anthropic, "{id}");
        }
    }

    #[test]
    fn detects_gpt_family() {
        for id in [
            "gpt-5",
            "gpt-5-codex",
            "gpt-4o",
            "chatgpt-4o-latest",
            "o1",
            "o3-mini",
            "o4",
            "openai/gpt-5.2-codex",
        ] {
            assert_eq!(detect_family(id), ModelFamily::Gpt, "{id}");
        }
    }

    #[test]
    fn detects_generic_family() {
        for id in [
            "gemini-2.5-pro",
            "kimi-k2",
            "qwen3-coder",
            "deepseek-v3",
            "llama-3.1-70b",
            "trinity-mini",
            "glm-4.6",
            "",
        ] {
            assert_eq!(detect_family(id), ModelFamily::Generic, "{id}");
        }
    }

    #[test]
    fn reasoning_prefix_does_not_swallow_other_models() {
        // `openai` 以 o 开头但不是推理模型；`o5` 未纳入；`grok` 不是。
        assert_eq!(detect_family("openai-compatible"), ModelFamily::Generic);
        assert_eq!(detect_family("o5"), ModelFamily::Generic);
        assert_eq!(detect_family("grok-4"), ModelFamily::Generic);
    }

    #[test]
    fn every_family_has_all_sections_non_empty() {
        for family in [
            ModelFamily::Anthropic,
            ModelFamily::Gpt,
            ModelFamily::Generic,
        ] {
            let prompt = FamilyPrompt::for_family(family);
            assert_eq!(prompt.family, family);
            for (name, text) in [
                ("role", prompt.role),
                ("doing_tasks", prompt.doing_tasks),
                ("working_principles", prompt.working_principles),
                ("tools", prompt.tools),
                ("style", prompt.style),
            ] {
                assert!(
                    text.trim().len() > 40,
                    "{family:?} 的 {name} 段过短，疑似漏写"
                );
            }
        }
    }

    #[test]
    fn family_sections_are_distinct() {
        let claude = FamilyPrompt::for_family(ModelFamily::Anthropic);
        let gpt = FamilyPrompt::for_family(ModelFamily::Gpt);
        let generic = FamilyPrompt::for_family(ModelFamily::Generic);
        assert_ne!(claude.role, gpt.role);
        assert_ne!(gpt.role, generic.role);
        assert_ne!(claude.doing_tasks, gpt.doing_tasks);
        assert_ne!(gpt.tools, generic.tools);
    }

    #[test]
    fn family_names_are_stable() {
        assert_eq!(ModelFamily::Anthropic.as_str(), "claude");
        assert_eq!(ModelFamily::Gpt.as_str(), "gpt");
        assert_eq!(ModelFamily::Generic.as_str(), "generic");
        assert_eq!(ModelFamily::Gpt.to_string(), "gpt");
    }
}
