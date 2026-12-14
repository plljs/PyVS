//! 执行策略决策类型。
//!
//! 将 Codex execpolicy 的 `Decision` 枚举（Allow/Prompt/Forbidden）
//! 与 PoemAI 权限引擎的 `PermissionDecision` 语义相融合。

use serde::{Deserialize, Serialize};

/// 三级执行决策。
///
/// - **Allow**：命令可以无需进一步审批直接运行。
/// - **Prompt**：请求用户显式审批；在自动模式下可能被拒绝。
/// - **Forbidden**：命令被无条件阻止。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExecDecision {
    Allow,
    Prompt,
    Forbidden,
}

impl ExecDecision {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "allow" => Ok(Self::Allow),
            "prompt" | "ask" => Ok(Self::Prompt),
            "forbidden" | "deny" | "block" => Ok(Self::Forbidden),
            _ => Err(format!("unknown decision: {raw}")),
        }
    }

    /// 返回 `true` 表示该决策允许执行（allow 或 prompt）。
    pub fn is_permissive(&self) -> bool {
        matches!(self, Self::Allow | Self::Prompt)
    }

    /// 仅当该动作无需用户交互即可继续时返回 `true`。
    pub fn is_auto_approved(&self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// 携带来源信息的单条规则匹配。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleMatch {
    PrefixRuleMatch {
        matched_prefix: Vec<String>,
        decision: ExecDecision,
        justification: Option<String>,
    },
    NetworkRuleMatch {
        host: String,
        protocol: NetworkProtocol,
        decision: ExecDecision,
        justification: Option<String>,
    },
    HeuristicsRuleMatch {
        command: Vec<String>,
        decision: ExecDecision,
        reason: String,
    },
}

impl RuleMatch {
    pub fn decision(&self) -> ExecDecision {
        match self {
            Self::PrefixRuleMatch { decision, .. }
            | Self::NetworkRuleMatch { decision, .. }
            | Self::HeuristicsRuleMatch { decision, .. } => *decision,
        }
    }
}

/// 网络规则使用的网络协议。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum NetworkProtocol {
    Http,
    Https,
    Socks5Tcp,
    Socks5Udp,
    All,
}

impl NetworkProtocol {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "http" => Ok(Self::Http),
            "https" => Ok(Self::Https),
            "socks5_tcp" => Ok(Self::Socks5Tcp),
            "socks5_udp" => Ok(Self::Socks5Udp),
            "all" | "*" => Ok(Self::All),
            _ => Err(format!("unknown protocol: {raw}")),
        }
    }
}

/// 完整的评估结果 —— 一条或多条规则匹配归并为一个决策。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluation {
    pub decision: ExecDecision,
    pub matched_rules: Vec<RuleMatch>,
    pub explanation: String,
}

impl Evaluation {
    pub fn from_matches(matched_rules: Vec<RuleMatch>) -> Self {
        let decision = matched_rules
            .iter()
            .map(|m| m.decision())
            .max()
            .unwrap_or(ExecDecision::Forbidden);

        let explanation = if matched_rules.is_empty() {
            "No matching rules — default policy applied".to_string()
        } else {
            let reasons: Vec<String> = matched_rules
                .iter()
                .map(|m| match m {
                    RuleMatch::PrefixRuleMatch { justification, .. } => justification
                        .clone()
                        .unwrap_or_else(|| "prefix rule match".to_string()),
                    RuleMatch::NetworkRuleMatch { justification, .. } => justification
                        .clone()
                        .unwrap_or_else(|| "network rule match".to_string()),
                    RuleMatch::HeuristicsRuleMatch { reason, .. } => reason.clone(),
                })
                .collect();
            reasons.join("; ")
        };

        Self {
            decision,
            matched_rules,
            explanation,
        }
    }

    /// 空的"允许一切"评估（在未配置策略时使用）。
    pub fn allow_all() -> Self {
        Self {
            decision: ExecDecision::Allow,
            matched_rules: vec![],
            explanation: "No policy configured — all actions allowed".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decision_ordering() {
        assert!(ExecDecision::Forbidden > ExecDecision::Prompt);
        assert!(ExecDecision::Prompt > ExecDecision::Allow);
    }

    #[test]
    fn test_evaluation_collapse() {
        let ev = Evaluation::from_matches(vec![RuleMatch::PrefixRuleMatch {
            matched_prefix: vec!["npm".to_string(), "install".to_string()],
            decision: ExecDecision::Allow,
            justification: None,
        }]);
        assert_eq!(ev.decision, ExecDecision::Allow);
    }
}
