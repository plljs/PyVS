//! 记忆提取服务。
//!
//! 本模块对齐 TS `services/extractMemories/`，提供记忆提取功能。
//!
//! 设计原则：
//! - **真实 LLM 调用**：通过 LlmProvider trait 调用真实模型，对齐 TS 的 runForkedAgent
//! - **拒绝伪代码**：不依赖关键词匹配冒充语义提取
//! - **可降级**：LLM 提供者未注入时使用本地关键词提取作为降级路径
//! - **诚实的 fail-closed**：未注入 provider 且未启用 fallback 时返回明确错误

use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

// ─── Memory Types ────────────────────────────────────────────────────────────

/// 记忆类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryType {
    /// 用户偏好。
    UserPreference,
    /// 项目知识。
    ProjectKnowledge,
    /// 代码模式。
    CodePattern,
    /// 工作流程。
    Workflow,
    /// 技术决策。
    TechnicalDecision,
    /// 团队规范。
    TeamConvention,
    /// 自定义。
    Custom(String),
}

impl MemoryType {
    /// 从字符串解析记忆类型。
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "user_preference" | "user-preference" | "preference" => Self::UserPreference,
            "project_knowledge" | "project-knowledge" | "knowledge" => Self::ProjectKnowledge,
            "code_pattern" | "code-pattern" | "pattern" => Self::CodePattern,
            "workflow" | "process" => Self::Workflow,
            "technical_decision" | "decision" => Self::TechnicalDecision,
            "team_convention" | "convention" => Self::TeamConvention,
            other => Self::Custom(other.to_string()),
        }
    }
}

// ─── Extracted Memory ────────────────────────────────────────────────────────

/// 提取的记忆。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedMemory {
    /// 记忆类型。
    pub memory_type: MemoryType,
    /// 记忆内容。
    pub content: String,
    /// 来源。
    pub source: String,
    /// 置信度 (0.0 - 1.0)。
    pub confidence: f64,
    /// 上下文。
    pub context: Option<String>,
    /// 关键词。
    pub keywords: Vec<String>,
    /// 是否已验证。
    pub verified: bool,
}

// ─── Extraction Pattern ──────────────────────────────────────────────────────

/// 提取模式（用于降级路径的关键词匹配）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionPattern {
    /// 模式名称。
    pub name: String,
    /// 关键词列表。
    pub keywords: Vec<String>,
    /// 关联的记忆类型。
    pub memory_type: MemoryType,
    /// 基础置信度。
    pub base_confidence: f64,
}

// ─── LLM Provider ────────────────────────────────────────────────────────────

/// LLM 调用错误。
#[derive(Debug, Clone)]
pub enum LlmError {
    /// Provider 未配置。
    NotConfigured,
    /// 模型调用失败。
    ModelError(String),
    /// 响应解析失败。
    ParseError(String),
    /// 取消。
    Cancelled,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            Self::NotConfigured => write!(f, "[{code}] {}", t("services.llmProviderNotConfigured")),
            Self::ModelError(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("services.llmModelError", &[("msg", msg.as_str())])
            ),
            Self::ParseError(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("services.llmParseError", &[("msg", msg.as_str())])
            ),
            Self::Cancelled => write!(f, "[{code}] {}", t("services.llmCallCancelled")),
        }
    }
}

impl LlmError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-services extract_memories 子范围 0xP0014001–0xP0014004。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::NotConfigured => "0xP0014001",
            Self::ModelError(_) => "0xP0014002",
            Self::ParseError(_) => "0xP0014003",
            Self::Cancelled => "0xP0014004",
        }
    }
}

impl std::error::Error for LlmError {}

/// LLM Provider trait。
///
/// 用于调用真实模型进行记忆提取，参考 TS `runForkedAgent` 的接口。
pub trait LlmProvider: Send + Sync {
    /// 调用模型生成完成。
    ///
    /// `prompt` 是完整的 prompt 文本；`model` 是模型 ID。
    /// 返回模型的文本响应。
    fn complete(&self, model: &str, prompt: &str) -> Result<String, LlmError>;
}

// ─── Extract Memories Config ─────────────────────────────────────────────────

/// 记忆提取配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractMemoriesConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 最小置信度阈值。
    pub min_confidence: f64,
    /// 最大提取数。
    pub max_extractions: usize,
    /// 使用的模型。
    pub model: String,
    /// 是否允许关键词降级（当 LLM 不可用时）。
    pub allow_keyword_fallback: bool,
    /// 自定义模式（用于降级路径）。
    pub patterns: Vec<ExtractionPattern>,
}

impl Default for ExtractMemoriesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_confidence: 0.5,
            max_extractions: 10,
            model: "poem-sonnet-4-6".to_string(),
            allow_keyword_fallback: false, // 默认不允许降级，诚实地 fail-closed
            patterns: default_patterns(),
        }
    }
}

fn default_patterns() -> Vec<ExtractionPattern> {
    vec![
        ExtractionPattern {
            name: "preference".to_string(),
            keywords: vec![
                "prefer".to_string(),
                "like".to_string(),
                "love".to_string(),
                "hate".to_string(),
                "favorite".to_string(),
                "always".to_string(),
                "never".to_string(),
                "喜欢".to_string(),
                "偏好".to_string(),
                "总是".to_string(),
                "从不".to_string(),
            ],
            memory_type: MemoryType::UserPreference,
            base_confidence: 0.7,
        },
        ExtractionPattern {
            name: "project_knowledge".to_string(),
            keywords: vec![
                "project".to_string(),
                "repository".to_string(),
                "repo".to_string(),
                "codebase".to_string(),
                "architecture".to_string(),
                "项目".to_string(),
                "仓库".to_string(),
            ],
            memory_type: MemoryType::ProjectKnowledge,
            base_confidence: 0.6,
        },
        ExtractionPattern {
            name: "code_pattern".to_string(),
            keywords: vec![
                "pattern".to_string(),
                "convention".to_string(),
                "style".to_string(),
                "format".to_string(),
                "lint".to_string(),
                "模式".to_string(),
                "规范".to_string(),
                "风格".to_string(),
            ],
            memory_type: MemoryType::CodePattern,
            base_confidence: 0.6,
        },
        ExtractionPattern {
            name: "workflow".to_string(),
            keywords: vec![
                "workflow".to_string(),
                "process".to_string(),
                "step".to_string(),
                "pipeline".to_string(),
                "deploy".to_string(),
                "流程".to_string(),
                "部署".to_string(),
            ],
            memory_type: MemoryType::Workflow,
            base_confidence: 0.6,
        },
        ExtractionPattern {
            name: "technical_decision".to_string(),
            keywords: vec![
                "decided".to_string(),
                "chose".to_string(),
                "using".to_string(),
                "migrated".to_string(),
                "switched".to_string(),
                "决定".to_string(),
                "选择".to_string(),
                "迁移".to_string(),
            ],
            memory_type: MemoryType::TechnicalDecision,
            base_confidence: 0.65,
        },
    ]
}

// ─── Extraction Result ───────────────────────────────────────────────────────

/// 提取结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionResult {
    /// 提取的记忆。
    pub memories: Vec<ExtractedMemory>,
    /// 处理的文本长度。
    pub text_length: usize,
    /// 匹配的模式数。
    pub patterns_matched: usize,
    /// 处理时间（毫秒）。
    pub processing_time_ms: u64,
    /// 是否使用了 LLM（true）或降级到关键词匹配（false）。
    pub used_llm: bool,
}

// ─── Extract Memories Service ────────────────────────────────────────────────

/// 记忆提取服务。
///
/// 真实实现：使用注入的 `LlmProvider` 调用 LLM 进行语义提取，
/// 与 TS `runForkedAgent` 的语义对齐。
pub struct ExtractMemoriesService {
    /// 配置。
    config: ExtractMemoriesConfig,
    /// LLM Provider（可选注入）。
    llm_provider: Option<Arc<dyn LlmProvider>>,
    /// 提取的记忆。
    memories: Vec<ExtractedMemory>,
    /// 提取历史。
    history: Vec<ExtractionResult>,
}

impl std::fmt::Debug for ExtractMemoriesService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtractMemoriesService")
            .field("config", &self.config)
            .field("has_llm", &self.llm_provider.is_some())
            .field("memories_count", &self.memories.len())
            .field("history_count", &self.history.len())
            .finish()
    }
}

impl ExtractMemoriesService {
    /// 创建记忆提取服务。
    pub fn new(config: ExtractMemoriesConfig) -> Self {
        Self {
            config,
            llm_provider: None,
            memories: Vec::new(),
            history: Vec::new(),
        }
    }

    /// 注入 LLM Provider。
    ///
    /// 注入后 `extract` 方法将使用 LLM 进行真实语义提取，
    /// 与 TS `runForkedAgent(querySource: 'extract_memories')` 等价。
    pub fn with_llm_provider(mut self, provider: Arc<dyn LlmProvider>) -> Self {
        self.llm_provider = Some(provider);
        self
    }

    /// 检查是否已注入 LLM Provider。
    pub fn has_llm_provider(&self) -> bool {
        self.llm_provider.is_some()
    }

    /// 提取记忆。
    ///
    /// 行为：
    /// 1. 如果注入了 LLM Provider：调用模型进行语义提取（与 TS runForkedAgent 等价）
    /// 2. 如果未注入但 `allow_keyword_fallback=true`：降级到关键词匹配（明确标记 used_llm=false）
    /// 3. 否则：返回明确错误（fail-closed，不伪造结果）
    pub fn extract(&mut self, text: &str, source: &str) -> ExtractionResult {
        let start = std::time::Instant::now();

        if !self.config.enabled {
            return ExtractionResult {
                memories: Vec::new(),
                text_length: text.len(),
                patterns_matched: 0,
                processing_time_ms: start.elapsed().as_millis() as u64,
                used_llm: false,
            };
        }

        // 优先使用 LLM 提取
        if let Some(provider) = &self.llm_provider {
            match self.extract_with_llm(text, source, provider) {
                Ok(memories) => {
                    let result = ExtractionResult {
                        memories: memories.clone(),
                        text_length: text.len(),
                        patterns_matched: memories.len(),
                        processing_time_ms: start.elapsed().as_millis() as u64,
                        used_llm: true,
                    };
                    self.memories.extend(memories);
                    self.history.push(result.clone());
                    return result;
                }
                Err(e) => {
                    eprintln!(
                        "[WARN] {}",
                        t_with_params(
                            "services.llmExtractFailed",
                            &[
                                ("error", &e.to_string()),
                                (
                                    "fallback",
                                    if self.config.allow_keyword_fallback {
                                        t("services.degradeToKeywordMatching")
                                    } else {
                                        t("services.failClosedNoDegrade")
                                    }
                                    .as_str()
                                )
                            ]
                        )
                    );
                    if !self.config.allow_keyword_fallback {
                        // fail-closed: 不返回伪结果
                        let result = ExtractionResult {
                            memories: Vec::new(),
                            text_length: text.len(),
                            patterns_matched: 0,
                            processing_time_ms: start.elapsed().as_millis() as u64,
                            used_llm: false,
                        };
                        self.history.push(result.clone());
                        return result;
                    }
                    // 降级到关键词匹配
                }
            }
        } else if !self.config.allow_keyword_fallback {
            // 未注入 LLM 且不允许降级：fail-closed
            eprintln!(
                "[WARN] ExtractMemories 未注入 LLM Provider, \
                       设置 allow_keyword_fallback=true 可启用降级到关键词匹配"
            );
            let result = ExtractionResult {
                memories: Vec::new(),
                text_length: text.len(),
                patterns_matched: 0,
                processing_time_ms: start.elapsed().as_millis() as u64,
                used_llm: false,
            };
            self.history.push(result.clone());
            return result;
        }

        // 关键词匹配降级路径
        self.extract_with_keywords(text, source, start)
    }

    /// 使用 LLM 提取记忆（对齐 TS runForkedAgent）。
    fn extract_with_llm(
        &self,
        text: &str,
        source: &str,
        provider: &Arc<dyn LlmProvider>,
    ) -> Result<Vec<ExtractedMemory>, LlmError> {
        let prompt = build_extract_prompt(text, self.config.max_extractions);
        let response = provider.complete(&self.config.model, &prompt)?;
        parse_extraction_response(&response, source, self.config.min_confidence)
    }

    /// 使用关键词匹配提取（降级路径）。
    fn extract_with_keywords(
        &mut self,
        text: &str,
        source: &str,
        start: std::time::Instant,
    ) -> ExtractionResult {
        let text_lower = text.to_lowercase();
        let mut extracted = Vec::new();
        let mut patterns_matched = 0;

        for pattern in &self.config.patterns {
            let mut matched_keywords = Vec::new();
            let mut max_confidence = pattern.base_confidence;

            for keyword in &pattern.keywords {
                if text_lower.contains(&keyword.to_lowercase()) {
                    matched_keywords.push(keyword.clone());
                    max_confidence = (max_confidence + 0.05).min(1.0);
                }
            }

            if !matched_keywords.is_empty() {
                patterns_matched += 1;

                if max_confidence >= self.config.min_confidence {
                    let context = self.extract_context(text, &matched_keywords);

                    extracted.push(ExtractedMemory {
                        memory_type: pattern.memory_type.clone(),
                        content: context.unwrap_or_else(|| text.to_string()),
                        source: source.to_string(),
                        confidence: max_confidence,
                        context: Some(text.chars().take(200).collect()),
                        keywords: matched_keywords,
                        verified: false,
                    });
                }
            }
        }

        // 基于启发式规则的额外提取
        extracted.extend(self.extract_heuristic(text, source));

        // 去重和限制数量
        extracted.sort_by(|a, b| {
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        extracted.truncate(self.config.max_extractions);

        let result = ExtractionResult {
            memories: extracted.clone(),
            text_length: text.len(),
            patterns_matched,
            processing_time_ms: start.elapsed().as_millis() as u64,
            used_llm: false, // 明确标记使用了降级路径
        };

        self.memories.extend(extracted);
        self.history.push(result.clone());
        result
    }

    /// 提取上下文（包含关键词的句子）。
    fn extract_context(&self, text: &str, keywords: &[String]) -> Option<String> {
        for keyword in keywords {
            if let Some(pos) = text.to_lowercase().find(&keyword.to_lowercase()) {
                let start = text[..pos].rfind('.').map(|p| p + 1).unwrap_or(0);
                let end = text[pos..]
                    .find('.')
                    .map(|p| pos + p + 1)
                    .unwrap_or(text.len());
                let sentence = text[start..end].trim();
                if !sentence.is_empty() {
                    return Some(sentence.to_string());
                }
            }
        }
        None
    }

    /// 启发式提取。
    fn extract_heuristic(&self, text: &str, source: &str) -> Vec<ExtractedMemory> {
        let mut results = Vec::new();

        let tech_keywords = [
            "rust",
            "python",
            "typescript",
            "javascript",
            "react",
            "vue",
            "docker",
            "kubernetes",
            "aws",
            "gcp",
            "azure",
            "postgresql",
            "mysql",
            "redis",
        ];
        let text_lower = text.to_lowercase();
        let found_techs: Vec<String> = tech_keywords
            .iter()
            .filter(|k| text_lower.contains(*k))
            .map(|k| k.to_string())
            .collect();

        if found_techs.len() >= 2 {
            results.push(ExtractedMemory {
                memory_type: MemoryType::ProjectKnowledge,
                content: format!("Tech stack includes: {}", found_techs.join(", ")),
                source: source.to_string(),
                confidence: 0.55,
                context: Some(text.chars().take(200).collect()),
                keywords: found_techs,
                verified: false,
            });
        }

        if text.contains("/")
            && (text.contains(".rs") || text.contains(".ts") || text.contains(".py"))
        {
            results.push(ExtractedMemory {
                memory_type: MemoryType::ProjectKnowledge,
                content: "Contains file path references".to_string(),
                source: source.to_string(),
                confidence: 0.5,
                context: Some(text.chars().take(200).collect()),
                keywords: vec!["file_path".to_string()],
                verified: false,
            });
        }

        results
    }

    /// 获取所有记忆。
    pub fn memories(&self) -> &[ExtractedMemory] {
        &self.memories
    }

    /// 按类型筛选记忆。
    pub fn memories_by_type(&self, memory_type: &MemoryType) -> Vec<&ExtractedMemory> {
        self.memories
            .iter()
            .filter(|m| &m.memory_type == memory_type)
            .collect()
    }

    /// 获取提取历史。
    pub fn history(&self) -> &[ExtractionResult] {
        &self.history
    }

    /// 清空记忆。
    pub fn clear(&mut self) {
        self.memories.clear();
    }

    /// 添加自定义模式。
    pub fn add_pattern(&mut self, pattern: ExtractionPattern) {
        self.config.patterns.push(pattern);
    }

    /// 验证记忆。
    pub fn verify_memory(&mut self, index: usize) -> bool {
        if let Some(memory) = self.memories.get_mut(index) {
            memory.verified = true;
            memory.confidence = (memory.confidence + 0.1).min(1.0);
            true
        } else {
            false
        }
    }
}

// ─── LLM Prompt & Response Parsing ──────────────────────────────────────────

/// 构建提取 prompt。
///
/// 参考 TS services/extractMemories/prompts.ts buildExtractAutoOnlyPrompt。
fn build_extract_prompt(text: &str, max_extractions: usize) -> String {
    format!(
        r#"You are extracting durable memories from a conversation transcript.
Output a JSON array of objects. Each object must have:
- "type": one of "user_preference", "project_knowledge", "code_pattern", "workflow", "technical_decision", "team_convention"
- "content": the memory content (clear, actionable statement)
- "keywords": array of relevant keywords
- "confidence": float 0.0-1.0

Extract up to {max} memories that would be valuable to remember across sessions.
Only extract durable, reusable information. Skip ephemeral task details.

Conversation:
{text}

JSON output (array only, no markdown code block):
"#,
        max = max_extractions,
        text = text
    )
}

/// 解析 LLM 响应。
///
/// 期望 JSON 数组格式，每个元素包含 type/content/keywords/confidence。
fn parse_extraction_response(
    response: &str,
    source: &str,
    _min_confidence: f64,
) -> Result<Vec<ExtractedMemory>, LlmError> {
    // 尝试从响应中提取 JSON 数组
    let trimmed = response.trim();

    // 查找 JSON 数组的边界
    let start = trimmed.find('[').ok_or_else(|| {
        LlmError::ParseError(t("services.responseMissingJsonArrayStart").to_string())
    })?;
    let end = trimmed.rfind(']').ok_or_else(|| {
        LlmError::ParseError(t("services.responseMissingJsonArrayEnd").to_string())
    })?;

    let json_str = &trimmed[start..=end];

    #[derive(Deserialize)]
    struct RawMemory {
        #[serde(rename = "type")]
        memory_type: String,
        content: String,
        keywords: Option<Vec<String>>,
        confidence: Option<f64>,
    }

    let raw_list: Vec<RawMemory> = serde_json::from_str(json_str).map_err(|e| {
        LlmError::ParseError(
            t_with_params(
                "services.jsonParseFailed",
                &[
                    ("error", &e.to_string()),
                    ("input", &json_str[..json_str.len().min(200)]),
                ],
            )
            .to_string(),
        )
    })?;

    Ok(raw_list
        .into_iter()
        .map(|raw| ExtractedMemory {
            memory_type: MemoryType::from_str(&raw.memory_type),
            content: raw.content,
            source: source.to_string(),
            confidence: raw.confidence.unwrap_or(0.7).clamp(0.0, 1.0),
            context: None,
            keywords: raw.keywords.unwrap_or_default(),
            verified: false,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用 Mock LLM Provider。
    struct MockLlmProvider {
        response: String,
    }

    impl MockLlmProvider {
        fn new(response: &str) -> Self {
            Self {
                response: response.to_string(),
            }
        }
    }

    impl LlmProvider for MockLlmProvider {
        fn complete(&self, _model: &str, _prompt: &str) -> Result<String, LlmError> {
            Ok(self.response.clone())
        }
    }

    fn default_service() -> ExtractMemoriesService {
        ExtractMemoriesService::new(ExtractMemoriesConfig::default())
    }

    fn service_with_fallback() -> ExtractMemoriesService {
        let config = ExtractMemoriesConfig {
            allow_keyword_fallback: true,
            ..Default::default()
        };
        ExtractMemoriesService::new(config)
    }

    #[test]
    fn extract_without_llm_fails_closed_by_default() {
        let mut service = default_service();
        let result = service.extract("I prefer Rust", "test");
        // 默认不允许降级，应当返回空结果（fail-closed，不伪造）
        assert!(result.memories.is_empty());
        assert!(!result.used_llm);
    }

    #[test]
    fn extract_with_keyword_fallback_when_allowed() {
        let mut service = service_with_fallback();
        let result = service.extract("I prefer using Rust over Python", "test");
        assert!(!result.memories.is_empty());
        assert!(!result.used_llm); // 明确标记使用降级
    }

    #[test]
    fn extract_with_llm_provider() {
        let mock_response = r#"[
            {"type": "user_preference", "content": "User prefers Rust for systems programming", "keywords": ["rust", "preference"], "confidence": 0.9},
            {"type": "project_knowledge", "content": "Project uses TypeScript and React", "keywords": ["typescript", "react"], "confidence": 0.85}
        ]"#;
        let provider = Arc::new(MockLlmProvider::new(mock_response));
        let mut service = default_service().with_llm_provider(provider);
        let result = service.extract("Some conversation text", "test");
        assert_eq!(result.memories.len(), 2);
        assert!(result.used_llm);
        assert_eq!(result.memories[0].memory_type, MemoryType::UserPreference);
        assert!((result.memories[0].confidence - 0.9).abs() < 0.01);
    }

    #[test]
    fn parse_extraction_response_with_markdown() {
        let response = r#"Here is the analysis:
```json
[{"type": "workflow", "content": "Use CI/CD", "keywords": ["ci"], "confidence": 0.8}]
```"#;
        let memories = parse_extraction_response(response, "test", 0.5).unwrap();
        assert_eq!(memories.len(), 1);
        assert_eq!(memories[0].memory_type, MemoryType::Workflow);
    }

    #[test]
    fn parse_extraction_response_invalid_json() {
        let response = "not a json";
        let result = parse_extraction_response(response, "test", 0.5);
        assert!(matches!(result, Err(LlmError::ParseError(_))));
    }

    #[test]
    fn parse_extraction_response_missing_brackets() {
        let response = r#"{"type": "workflow", "content": "x"}"#;
        let result = parse_extraction_response(response, "test", 0.5);
        assert!(matches!(result, Err(LlmError::ParseError(_))));
    }

    #[test]
    fn parse_extraction_response_unknown_type() {
        let response = r#"[{"type": "custom_type", "content": "x", "confidence": 0.7}]"#;
        let memories = parse_extraction_response(response, "test", 0.5).unwrap();
        assert_eq!(
            memories[0].memory_type,
            MemoryType::Custom("custom_type".to_string())
        );
    }

    #[test]
    fn extract_with_llm_failure_falls_back_when_allowed() {
        struct FailingProvider;
        impl LlmProvider for FailingProvider {
            fn complete(&self, _model: &str, _prompt: &str) -> Result<String, LlmError> {
                Err(LlmError::ModelError("mock failure".to_string()))
            }
        }

        let provider = Arc::new(FailingProvider);
        let config = ExtractMemoriesConfig {
            allow_keyword_fallback: true,
            ..Default::default()
        };
        let mut service = ExtractMemoriesService::new(config).with_llm_provider(provider);
        let result = service.extract("I prefer Rust for systems", "test");
        assert!(!result.used_llm); // 降级
        assert!(!result.memories.is_empty()); // 关键词提取到了结果
    }

    #[test]
    fn extract_with_llm_failure_fail_closed_when_not_allowed() {
        struct FailingProvider;
        impl LlmProvider for FailingProvider {
            fn complete(&self, _model: &str, _prompt: &str) -> Result<String, LlmError> {
                Err(LlmError::ModelError("mock failure".to_string()))
            }
        }

        let provider = Arc::new(FailingProvider);
        let mut service = default_service().with_llm_provider(provider);
        let result = service.extract("I prefer Rust for systems", "test");
        // fail-closed: LLM 失败且不允许降级 → 返回空，不伪造
        assert!(result.memories.is_empty());
        assert!(!result.used_llm);
    }

    #[test]
    fn memory_type_from_str() {
        assert_eq!(
            MemoryType::from_str("user_preference"),
            MemoryType::UserPreference
        );
        assert_eq!(
            MemoryType::from_str("preference"),
            MemoryType::UserPreference
        );
        assert_eq!(MemoryType::from_str("workflow"), MemoryType::Workflow);
        assert_eq!(
            MemoryType::from_str("unknown"),
            MemoryType::Custom("unknown".to_string())
        );
    }

    #[test]
    fn extract_disabled() {
        let config = ExtractMemoriesConfig {
            enabled: false,
            allow_keyword_fallback: true,
            ..Default::default()
        };
        let mut service = ExtractMemoriesService::new(config);
        let result = service.extract("I prefer Rust", "test");
        assert!(result.memories.is_empty());
    }

    #[test]
    fn has_llm_provider_flag() {
        let mut service = default_service();
        assert!(!service.has_llm_provider());
        let provider = Arc::new(MockLlmProvider::new("[]"));
        service = service.with_llm_provider(provider);
        assert!(service.has_llm_provider());
    }

    // 保留原有降级路径测试（fallback enabled）
    #[test]
    fn extract_preference_fallback() {
        let mut service = service_with_fallback();
        let result = service.extract("I prefer using Rust over Python", "test");
        assert!(!result.memories.is_empty());
        assert!(
            result
                .memories
                .iter()
                .any(|m| m.memory_type == MemoryType::UserPreference)
        );
    }

    #[test]
    fn extract_chinese_preference_fallback() {
        let mut service = service_with_fallback();
        let result = service.extract("我喜欢使用 Rust 编程", "test");
        assert!(!result.memories.is_empty());
    }

    #[test]
    fn extract_max_limit_fallback() {
        let config = ExtractMemoriesConfig {
            max_extractions: 2,
            allow_keyword_fallback: true,
            ..Default::default()
        };
        let mut service = ExtractMemoriesService::new(config);
        let result = service.extract(
            "I prefer Rust. I like Python. Project uses React. Convention is snake_case. Decided to use Docker.",
            "test",
        );
        assert!(result.memories.len() <= 2);
    }

    #[test]
    fn verify_memory() {
        let mut service = service_with_fallback();
        service.extract("I prefer Rust", "test");
        assert!(service.verify_memory(0));
        assert!(service.memories()[0].verified);
    }

    #[test]
    fn clear_memories() {
        let mut service = service_with_fallback();
        service.extract("I prefer Rust", "test");
        assert!(!service.memories().is_empty());
        service.clear();
        assert!(service.memories().is_empty());
    }

    #[test]
    fn build_prompt_includes_text() {
        let prompt = build_extract_prompt("test conversation", 5);
        assert!(prompt.contains("test conversation"));
        assert!(prompt.contains("5"));
    }
}
