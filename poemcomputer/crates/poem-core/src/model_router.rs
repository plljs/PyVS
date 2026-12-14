//! Per-turn model routing with explicit precedence and provider boundaries.

use crate::model_capabilities::get_model_capabilities;
use poem_protocol::ContentBlock;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TaskClass {
    #[default]
    Auto,
    Code,
    Conversation,
    Math,
    Vision,
    Compaction,
    Critique,
}

impl TaskClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Code => "code",
            Self::Conversation => "conversation",
            Self::Math => "math",
            Self::Vision => "vision",
            Self::Compaction => "compaction",
            Self::Critique => "critique",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRoute {
    pub provider: String,
    pub model: String,
    pub max_tokens: Option<usize>,
    pub temperature: Option<f32>,
}

impl ModelRoute {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Result<Self, String> {
        let provider = provider.into();
        let model = model.into();
        if provider.trim().is_empty() {
            return Err("model route provider cannot be empty".to_string());
        }
        if model.trim().is_empty() {
            return Err("model route model cannot be empty".to_string());
        }
        Ok(Self {
            provider,
            model,
            max_tokens: None,
            temperature: None,
        })
    }

    pub fn with_max_tokens(mut self, max_tokens: usize) -> Self {
        self.max_tokens = Some(max_tokens.max(1));
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Result<Self, String> {
        if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
            return Err("model route temperature must be finite and within 0.0..=2.0".to_string());
        }
        self.temperature = Some(temperature);
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteSource {
    Explicit,
    TaskClass,
    Default,
}

impl RouteSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::TaskClass => "task_class",
            Self::Default => "default",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRouteDecision {
    pub task_class: TaskClass,
    pub source: RouteSource,
    pub provider: String,
    pub model: String,
    pub max_tokens: Option<usize>,
    pub temperature: Option<f32>,
    pub fallback_reason: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct ModelRoutePolicy {
    provider: String,
    default_model: String,
    routes: HashMap<TaskClass, ModelRoute>,
}

impl ModelRoutePolicy {
    pub fn new(
        provider: impl Into<String>,
        default_model: impl Into<String>,
    ) -> Result<Self, String> {
        let provider = provider.into();
        let default_model = default_model.into();
        if provider.trim().is_empty() {
            return Err("model route policy provider cannot be empty".to_string());
        }
        if default_model.trim().is_empty() {
            return Err("model route policy default model cannot be empty".to_string());
        }
        Ok(Self {
            provider,
            default_model,
            routes: HashMap::new(),
        })
    }

    pub fn insert(&mut self, task_class: TaskClass, route: ModelRoute) -> Result<(), String> {
        if task_class == TaskClass::Auto {
            return Err("auto is not a routable task class".to_string());
        }
        self.routes.insert(task_class, route);
        Ok(())
    }

    pub fn resolve(
        &self,
        requested_class: TaskClass,
        explicit_model: Option<&str>,
        prompt: &str,
        content: &[ContentBlock],
    ) -> ModelRouteDecision {
        let task_class = if requested_class == TaskClass::Auto {
            classify_task(prompt, content)
        } else {
            requested_class
        };
        if let Some(model) = explicit_model
            .map(str::trim)
            .filter(|model| !model.is_empty())
        {
            return ModelRouteDecision {
                task_class,
                source: RouteSource::Explicit,
                provider: self.provider.clone(),
                model: model.to_string(),
                max_tokens: None,
                temperature: None,
                fallback_reason: None,
            };
        }
        if let Some(route) = self.routes.get(&task_class) {
            if task_class == TaskClass::Vision
                && !get_model_capabilities(&route.model).supports_vision
            {
                return self.default_decision(task_class, Some("missing_vision_capability"));
            }
            return ModelRouteDecision {
                task_class,
                source: RouteSource::TaskClass,
                provider: route.provider.clone(),
                model: route.model.clone(),
                max_tokens: route.max_tokens,
                temperature: route.temperature,
                fallback_reason: None,
            };
        }
        self.default_decision(task_class, Some("route_not_configured"))
    }

    fn default_decision(
        &self,
        task_class: TaskClass,
        fallback_reason: Option<&'static str>,
    ) -> ModelRouteDecision {
        ModelRouteDecision {
            task_class,
            source: RouteSource::Default,
            provider: self.provider.clone(),
            model: self.default_model.clone(),
            max_tokens: None,
            temperature: None,
            fallback_reason,
        }
    }
}

pub fn classify_task(prompt: &str, content: &[ContentBlock]) -> TaskClass {
    if content.iter().any(|block| {
        matches!(
            block,
            ContentBlock::Image { .. } | ContentBlock::Document { .. }
        )
    }) {
        return TaskClass::Vision;
    }
    // 这是故意的确定性启发式方法：当未配置学习分类器时，
    // 路由必须保持可解释性和稳定性。
    let lower = prompt.to_lowercase();
    let words = lexical_words(&lower);
    let mut code_score = 0u16;
    let mut math_score = 0u16;

    for marker in [
        "compile",
        "compiler",
        "debug",
        "refactor",
        "rust",
        "typescript",
        "javascript",
        "python",
        "代码",
        "编译",
        "调试",
        "重构",
    ] {
        if marker.chars().all(|character| character.is_ascii()) {
            code_score += u16::from(words.iter().any(|word| *word == marker)) * 2;
        } else if lower.contains(marker) {
            code_score += 2;
        }
    }
    for marker in [
        "equation",
        "theorem",
        "integral",
        "derivative",
        "calculate",
        "proof",
        "方程",
        "定理",
        "积分",
        "导数",
        "计算",
        "证明",
    ] {
        if marker.chars().all(|character| character.is_ascii()) {
            math_score += u16::from(words.iter().any(|word| *word == marker)) * 2;
        } else if lower.contains(marker) {
            math_score += 2;
        }
    }

    let has_code_block = lower.contains("```");
    code_score += u16::from(has_code_block) * 5;
    code_score += u16::from(
        [
            ".rs", ".ts", ".tsx", ".js", ".jsx", ".py", ".go", ".java", ".cpp",
        ]
        .iter()
        .any(|extension| contains_file_extension(&lower, extension)),
    ) * 3;
    code_score += u16::from(
        lower.contains("fn ")
            || lower.contains("function ")
            || lower.contains("class ")
            || lower.contains("=>")
            || (lower.contains('{') && lower.contains('}') && lower.contains(';')),
    ) * 3;

    let has_formula = lower.contains("\\frac")
        || lower.contains("\\sum")
        || lower.contains("\\int")
        || lower.contains("$$")
        || (lower.contains('=')
            && lower
                .chars()
                .any(|character| matches!(character, '∑' | '∫' | '√' | '∞' | '≈' | '≤' | '≥')));
    math_score += u16::from(has_formula) * 5;
    math_score += u16::from(
        lower.contains("solve for")
            || lower.contains("求解")
            || lower.contains("概率")
            || lower.contains("矩阵"),
    ) * 3;

    match (code_score, math_score) {
        (0, 0) => TaskClass::Conversation,
        (code, math) if code > math => TaskClass::Code,
        (code, math) if math > code => TaskClass::Math,
        // 结构性证据在稳定默认值之前打破分数平局。
        _ if has_formula && !has_code_block => TaskClass::Math,
        _ => TaskClass::Code,
    }
}

fn lexical_words(text: &str) -> Vec<&str> {
    text.split(|character: char| !character.is_alphanumeric() && character != '_')
        .filter(|word| !word.is_empty())
        .collect()
}

fn contains_file_extension(text: &str, extension: &str) -> bool {
    text.match_indices(extension).any(|(offset, matched)| {
        text[offset + matched.len()..]
            .chars()
            .next()
            .is_none_or(|character| !character.is_alphanumeric())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_model_has_highest_precedence() {
        let mut policy = ModelRoutePolicy::new("anthropic", "default").unwrap();
        policy
            .insert(
                TaskClass::Code,
                ModelRoute::new("anthropic", "code").unwrap(),
            )
            .unwrap();
        let decision = policy.resolve(TaskClass::Code, Some("manual"), "rust", &[]);
        assert_eq!(decision.model, "manual");
        assert_eq!(decision.source, RouteSource::Explicit);
    }

    #[test]
    fn cross_provider_route_is_preserved_for_multiplex_dispatch() {
        let mut policy = ModelRoutePolicy::new("anthropic", "default").unwrap();
        policy
            .insert(
                TaskClass::Code,
                ModelRoute::new("ollama", "local-code").unwrap(),
            )
            .unwrap();
        let decision = policy.resolve(TaskClass::Code, None, "rust", &[]);
        assert_eq!(decision.provider, "ollama");
        assert_eq!(decision.model, "local-code");
        assert_eq!(decision.fallback_reason, None);
    }

    #[test]
    fn auto_classification_prefers_structured_vision_input() {
        let content = vec![ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: "AA==".to_string(),
            detail: None,
        }];
        assert_eq!(classify_task("debug rust", &content), TaskClass::Vision);
    }

    #[test]
    fn code_language_names_require_word_boundaries() {
        assert_eq!(
            classify_task("I trust this answer", &[]),
            TaskClass::Conversation
        );
        assert_eq!(
            classify_task("debug this Rust function", &[]),
            TaskClass::Code
        );
    }

    #[test]
    fn strong_formula_structure_wins_mixed_language_request() {
        assert_eq!(
            classify_task("calculate and prove $$\\frac{x}{2}=4$$", &[]),
            TaskClass::Math
        );
    }

    #[test]
    fn code_structure_wins_ambiguous_calculation_request() {
        assert_eq!(
            classify_task("calculate this Rust code: ```rust\nfn main() {}\n```", &[]),
            TaskClass::Code
        );
    }
}
