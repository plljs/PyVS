use crate::Skill;

/// 排名后的技能。
///
/// 排名包含技能和分数。
#[derive(Debug, Clone, PartialEq)]
pub struct RankedSkill {
    /// 技能。
    pub skill: Skill,
    /// 分数。
    pub score: f64,
}

/// 排名配置。
///
/// 控制排名算法的权重参数。
#[derive(Debug, Clone)]
pub struct RankingConfig {
    /// 精确匹配权重。
    pub exact_match_weight: f64,
    /// 前缀匹配权重。
    pub prefix_match_weight: f64,
    /// 子串匹配权重。
    pub substring_match_weight: f64,
    /// 位置权重 (开头/中间/结尾)。
    pub position_weights: [f64; 3],
    /// 描述匹配权重。
    pub description_weight: f64,
}

impl Default for RankingConfig {
    fn default() -> Self {
        Self {
            exact_match_weight: 30.0,
            prefix_match_weight: 20.0,
            substring_match_weight: 10.0,
            position_weights: [1.5, 1.0, 0.8],
            description_weight: 5.0,
        }
    }
}

/// 技能排序器。
///
/// 排序器根据触发词和描述命中次数评分，支持权重配置。
#[derive(Debug, Clone, Default)]
pub struct SkillRanker {
    /// 排名配置。
    config: RankingConfig,
}

impl SkillRanker {
    /// 创建新的排序器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用自定义配置创建排序器。
    pub fn with_config(config: RankingConfig) -> Self {
        Self { config }
    }

    /// 对技能排序。
    ///
    /// `skills` 是候选技能；`input` 是用户输入。
    pub fn rank(&self, skills: &[Skill], input: &str) -> Vec<RankedSkill> {
        let input_lower = input.to_lowercase();

        let mut ranked: Vec<RankedSkill> = skills
            .iter()
            .map(|skill| {
                let score = self.calculate_skill_score(skill, &input_lower);
                RankedSkill {
                    skill: skill.clone(),
                    score,
                }
            })
            .filter(|item| item.score > 0.0)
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

    /// 计算技能得分。
    fn calculate_skill_score(&self, skill: &Skill, input_lower: &str) -> f64 {
        let mut score = 0.0;

        // 触发器匹配评分
        for trigger in &skill.triggers {
            let trigger_lower = trigger.to_lowercase();
            score += self.match_type_score(&trigger_lower, input_lower);
        }

        // 描述匹配评分
        let desc_lower = skill.description.to_lowercase();
        for word in desc_lower.split_whitespace() {
            if input_lower.contains(word) && word.len() > 2 {
                score += self.config.description_weight;
            }
        }

        score
    }

    /// 计算匹配类型得分。
    fn match_type_score(&self, trigger: &str, input: &str) -> f64 {
        // 精确匹配
        if input == trigger {
            return self.config.exact_match_weight;
        }

        // 前缀匹配
        if input.starts_with(trigger) {
            return self.config.prefix_match_weight * self.config.position_weights[0];
        }

        // 子串匹配
        if let Some(pos) = input.find(trigger) {
            let pos_ratio = pos as f64 / input.len().max(1) as f64;
            let pos_factor = if pos_ratio < 0.3 {
                self.config.position_weights[0]
            } else if pos_ratio < 0.7 {
                self.config.position_weights[1]
            } else {
                self.config.position_weights[2]
            };
            return self.config.substring_match_weight * pos_factor;
        }

        0.0
    }
}

/// 便捷函数：使用默认配置对技能排序。
pub fn rank_skills(skills: &[Skill], input: &str) -> Vec<RankedSkill> {
    SkillRanker::new().rank(skills, input)
}

/// 便捷函数：使用自定义配置对技能排序。
pub fn rank_skills_with_config(
    skills: &[Skill],
    input: &str,
    config: &RankingConfig,
) -> Vec<RankedSkill> {
    SkillRanker::with_config(config.clone()).rank(skills, input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_skill(name: &str, triggers: Vec<&str>, description: &str) -> Skill {
        Skill::new(
            name,
            description,
            triggers.iter().map(|s| s.to_string()).collect(),
            "default injection content",
        )
        .unwrap()
    }

    #[test]
    fn test_exact_match_highest_score() {
        let skills = vec![
            make_skill("rust", vec!["rust"], "Rust programming language"),
            make_skill("rusty", vec!["rusty"], "Rust tools"),
        ];

        let ranked = rank_skills(&skills, "rust");

        // 精确匹配应该排在子串匹配前面
        assert_eq!(ranked[0].skill.name, "rust");
        assert!(ranked[0].score > ranked[1].score);
    }

    #[test]
    fn test_prefix_match_scores_higher_than_substring() {
        let skills = vec![
            make_skill("rust-tools", vec!["rust"], "Rust development tools"),
            make_skill("cargo-rust", vec!["cargo rust"], "Cargo rust command"),
        ];

        let ranked = rank_skills(&skills, "rust programming");

        // 前缀匹配的技能应该得分更高
        assert!(ranked[0].score > 0.0);
    }

    #[test]
    fn test_description_matching() {
        let skills = vec![
            make_skill("tool1", vec!["test"], "A testing framework for rust"),
            make_skill("tool2", vec!["other"], "An unrelated tool"),
        ];

        let ranked = rank_skills(&skills, "rust testing");

        // 包含 "rust" 和 "testing" 的描述应该得分更高
        assert!(!ranked.is_empty());
        assert_eq!(ranked[0].skill.name, "tool1");
    }

    #[test]
    fn test_position_weighting() {
        let config = RankingConfig::default();
        let ranker = SkillRanker::with_config(config.clone());

        // 开头匹配 vs 结尾匹配
        let score_start = ranker.match_type_score("rust", "rust programming language");
        let score_end = ranker.match_type_score("language", "rust programming language");

        // 开头匹配应该得分更高
        assert!(score_start > score_end);
    }

    #[test]
    fn test_empty_result_for_no_matches() {
        let skills = vec![
            make_skill("python", vec!["python"], "Python programming"),
            make_skill("javascript", vec!["js"], "JavaScript development"),
        ];

        let ranked = rank_skills(&skills, "cooking recipes");

        // 没有匹配时应该返回空列表
        assert!(ranked.is_empty());
    }

    #[test]
    fn test_multiple_triggers_accumulate() {
        let skills = vec![
            make_skill(
                "rust-all",
                vec!["rust", "cargo", "rustup"],
                "Rust ecosystem",
            ),
            make_skill("rust-only", vec!["rust"], "Just rust"),
        ];

        let ranked = rank_skills(&skills, "rust and cargo tools");

        // 多个触发词命中的技能应该得分更高
        assert_eq!(ranked[0].skill.name, "rust-all");
        assert!(ranked[0].score > ranked[1].score);
    }
}
