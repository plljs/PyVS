//! 提示建议服务。
//!
//! 本模块对齐 TS `services/PromptSuggestion/`，提供提示建议功能。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 建议来源类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SuggestionSource {
    /// 历史命令。
    History,
    /// 文件路径。
    FilePath,
    /// 代码片段。
    CodeSnippet,
    /// 模板。
    Template,
    /// 上下文推断。
    Context,
    /// 自定义。
    Custom(String),
}

/// 提示建议。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptSuggestion {
    /// 建议文本。
    pub text: String,
    /// 来源。
    pub source: String,
    /// 相关性分数。
    pub relevance: f64,
    /// 使用次数。
    pub use_count: usize,
    /// 最后使用时间。
    pub last_used: Option<chrono::DateTime<chrono::Utc>>,
    /// 标签。
    pub tags: Vec<String>,
}

impl PromptSuggestion {
    /// 创建新建议。
    pub fn new(text: impl Into<String>, source: impl Into<String>, relevance: f64) -> Self {
        Self {
            text: text.into(),
            source: source.into(),
            relevance,
            use_count: 0,
            last_used: None,
            tags: Vec::new(),
        }
    }

    /// 添加标签。
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    /// 计算加权分数（考虑相关性和使用频率）。
    pub fn weighted_score(&self) -> f64 {
        let frequency_bonus = (self.use_count as f64).ln_1p() * 0.1;
        let recency_bonus = self
            .last_used
            .map(|t| {
                let age_hours = chrono::Utc::now().signed_duration_since(t).num_hours() as f64;
                if age_hours < 24.0 {
                    0.2
                } else if age_hours < 168.0 {
                    0.1
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);
        self.relevance + frequency_bonus + recency_bonus
    }
}

/// 上下文分析结果。
#[derive(Debug, Clone)]
pub struct ContextAnalysis {
    /// 检测到的语言。
    pub detected_language: Option<String>,
    /// 检测到的文件类型。
    pub detected_file_type: Option<String>,
    /// 关键词。
    pub keywords: Vec<String>,
    /// 建议的来源类型。
    pub suggested_sources: Vec<SuggestionSource>,
}

/// 提示建议配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptSuggestionConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 最大建议数。
    pub max_suggestions: usize,
    /// 最小相关性阈值。
    pub min_relevance: f64,
    /// 是否启用上下文分析。
    pub context_analysis: bool,
    /// 是否启用加权排序。
    pub weighted_sort: bool,
}

impl Default for PromptSuggestionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_suggestions: 5,
            min_relevance: 0.5,
            context_analysis: true,
            weighted_sort: true,
        }
    }
}

/// 提示建议服务。
#[derive(Debug)]
pub struct PromptSuggestionService {
    /// 配置。
    config: PromptSuggestionConfig,
    /// 建议列表。
    suggestions: Vec<PromptSuggestion>,
    /// 来源权重。
    source_weights: HashMap<String, f64>,
    /// 使用历史。
    usage_history: Vec<String>,
}

impl PromptSuggestionService {
    /// 创建提示建议服务。
    pub fn new(config: PromptSuggestionConfig) -> Self {
        let mut source_weights = HashMap::new();
        source_weights.insert("history".to_string(), 1.2);
        source_weights.insert("template".to_string(), 1.1);
        source_weights.insert("context".to_string(), 1.0);
        source_weights.insert("code".to_string(), 0.9);

        Self {
            config,
            suggestions: Vec::new(),
            source_weights,
            usage_history: Vec::new(),
        }
    }

    /// 设置来源权重。
    pub fn set_source_weight(&mut self, source: impl Into<String>, weight: f64) {
        self.source_weights.insert(source.into(), weight);
    }

    /// 分析上下文。
    pub fn analyze_context(&self, context: &str) -> ContextAnalysis {
        let mut keywords = Vec::new();
        let mut detected_language = None;
        let mut detected_file_type = None;
        let mut suggested_sources = Vec::new();

        // 简单的关键词提取
        for word in context.split_whitespace() {
            let lower = word.to_ascii_lowercase();
            if lower.len() > 3 && !is_stop_word(&lower) {
                keywords.push(lower);
            }
        }

        // 语言检测
        if context.contains("fn ") || context.contains("impl ") || context.contains("use ") {
            detected_language = Some("rust".to_string());
            suggested_sources.push(SuggestionSource::CodeSnippet);
        } else if context.contains("def ") || context.contains("import ") {
            detected_language = Some("python".to_string());
            suggested_sources.push(SuggestionSource::CodeSnippet);
        } else if context.contains("function ") || context.contains("const ") {
            detected_language = Some("javascript".to_string());
            suggested_sources.push(SuggestionSource::CodeSnippet);
        }

        // 文件类型检测
        if context.contains(".rs") {
            detected_file_type = Some("rust".to_string());
        } else if context.contains(".py") {
            detected_file_type = Some("python".to_string());
        } else if context.contains(".ts") || context.contains(".tsx") {
            detected_file_type = Some("typescript".to_string());
        }

        suggested_sources.push(SuggestionSource::History);
        suggested_sources.push(SuggestionSource::Template);

        ContextAnalysis {
            detected_language,
            detected_file_type,
            keywords,
            suggested_sources,
        }
    }

    /// 获取建议（带上下文分析和加权排序）。
    pub fn get_suggestions(&self, context: &str) -> Vec<&PromptSuggestion> {
        let mut filtered: Vec<&PromptSuggestion> = self
            .suggestions
            .iter()
            .filter(|s| s.relevance >= self.config.min_relevance)
            .collect();

        if self.config.weighted_sort {
            filtered.sort_by(|a, b| {
                let score_a = self.compute_score(a, context);
                let score_b = self.compute_score(b, context);
                score_b
                    .partial_cmp(&score_a)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }

        filtered
            .into_iter()
            .take(self.config.max_suggestions)
            .collect()
    }

    fn compute_score(&self, suggestion: &PromptSuggestion, context: &str) -> f64 {
        let mut score = suggestion.weighted_score();

        // 来源权重
        if let Some(weight) = self.source_weights.get(&suggestion.source) {
            score *= weight;
        }

        // 上下文匹配加分
        if !context.is_empty() {
            let context_lower = context.to_ascii_lowercase();
            let text_lower = suggestion.text.to_ascii_lowercase();
            if context_lower.contains(&text_lower) || text_lower.contains(&context_lower) {
                score += 0.3;
            }
            // 标签匹配
            for tag in &suggestion.tags {
                if context_lower.contains(&tag.to_ascii_lowercase()) {
                    score += 0.1;
                }
            }
        }

        score
    }

    /// 添加建议。
    pub fn add_suggestion(&mut self, mut suggestion: PromptSuggestion) {
        // 检查是否已存在相同文本的建议
        if let Some(existing) = self
            .suggestions
            .iter_mut()
            .find(|s| s.text == suggestion.text)
        {
            existing.relevance = existing.relevance.max(suggestion.relevance);
            return;
        }
        suggestion.use_count = 0;
        self.suggestions.push(suggestion);
    }

    /// 记录使用。
    pub fn record_use(&mut self, text: &str) {
        if let Some(suggestion) = self.suggestions.iter_mut().find(|s| s.text == text) {
            suggestion.use_count += 1;
            suggestion.last_used = Some(chrono::Utc::now());
        }
        self.usage_history.push(text.to_string());
    }

    /// 获取使用历史。
    pub fn usage_history(&self) -> &[String] {
        &self.usage_history
    }

    /// 按来源过滤建议。
    pub fn filter_by_source(&self, source: &str) -> Vec<&PromptSuggestion> {
        self.suggestions
            .iter()
            .filter(|s| s.source == source)
            .collect()
    }

    /// 按标签过滤建议。
    pub fn filter_by_tag(&self, tag: &str) -> Vec<&PromptSuggestion> {
        self.suggestions
            .iter()
            .filter(|s| s.tags.iter().any(|t| t == tag))
            .collect()
    }

    /// 清空建议。
    pub fn clear(&mut self) {
        self.suggestions.clear();
    }

    /// 获取建议数量。
    pub fn len(&self) -> usize {
        self.suggestions.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.suggestions.is_empty()
    }
}

fn is_stop_word(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "a"
            | "an"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "being"
            | "have"
            | "has"
            | "had"
            | "do"
            | "does"
            | "did"
            | "will"
            | "would"
            | "could"
            | "should"
            | "may"
            | "might"
            | "can"
            | "shall"
            | "to"
            | "of"
            | "in"
            | "for"
            | "on"
            | "with"
            | "at"
            | "by"
            | "from"
            | "this"
            | "that"
            | "these"
            | "those"
            | "it"
            | "its"
            | "and"
            | "or"
            | "but"
            | "not"
            | "no"
            | "if"
            | "then"
            | "else"
            | "when"
            | "where"
            | "how"
            | "what"
            | "which"
            | "who"
            | "whom"
            | "why"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_suggestion_service() {
        let config = PromptSuggestionConfig::default();
        let mut service = PromptSuggestionService::new(config);
        service.add_suggestion(PromptSuggestion::new("test suggestion", "test", 0.8));
        let suggestions = service.get_suggestions("context");
        assert_eq!(suggestions.len(), 1);
    }

    #[test]
    fn prompt_suggestion_weighted_score() {
        let mut suggestion = PromptSuggestion::new("test", "history", 0.8);
        suggestion.use_count = 5;
        suggestion.last_used = Some(chrono::Utc::now());
        let score = suggestion.weighted_score();
        assert!(score > 0.8);
    }

    #[test]
    fn prompt_suggestion_context_analysis() {
        let config = PromptSuggestionConfig::default();
        let service = PromptSuggestionService::new(config);
        let analysis = service.analyze_context("fn main() { let x = 1; }");
        assert_eq!(analysis.detected_language, Some("rust".to_string()));
    }

    #[test]
    fn prompt_suggestion_filter_by_source() {
        let config = PromptSuggestionConfig::default();
        let mut service = PromptSuggestionService::new(config);
        service.add_suggestion(PromptSuggestion::new("s1", "history", 0.8));
        service.add_suggestion(PromptSuggestion::new("s2", "template", 0.9));
        let history = service.filter_by_source("history");
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn prompt_suggestion_record_use() {
        let config = PromptSuggestionConfig::default();
        let mut service = PromptSuggestionService::new(config);
        service.add_suggestion(PromptSuggestion::new("test", "test", 0.8));
        service.record_use("test");
        let suggestions = service.get_suggestions("");
        assert_eq!(suggestions[0].use_count, 1);
    }

    #[test]
    fn prompt_suggestion_with_tags() {
        let config = PromptSuggestionConfig::default();
        let mut service = PromptSuggestionService::new(config);
        service.add_suggestion(
            PromptSuggestion::new("rust code", "code", 0.8)
                .with_tag("rust")
                .with_tag("programming"),
        );
        let filtered = service.filter_by_tag("rust");
        assert_eq!(filtered.len(), 1);
    }

    #[test]
    fn prompt_suggestion_dedup() {
        let config = PromptSuggestionConfig::default();
        let mut service = PromptSuggestionService::new(config);
        service.add_suggestion(PromptSuggestion::new("test", "s1", 0.5));
        service.add_suggestion(PromptSuggestion::new("test", "s2", 0.9));
        assert_eq!(service.len(), 1);
    }
}
