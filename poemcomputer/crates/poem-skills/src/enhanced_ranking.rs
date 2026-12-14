//! 增强的技能排名算法。
//!
//! 基于分析报告，增强排名算法：
//! - TF-IDF 相似度
//! - 位置权重
//! - 描述语义匹配
//! - 使用频率统计
//!
//! 文件名称：enhanced_ranking.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::Skill;
use std::collections::HashMap;

/// 排名后的技能。
#[derive(Debug, Clone, PartialEq)]
pub struct RankedSkill {
    /// 技能。
    pub skill: Skill,
    /// 总分数。
    pub score: f64,
    /// 各维度分数分解。
    pub score_breakdown: ScoreBreakdown,
}

/// 分数分解。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScoreBreakdown {
    /// 精确匹配分数。
    pub exact_match: f64,
    /// 前缀匹配分数。
    pub prefix_match: f64,
    /// 子串匹配分数。
    pub substring_match: f64,
    /// TF-IDF分数。
    pub tfidf: f64,
    /// 位置分数。
    pub position: f64,
    /// 描述匹配分数。
    pub description: f64,
    /// 使用频率分数。
    pub frequency: f64,
}

impl ScoreBreakdown {
    /// 计算总分。
    pub fn total(&self) -> f64 {
        self.exact_match
            + self.prefix_match
            + self.substring_match
            + self.tfidf
            + self.position
            + self.description
            + self.frequency
    }
}

/// 增强的排名配置。
#[derive(Debug, Clone)]
pub struct EnhancedRankingConfig {
    /// 精确匹配权重。
    pub exact_match_weight: f64,
    /// 前缀匹配权重。
    pub prefix_match_weight: f64,
    /// 子串匹配权重。
    pub substring_match_weight: f64,
    /// TF-IDF权重。
    pub tfidf_weight: f64,
    /// 位置权重 (开头/中间/结尾)。
    pub position_weights: [f64; 3],
    /// 描述匹配权重。
    pub description_weight: f64,
    /// 使用频率权重。
    pub frequency_weight: f64,
    /// 最小匹配分数阈值。
    pub min_score_threshold: f64,
}

impl Default for EnhancedRankingConfig {
    fn default() -> Self {
        Self {
            exact_match_weight: 30.0,
            prefix_match_weight: 20.0,
            substring_match_weight: 10.0,
            tfidf_weight: 15.0,
            position_weights: [1.5, 1.0, 0.8],
            description_weight: 5.0,
            frequency_weight: 8.0,
            min_score_threshold: 0.1,
        }
    }
}

/// 增强的技能排序器。
pub struct EnhancedSkillRanker {
    /// 排名配置。
    config: EnhancedRankingConfig,
    /// TF-IDF统计（词频）。
    term_frequency: HashMap<String, usize>,
    /// 使用频率统计。
    usage_frequency: HashMap<String, usize>,
}

impl EnhancedSkillRanker {
    /// 创建新的排序器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用自定义配置创建排序器。
    pub fn with_config(config: EnhancedRankingConfig) -> Self {
        Self {
            config,
            term_frequency: HashMap::new(),
            usage_frequency: HashMap::new(),
        }
    }

    /// 记录技能使用（用于频率统计）。
    pub fn record_usage(&mut self, skill_name: &str) {
        *self
            .usage_frequency
            .entry(skill_name.to_string())
            .or_insert(0) += 1;
    }

    /// 更新词频统计。
    pub fn update_term_frequency(&mut self, skills: &[Skill]) {
        for skill in skills {
            for trigger in &skill.triggers {
                let words = self.tokenize(&trigger.to_lowercase());
                for word in words {
                    *self.term_frequency.entry(word).or_insert(0) += 1;
                }
            }
        }
    }

    /// 对技能排序。
    pub fn rank(&self, skills: &[Skill], input: &str) -> Vec<RankedSkill> {
        let input_lower = input.to_lowercase();
        let input_words = self.tokenize(&input_lower);

        let mut ranked: Vec<RankedSkill> = skills
            .iter()
            .map(|skill| {
                let breakdown = self.calculate_breakdown(skill, &input_lower, &input_words);
                RankedSkill {
                    skill: skill.clone(),
                    score: breakdown.total(),
                    score_breakdown: breakdown,
                }
            })
            .filter(|item| item.score > self.config.min_score_threshold)
            .collect();

        ranked.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.skill.name.cmp(&right.skill.name))
        });

        ranked
    }

    /// 计算分数分解。
    fn calculate_breakdown(
        &self,
        skill: &Skill,
        input_lower: &str,
        input_words: &[String],
    ) -> ScoreBreakdown {
        let mut breakdown = ScoreBreakdown::default();

        // 1. 触发器匹配评分
        for trigger in &skill.triggers {
            let trigger_lower = trigger.to_lowercase();
            breakdown.exact_match += self.exact_match_score(&trigger_lower, input_lower);
            breakdown.prefix_match += self.prefix_match_score(&trigger_lower, input_lower);
            breakdown.substring_match += self.substring_match_score(&trigger_lower, input_lower);
            breakdown.position += self.position_score(&trigger_lower, input_lower);
        }

        // 应用权重
        breakdown.exact_match *= self.config.exact_match_weight;
        breakdown.prefix_match *= self.config.prefix_match_weight;
        breakdown.substring_match *= self.config.substring_match_weight;
        breakdown.position *= self.config.position_weights[0]; // 使用开头的权重

        // 2. TF-IDF评分
        breakdown.tfidf = self.tfidf_score(&skill.triggers, input_words) * self.config.tfidf_weight;

        // 3. 描述匹配评分
        breakdown.description =
            self.description_score(skill, input_lower) * self.config.description_weight;

        // 4. 使用频率评分
        breakdown.frequency = self.frequency_score(&skill.name) * self.config.frequency_weight;

        breakdown
    }

    /// 精确匹配分数。
    fn exact_match_score(&self, trigger: &str, input: &str) -> f64 {
        if trigger == input { 1.0 } else { 0.0 }
    }

    /// 前缀匹配分数。
    fn prefix_match_score(&self, trigger: &str, input: &str) -> f64 {
        if input.starts_with(trigger) || trigger.starts_with(input) {
            let overlap = trigger.len().min(input.len());
            let max_len = trigger.len().max(input.len());
            overlap as f64 / max_len as f64
        } else {
            0.0
        }
    }

    /// 子串匹配分数。
    fn substring_match_score(&self, trigger: &str, input: &str) -> f64 {
        if input.contains(trigger) || trigger.contains(input) {
            let overlap = trigger.len().min(input.len());
            let max_len = trigger.len().max(input.len());
            (overlap as f64 / max_len as f64) * 0.5 // 子串匹配权重较低
        } else {
            0.0
        }
    }

    /// 位置分数（开头匹配权重更高）。
    fn position_score(&self, trigger: &str, input: &str) -> f64 {
        if let Some(pos) = input.find(trigger) {
            let ratio = pos as f64 / input.len() as f64;
            // 开头位置得分高，结尾得分低
            if ratio < 0.2 {
                self.config.position_weights[0]
            } else if ratio < 0.6 {
                self.config.position_weights[1]
            } else {
                self.config.position_weights[2]
            }
        } else if let Some(pos) = trigger.find(input) {
            // 输入在触发器中的位置
            let ratio = pos as f64 / trigger.len() as f64;
            if ratio < 0.2 {
                self.config.position_weights[0] * 0.5
            } else if ratio < 0.6 {
                self.config.position_weights[1] * 0.5
            } else {
                self.config.position_weights[2] * 0.5
            }
        } else {
            0.0
        }
    }

    /// TF-IDF分数。
    fn tfidf_score(&self, triggers: &[String], input_words: &[String]) -> f64 {
        if input_words.is_empty() || self.term_frequency.is_empty() {
            return 0.0;
        }

        let mut score = 0.0;
        let total_terms = self.term_frequency.values().sum::<usize>() as f64;

        for input_word in input_words {
            let tf = self.term_frequency.get(input_word).copied().unwrap_or(0) as f64 / total_terms;
            let idf = if tf > 0.0 {
                // 词频高的词重要性低
                1.0 / (1.0 + tf)
            } else {
                1.0 // 未知词给予中等权重
            };

            // 检查是否在触发器中出现
            for trigger in triggers {
                let trigger_words = self.tokenize(&trigger.to_lowercase());
                if trigger_words.contains(input_word) {
                    score += idf;
                }
            }
        }

        // 归一化
        score / input_words.len().max(1) as f64
    }

    /// 描述匹配分数。
    fn description_score(&self, skill: &Skill, input: &str) -> f64 {
        let desc_lower = skill.description.to_lowercase();
        let input_words = self.tokenize(input);

        let mut matches = 0;
        for word in &input_words {
            if desc_lower.contains(word) {
                matches += 1;
            }
        }

        if input_words.is_empty() {
            0.0
        } else {
            matches as f64 / input_words.len() as f64
        }
    }

    /// 使用频率分数（高频使用的技能排名更高）。
    fn frequency_score(&self, skill_name: &str) -> f64 {
        let usage = self.usage_frequency.get(skill_name).copied().unwrap_or(0);
        // 使用频率归一化：log(1 + count) / log(1 + max)
        let max_usage = self.usage_frequency.values().max().copied().unwrap_or(1);
        if max_usage == 0 {
            0.0
        } else {
            (1.0 + usage as f64).ln() / (1.0 + max_usage as f64).ln()
        }
    }

    /// 文本分词。
    fn tokenize(&self, text: &str) -> Vec<String> {
        // 简单分词：按空格和特殊字符分割
        text.split_whitespace()
            .flat_map(|word| {
                // 处理驼峰命名
                let mut parts = vec![word.to_lowercase()];
                // 检查驼峰
                let (camel_tail, mut camel_parts) = word.chars().fold(
                    (String::new(), Vec::new()),
                    |(mut current, mut parts), c| {
                        if c.is_uppercase() && !current.is_empty() {
                            parts.push(current.to_lowercase());
                            current = c.to_lowercase().to_string();
                        } else {
                            current.push(c.to_lowercase().next().unwrap_or(c));
                        }
                        (current, parts)
                    },
                );
                if !camel_tail.is_empty() {
                    camel_parts.push(camel_tail.to_lowercase());
                }
                if !camel_parts.is_empty() {
                    parts.extend(camel_parts);
                }
                parts
            })
            .filter(|w| w.len() > 1) // 过滤单字符
            .collect()
    }
}

impl Default for EnhancedSkillRanker {
    fn default() -> Self {
        Self::with_config(EnhancedRankingConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_skill(name: &str, triggers: &[&str], desc: &str) -> Skill {
        Skill {
            name: name.to_string(),
            display_name: None,
            triggers: triggers.iter().map(|s| s.to_string()).collect(),
            description: desc.to_string(),
            has_user_specified_description: true,
            loaded_from: crate::SkillLoadedFrom::Skills,
            when_to_use: None,
            model: None,
            effort: None,
            execution_context: None,
            agent: None,
            shell: None,
            allowed_tools: Vec::new(),
            argument_hint: None,
            argument_names: Vec::new(),
            paths: None,
            dependencies: Vec::new(),
            injection: desc.to_string(),
            injection_mode: crate::InjectionMode::Append,
            source_file: None,
            path: None,
            plugin: None,
            mcp_source: None,
            is_enabled: true,
            user_invocable: true,
            disable_model_invocation: false,
            scope: crate::SkillScope::default(),
        }
    }

    #[test]
    fn test_exact_match() {
        let ranker = EnhancedSkillRanker::new();
        let skills = vec![
            make_skill("debug", &["debug"], "Debug helper"),
            make_skill("test", &["test"], "Test runner"),
        ];

        let ranked = ranker.rank(&skills, "debug");
        assert_eq!(ranked[0].skill.name, "debug");
        assert!(ranked[0].score_breakdown.exact_match > 0.0);
    }

    #[test]
    fn test_prefix_match() {
        let ranker = EnhancedSkillRanker::new();
        let skills = vec![
            make_skill("debug-mode", &["debug-*"], "Debug mode skill"),
            make_skill("test", &["test"], "Test skill"),
        ];

        let ranked = ranker.rank(&skills, "debug");
        assert!(!ranked.is_empty());
    }

    #[test]
    fn test_frequency_score() {
        let mut ranker = EnhancedSkillRanker::new();
        ranker.record_usage("popular");
        ranker.record_usage("popular");
        ranker.record_usage("popular");

        let skills = vec![
            make_skill("popular", &["popular"], "Popular skill"),
            make_skill("rare", &["rare"], "Rare skill"),
        ];

        let ranked = ranker.rank(&skills, "skill");
        // 两个都匹配 "skill" 在描述中，但 popular 有频率加分
        assert!(ranked.iter().any(|r| r.skill.name == "popular"));
    }

    #[test]
    fn test_tokenize() {
        let ranker = EnhancedSkillRanker::new();
        let tokens = ranker.tokenize("debugMode test-case");

        assert!(tokens.contains(&"debugmode".to_string()));
        assert!(tokens.contains(&"debug".to_string()));
        assert!(tokens.contains(&"mode".to_string()));
        assert!(tokens.contains(&"test-case".to_string()));
    }
}
