//! 策略文件解析器 —— 从 TOML/YAML 配置加载执行策略。
//!
//! 受 Codex execpolicy 的 `parser.rs` 启发，并针对 PoemAI 配置中心集成重新设计。

use crate::decision::ExecDecision;
use crate::error::{ExecPolicyError, ExecPolicyResult};
use crate::policy::ExecPolicy;
use crate::rule::{ExecPolicyRules, PrefixRule};

/// 从规则集读取的策略解析器。
pub struct PolicyParser;

impl PolicyParser {
    /// 将规则集解析为 ExecPolicy。
    pub fn parse(rules: ExecPolicyRules) -> ExecPolicyResult<ExecPolicy> {
        let mut policy = ExecPolicy::empty();

        for ser in rules.command_rules {
            let rule = ser
                .to_rule()
                .map_err(|e| ExecPolicyError::ParseError(format!("command rule: {e}")))?;
            policy.add_prefix_rule(rule);
        }

        for ser in rules.network_rules {
            let rule = ser
                .to_rule()
                .map_err(|e| ExecPolicyError::ParseError(format!("network rule: {e}")))?;
            policy.add_network_rule(rule);
        }

        Ok(policy)
    }

    /// 从 TOML 字符串解析。
    pub fn from_toml(input: &str) -> ExecPolicyResult<ExecPolicy> {
        let rules: ExecPolicyRules =
            toml::from_str(input).map_err(|e| ExecPolicyError::ParseError(format!("TOML: {e}")))?;
        Self::parse(rules)
    }

    /// 从 JSON 字符串解析。
    pub fn from_json(input: &str) -> ExecPolicyResult<ExecPolicy> {
        let rules: ExecPolicyRules = serde_json::from_str(input)
            .map_err(|e| ExecPolicyError::ParseError(format!("JSON: {e}")))?;
        Self::parse(rules)
    }

    /// 构建默认的“安全”策略——允许常见只读命令，写入操作则提示确认。
    pub fn default_safe_policy() -> ExecPolicy {
        let mut policy = ExecPolicy::empty();

        // 只读命令 —— 始终允许
        for cmd in &["ls", "cat", "head", "tail", "less", "more", "pwd", "which"] {
            policy.add_prefix_rule(PrefixRule {
                pattern: crate::rule::PrefixPattern {
                    first: cmd.to_string(),
                    rest: vec![],
                },
                decision: ExecDecision::Allow,
                justification: None,
            });
        }

        // 可能具有破坏性 —— 需要提示确认
        for cmd in &["rm", "rmdir", "mv", "cp", "chmod", "chown", "mkfs", "dd"] {
            policy.add_prefix_rule(PrefixRule {
                pattern: crate::rule::PrefixPattern {
                    first: cmd.to_string(),
                    rest: vec![],
                },
                decision: ExecDecision::Prompt,
                justification: None,
            });
        }

        policy
    }

    /// 构建"严格"策略 —— 禁止破坏性命令。
    pub fn strict_policy() -> ExecPolicy {
        let mut policy = Self::default_safe_policy();

        for cmd in &["rm", "mkfs", "dd", "fdisk", "format"] {
            policy.add_prefix_rule(PrefixRule {
                pattern: crate::rule::PrefixPattern {
                    first: cmd.to_string(),
                    rest: vec![],
                },
                decision: ExecDecision::Forbidden,
                justification: Some("destructive command blocked by strict policy".into()),
            });
        }

        policy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_from_toml() {
        let toml = r#"
[[command_rules]]
prefix = ["git", "push"]
decision = "forbidden"
justification = "no direct pushing"

[[command_rules]]
prefix = ["git", "pull"]
decision = "allow"

[[network_rules]]
host = "api.github.com"
protocol = "https"
decision = "allow"
"#;

        let policy = PolicyParser::from_toml(toml).unwrap();
        let summary = policy.rule_summary();
        assert_eq!(summary.prefix_rule_count, 2);
        assert_eq!(summary.network_rule_count, 1);
    }

    #[test]
    fn test_default_safe_policy() {
        let mut policy = PolicyParser::default_safe_policy();

        let eval = policy.evaluate_command(
            &["ls".into(), "-la".into()],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &Default::default(),
        );
        assert_eq!(eval.decision, ExecDecision::Allow);

        let eval = policy.evaluate_command(
            &["rm".into(), "-rf".into(), "/".into()],
            None::<&dyn Fn(&[String]) -> ExecDecision>,
            &Default::default(),
        );
        assert_eq!(eval.decision, ExecDecision::Prompt);
    }
}
