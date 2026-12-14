use crate::Skill;

/// 触发规则。
///
/// 规则支持按关键词命中用户输入，支持通配符（* 和 ?）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerRule {
    /// 关键词。
    pub keyword: String,
}

/// 触发命中。
///
/// 命中包含技能名称和命中关键词。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerMatch {
    /// 技能名称。
    pub skill_name: String,
    /// 命中关键词。
    pub keyword: String,
}

impl TriggerRule {
    /// 创建触发规则。
    ///
    /// `keyword` 是关键词。
    pub fn new(keyword: impl Into<String>) -> Self {
        Self {
            keyword: keyword.into(),
        }
    }

    /// 匹配技能。
    ///
    /// `skill` 是技能；`input` 是用户输入。
    /// 支持通配符：*（匹配任意字符）和 ?（匹配单个字符）。
    pub fn matches(&self, skill: &Skill, input: &str) -> Option<TriggerMatch> {
        let input_lower = input.to_lowercase();
        let keyword_lower = self.keyword.to_lowercase();

        // 检查主关键词（支持通配符）
        if trigger_matches(&keyword_lower, &input_lower) {
            return Some(TriggerMatch {
                skill_name: skill.name.clone(),
                keyword: self.keyword.clone(),
            });
        }

        // 检查技能的所有触发词（支持通配符）
        for trigger in &skill.triggers {
            let trigger_lower = trigger.to_lowercase();
            if trigger_matches(&trigger_lower, &input_lower) {
                return Some(TriggerMatch {
                    skill_name: skill.name.clone(),
                    keyword: trigger.clone(),
                });
            }
        }

        None
    }
}

/// 检查触发词是否匹配输入（支持通配符）。
///
/// - `*` 匹配任意数量的字符
/// - `?` 匹配单个字符
fn trigger_matches(trigger: &str, input: &str) -> bool {
    if pattern_contains_glob(trigger) {
        // 使用通配符匹配
        glob_pattern_matches(trigger, input)
    } else {
        // 精确子串匹配
        input.contains(trigger)
    }
}

/// 检查模式是否包含通配符。
fn pattern_contains_glob(pattern: &str) -> bool {
    pattern.bytes().any(|byte| matches!(byte, b'*' | b'?'))
}

/// 通配符模式匹配。
///
/// 使用与 discovery.rs 相同的递归匹配算法。
fn glob_pattern_matches(pattern: &str, text: &str) -> bool {
    fn inner(pattern: &[u8], text: &[u8]) -> bool {
        match pattern.split_first() {
            None => text.is_empty(),
            Some((&b'*', rest)) => {
                // * 匹配任意数量的字符（包括空）
                inner(rest, text) || (!text.is_empty() && inner(pattern, &text[1..]))
            }
            Some((&b'?', rest)) => {
                // ? 匹配单个字符
                !text.is_empty() && inner(rest, &text[1..])
            }
            Some((&expected, rest)) => {
                // 精确字符匹配
                text.split_first()
                    .is_some_and(|(&actual, tail)| actual == expected && inner(rest, tail))
            }
        }
    }

    inner(pattern.as_bytes(), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exact_match() {
        assert!(trigger_matches("rust", "rust programming"));
        assert!(trigger_matches("rust", "I love rust"));
        assert!(!trigger_matches("rust", "python programming"));
    }

    #[test]
    fn test_wildcard_star() {
        // 前缀通配符
        assert!(trigger_matches("rust*", "rust"));
        assert!(trigger_matches("rust*", "rust-lang"));
        assert!(trigger_matches("rust*", "rusty"));
        assert!(!trigger_matches("rust*", "python"));

        // 后缀通配符
        assert!(trigger_matches("*test", "test"));
        assert!(trigger_matches("*test", "run test"));
        assert!(trigger_matches("*test", "cargo test"));

        // 中间通配符
        assert!(trigger_matches("api-*", "api-v1"));
        assert!(trigger_matches("api-*", "api-v2"));
        assert!(trigger_matches("api-*", "api-new"));
    }

    #[test]
    fn test_wildcard_question() {
        // 单字符通配符
        assert!(trigger_matches("api-?", "api-1"));
        assert!(trigger_matches("api-?", "api-v"));
        assert!(trigger_matches("api-?", "api-2"));
        assert!(!trigger_matches("api-?", "api-v1")); // ? 只匹配一个字符

        // 多个问号
        assert!(trigger_matches("test??", "test12"));
        assert!(trigger_matches("test??", "testab"));
        assert!(!trigger_matches("test??", "test1"));
    }

    #[test]
    fn test_combined_wildcards() {
        assert!(trigger_matches("*-v?", "api-v1"));
        assert!(trigger_matches("*-v?", "service-v2"));
        assert!(trigger_matches("rust*?", "rusty"));
        assert!(trigger_matches("rust*?", "rustlang"));
    }
}
