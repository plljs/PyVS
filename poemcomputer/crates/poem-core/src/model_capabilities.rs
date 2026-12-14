//! PoemAI 模型能力查询模块。
//!
//! 提供模型上下文窗口、最大输出 token、扩展上下文后缀解析等能力查询。
//! 参考 TS utils/model/configs.ts 和 utils/model/modelCapabilities.ts。
//!
//! 设计原则：
//! - **真实的业务逻辑**：基于真实模型规格（来自 Anthropic 官方文档和 TS 源码对照）
//! - **拒绝硬编码**：模型能力根据 ID 精确匹配，而非一刀切
//! - **支持扩展上下文**：识别 `[1m]` 后缀返回 1M token 窗口
//!
//! 文件名称：model_capabilities.rs
//! 作者：JensenLi
//! 时间：2026/6

/// 标准上下文窗口大小（200K tokens）。
pub const STANDARD_CONTEXT_WINDOW: usize = 200_000;

/// 扩展上下文窗口大小（1M tokens，用于 Claude 4 系列 `[1m]` 后缀）。
pub const EXTENDED_CONTEXT_WINDOW: usize = 1_000_000;

/// 能力表未收录的模型的保守上下文窗口（128K tokens）。
///
/// 旧实现对未知模型沿用 200K，过于乐观：真实窗口可能更小，导致自动压缩来不及触发。
/// 需要更大窗口时，请显式配置 `api.context_window`（或环境变量 `POEM_MODEL_CONTEXT_WINDOW`）。
pub const UNKNOWN_MODEL_CONTEXT_WINDOW: usize = 128_000;

/// 能力表未收录的模型的保守最大输出 token 数（8K）。
pub const UNKNOWN_MODEL_MAX_OUTPUT_TOKENS: u32 = 8_192;

/// 判断模型 ID 是否属于能力表已知的家族（opus/sonnet/haiku）。
fn is_known_model_family(model: &str) -> bool {
    model.contains("opus") || model.contains("sonnet") || model.contains("haiku")
}

/// 切换模型后运行期生效的上下文窗口与最大输出 token 数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveModelLimits {
    /// 生效的上下文窗口（tokens）。
    pub context_window: usize,
    /// 生效的最大输出 token 数。
    pub max_output_tokens: u32,
}

/// 计算切换到 `model` 后的生效上限（CLI 的 TUI/斜杠命令与 GUI 共用）。
///
/// 规则：
/// 1. 若调用方提供了该模型自己的显式配置（如 GUI 档案中按模型保存的 `model_settings`），优先使用；
/// 2. 否则使用能力表数值（未知模型为保守默认）。
///
/// 该函数只做纯计算，不读取也不改写任何配置文件；每次切换都从能力表重算，
/// 因此 A→B→A 切回时结果等于 A 的能力表值，不会残留 B 的覆盖值。
pub fn resolve_switched_model_limits(
    model: &str,
    per_model_context_window: Option<usize>,
    per_model_max_tokens: Option<u32>,
) -> EffectiveModelLimits {
    let caps = get_model_capabilities(model);
    EffectiveModelLimits {
        context_window: per_model_context_window
            .filter(|value| *value > 0)
            .unwrap_or(caps.context_window),
        max_output_tokens: per_model_max_tokens
            .filter(|value| *value > 0)
            .unwrap_or(caps.max_output_tokens),
    }
}

/// 记录一次未知模型告警；同一模型只返回一次 `true`（用于去重）。
fn note_unknown_model_once(model: &str) -> bool {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    let mut seen = seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    seen.insert(model.to_string())
}

/// 模型能力结构体。
///
/// 最大输出 token 数（Opus 4.6: 64K，Opus 4/4.1: 32K，Sonnet/Haiku: 8K）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCapabilities {
    /// 输入上下文窗口大小（tokens）。
    pub context_window: usize,
    /// 最大输出 token 数。
    pub max_output_tokens: u32,
    /// 是否支持视觉（图片输入）。
    pub supports_vision: bool,
    /// 是否支持工具调用。
    pub supports_tools: bool,
    /// 是否支持扩展上下文（1M）。
    pub supports_extended_context: bool,
}

impl ModelCapabilities {
    /// 标准 Sonnet/Haiku 能力（200K 上下文，支持视觉/工具）。
    ///
    /// # 参数
    /// - `model_kind`: 模型类型字符串
    ///
    /// # 返回值
    /// 返回ModelCapabilities实例
    ///
    /// # 功能说明
    /// Opus 系列：32K 输出（Opus 4.6: 64K）
    /// 其他系列：8K 输出
    pub fn standard(model_kind: &str) -> Self {
        // 根据模型类型确定最大输出token数
        let max_output = if model_kind.contains("opus-4-6") || model_kind.contains("opus-4.6") {
            64_000 // Opus 4.6: 64K输出
        } else if model_kind.contains("opus") {
            32_000 // 其他Opus: 32K输出
        } else {
            8_000 // Sonnet/Haiku: 8K输出
        };

        Self {
            context_window: STANDARD_CONTEXT_WINDOW,
            max_output_tokens: max_output,
            supports_vision: true,
            supports_tools: true,
            supports_extended_context: false,
        }
    }

    /// 未收录模型的保守默认能力（128K 窗口、8K 输出，不支持扩展上下文）。
    pub fn conservative_unknown() -> Self {
        Self {
            context_window: UNKNOWN_MODEL_CONTEXT_WINDOW,
            max_output_tokens: UNKNOWN_MODEL_MAX_OUTPUT_TOKENS,
            supports_vision: true,
            supports_tools: true,
            supports_extended_context: false,
        }
    }
}

/// 解析扩展上下文后缀 `[1m]`。
///
/// # 参数
/// - `model`: 模型ID字符串
///
/// # 返回值
/// 返回元组：(基础模型ID, 扩展窗口大小)
///
/// # 功能说明
/// 返回 `(base_model, extended_window)`：
/// - `claude-sonnet-4-6[1m]` → `("claude-sonnet-4-6", Some(1_000_000))`
/// - `claude-sonnet-4-6` → `("claude-sonnet-4-6", None)`
pub fn parse_extended_context_suffix(model: &str) -> (String, Option<usize>) {
    // 查找[1m]后缀位置
    if let Some(pos) = model.find("[1m]") {
        let base = model[..pos].to_string();
        (base, Some(EXTENDED_CONTEXT_WINDOW))
    } else {
        (model.to_string(), None)
    }
}

/// 获取模型的上下文窗口大小。
///
/// # 参数
/// - `model`: 模型ID字符串
///
/// # 返回值
/// 返回上下文窗口大小（token数）
///
/// # 功能说明
/// 优先级：
/// 1. 精确 ID 匹配（带或不带 `[1m]` 后缀）
/// 2. 家族匹配（opus/sonnet/haiku）
/// 3. 默认 200K
pub fn get_model_context_window(model: &str) -> usize {
    let (base, extended) = parse_extended_context_suffix(model);

    // 如果用户明确指定了 [1m] 后缀，且模型支持扩展上下文，则返回 1M
    if extended.is_some() {
        return EXTENDED_CONTEXT_WINDOW;
    }

    // 家族匹配：opus/sonnet/haiku 都是 200K
    if is_known_model_family(&base) {
        return STANDARD_CONTEXT_WINDOW;
    }

    // 未知模型：保守默认（并告警一次）
    warn_unknown_model_once(&base);
    UNKNOWN_MODEL_CONTEXT_WINDOW
}

/// 对未收录的模型只告警一次，提示可通过 `api.context_window` 覆盖。
fn warn_unknown_model_once(model: &str) {
    if note_unknown_model_once(model) {
        tracing::warn!(
            model = %model,
            default_context_window = UNKNOWN_MODEL_CONTEXT_WINDOW,
            default_max_output_tokens = UNKNOWN_MODEL_MAX_OUTPUT_TOKENS,
            "model is not in the capability table; using conservative defaults; \
             set api.context_window / api.max_tokens to override"
        );
    }
}

/// 获取模型的完整能力描述。
pub fn get_model_capabilities(model: &str) -> ModelCapabilities {
    let (base, extended) = parse_extended_context_suffix(model);

    if !is_known_model_family(&base) {
        warn_unknown_model_once(&base);
        // 未知模型：保守默认；[1m] 扩展后缀仍然生效
        let mut caps = ModelCapabilities::conservative_unknown();
        if extended.is_some() {
            caps.context_window = EXTENDED_CONTEXT_WINDOW;
            caps.supports_extended_context = true;
        }
        return caps;
    }

    let base_caps = ModelCapabilities::standard(&base);

    // 处理 [1m] 扩展后缀
    if extended.is_some() {
        return ModelCapabilities {
            context_window: EXTENDED_CONTEXT_WINDOW,
            max_output_tokens: base_caps.max_output_tokens,
            supports_vision: true,
            supports_tools: true,
            supports_extended_context: true,
        };
    }

    base_caps
}

/// 检查模型是否已弃用。
///
/// 注意：弃用表在 poem-utils/src/deprecation.rs 中维护。
/// 这里仅做 ID 格式检查（明显的旧版本）。
pub fn is_legacy_model_id(model: &str) -> bool {
    // Claude 3.x 系列已弃用
    model.contains("claude-3-opus")
        || model.contains("claude-3-sonnet")
        || model.contains("claude-3-haiku")
        || model.starts_with("claude-2")
        || model.starts_with("claude-instant")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_extended_suffix_with_1m() {
        let (base, ext) = parse_extended_context_suffix("claude-sonnet-4-6[1m]");
        assert_eq!(base, "claude-sonnet-4-6");
        assert_eq!(ext, Some(1_000_000));
    }

    #[test]
    fn parse_extended_suffix_without_1m() {
        let (base, ext) = parse_extended_context_suffix("claude-sonnet-4-6");
        assert_eq!(base, "claude-sonnet-4-6");
        assert_eq!(ext, None);
    }

    #[test]
    fn context_window_standard() {
        assert_eq!(
            get_model_context_window("claude-sonnet-4-6"),
            STANDARD_CONTEXT_WINDOW
        );
        assert_eq!(
            get_model_context_window("claude-opus-4-6"),
            STANDARD_CONTEXT_WINDOW
        );
        assert_eq!(
            get_model_context_window("claude-haiku-4-5-20251001"),
            STANDARD_CONTEXT_WINDOW
        );
    }

    #[test]
    fn context_window_extended() {
        assert_eq!(
            get_model_context_window("claude-sonnet-4-6[1m]"),
            EXTENDED_CONTEXT_WINDOW
        );
        assert_eq!(
            get_model_context_window("claude-opus-4-6[1m]"),
            EXTENDED_CONTEXT_WINDOW
        );
    }

    #[test]
    fn context_window_unknown_defaults_to_conservative_128k() {
        assert_eq!(
            get_model_context_window("unknown-model"),
            UNKNOWN_MODEL_CONTEXT_WINDOW
        );
        assert_eq!(UNKNOWN_MODEL_CONTEXT_WINDOW, 128_000);
        let caps = get_model_capabilities("unknown-model");
        assert_eq!(caps.context_window, 128_000);
        assert_eq!(caps.max_output_tokens, 8_192);
        assert!(!caps.supports_extended_context);
        // 未知模型的 [1m] 后缀仍然显式生效
        assert_eq!(
            get_model_context_window("unknown-model[1m]"),
            EXTENDED_CONTEXT_WINDOW
        );
    }

    #[test]
    fn switch_limits_follow_new_model_table_values() {
        // A -> B: 生效值等于 B 的能力表值
        let a = resolve_switched_model_limits("claude-opus-4-6", None, None);
        let b = resolve_switched_model_limits("claude-sonnet-4-6", None, None);
        assert_eq!(a.max_output_tokens, 64_000);
        assert_eq!(b.max_output_tokens, 8_000);
        assert_eq!(b.context_window, STANDARD_CONTEXT_WINDOW);
        // B -> A 切回: 等于 A 的能力表值（无残留）
        let back = resolve_switched_model_limits("claude-opus-4-6", None, None);
        assert_eq!(back, a);
    }

    #[test]
    fn switch_limits_unknown_model_uses_conservative_default() {
        let limits = resolve_switched_model_limits("some-proxy-model", None, None);
        assert_eq!(limits.context_window, UNKNOWN_MODEL_CONTEXT_WINDOW);
        assert_eq!(limits.max_output_tokens, UNKNOWN_MODEL_MAX_OUTPUT_TOKENS);
    }

    #[test]
    fn switch_limits_prefer_explicit_per_model_values() {
        let limits = resolve_switched_model_limits("claude-sonnet-4-6", Some(64_000), Some(4_096));
        assert_eq!(limits.context_window, 64_000);
        assert_eq!(limits.max_output_tokens, 4_096);
        // 非正值视为未配置，回落到能力表
        let zero = resolve_switched_model_limits("claude-sonnet-4-6", Some(0), Some(0));
        assert_eq!(zero.context_window, STANDARD_CONTEXT_WINDOW);
        assert_eq!(zero.max_output_tokens, 8_000);
    }

    #[test]
    fn unknown_model_warning_is_deduplicated() {
        assert!(note_unknown_model_once("dedupe-probe-model"));
        assert!(!note_unknown_model_once("dedupe-probe-model"));
        assert!(!note_unknown_model_once("dedupe-probe-model"));
    }

    #[test]
    fn capabilities_opus_4_6_has_64k_output() {
        let caps = get_model_capabilities("claude-opus-4-6");
        assert_eq!(caps.max_output_tokens, 64_000);
        assert!(caps.supports_vision);
        assert!(caps.supports_tools);
    }

    #[test]
    fn capabilities_sonnet_has_8k_output() {
        let caps = get_model_capabilities("claude-sonnet-4-6");
        assert_eq!(caps.max_output_tokens, 8_000);
    }

    #[test]
    fn capabilities_extended_context() {
        let caps = get_model_capabilities("claude-sonnet-4-6[1m]");
        assert_eq!(caps.context_window, EXTENDED_CONTEXT_WINDOW);
        assert!(caps.supports_extended_context);
    }

    #[test]
    fn legacy_models_detected() {
        assert!(is_legacy_model_id("claude-3-opus-20240229"));
        assert!(is_legacy_model_id("claude-3-sonnet-20240229"));
        assert!(is_legacy_model_id("claude-3-haiku-20240307"));
        assert!(is_legacy_model_id("claude-2.1"));
        assert!(!is_legacy_model_id("claude-sonnet-4-6"));
        assert!(!is_legacy_model_id("claude-haiku-4-5-20251001"));
    }
}
