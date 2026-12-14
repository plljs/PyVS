use crate::discovery::InjectionMode;
use crate::{Skill, SkillError, SkillRanker};
use std::time::{Duration, Instant};

/// 注入后的技能。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectedSkill {
    pub name: String,
    pub content: String,
    pub mode: InjectionMode,
}

/// 技能注入器。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SkillInjector;

impl SkillInjector {
    /// 执行技能注入。
    pub fn inject(
        skills: &[Skill],
        input: &str,
        limit: usize,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<Vec<InjectedSkill>, SkillError> {
        if cancelled {
            return Err(SkillError::Cancelled);
        }
        let started_at = Instant::now();
        let mut injected = Vec::new();
        let ranker = SkillRanker::new();
        for ranked in ranker.rank(skills, input).into_iter().take(limit) {
            if started_at.elapsed() > timeout {
                return Err(SkillError::TimedOut);
            }
            injected.push(InjectedSkill {
                name: ranked.skill.name,
                content: ranked.skill.injection,
                mode: ranked.skill.injection_mode,
            });
        }
        Ok(injected)
    }

    /// 将注入的技能组合成最终上下文。
    pub fn compose_context(injected: &[InjectedSkill], base_context: &str) -> String {
        let mut prepend = Vec::new();
        let mut append = Vec::new();
        let mut replaces = Vec::new();

        for skill in injected {
            match skill.mode {
                InjectionMode::Prepend => prepend.push(skill.content.as_str()),
                InjectionMode::Append => append.push(skill.content.as_str()),
                InjectionMode::Replace => replaces.push(skill.content.as_str()),
            }
        }

        // Replace 模式覆盖整个上下文
        if let Some(replacement) = replaces.first() {
            return replacement.to_string();
        }

        let mut result = String::new();
        for p in &prepend {
            result.push_str(p);
            result.push('\n');
        }
        result.push_str(base_context);
        for a in &append {
            result.push('\n');
            result.push_str(a);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::InjectionMode;

    fn make_skill(name: &str, injection: &str, mode: InjectionMode) -> Skill {
        let mut skill = Skill::new(name, "desc", vec![name.to_string()], injection).unwrap();
        skill.injection_mode = mode;
        skill
    }

    #[test]
    fn injects_ranked_skills() {
        let skill = make_skill("rust", "Use Rust rules", InjectionMode::Append);
        let injected = SkillInjector::inject(
            &[skill],
            "please use rust",
            1,
            false,
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(injected[0].name, "rust");
        assert_eq!(injected[0].mode, InjectionMode::Append);
    }

    #[test]
    fn inject_cancelled() {
        assert!(matches!(
            SkillInjector::inject(&[], "", 1, true, Duration::from_secs(1)),
            Err(SkillError::Cancelled)
        ));
    }

    #[test]
    fn compose_context_append() {
        let skills = vec![InjectedSkill {
            name: "test".to_string(),
            content: "appended".to_string(),
            mode: InjectionMode::Append,
        }];
        let result = SkillInjector::compose_context(&skills, "base");
        assert_eq!(result, "base\nappended");
    }

    #[test]
    fn compose_context_prepend() {
        let skills = vec![InjectedSkill {
            name: "test".to_string(),
            content: "prepended".to_string(),
            mode: InjectionMode::Prepend,
        }];
        let result = SkillInjector::compose_context(&skills, "base");
        assert_eq!(result, "prepended\nbase");
    }

    #[test]
    fn compose_context_replace() {
        let skills = vec![InjectedSkill {
            name: "test".to_string(),
            content: "replaced".to_string(),
            mode: InjectionMode::Replace,
        }];
        let result = SkillInjector::compose_context(&skills, "base");
        assert_eq!(result, "replaced");
    }
}
