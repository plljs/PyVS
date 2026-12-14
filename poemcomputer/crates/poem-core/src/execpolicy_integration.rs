//! poem-core 的执行策略集成。
//!
//! 此模块将 poem-execpolicy 集成到核心执行流程中，
//! 在工具执行边界提供命令和网络批准检查。
//!
//! ## 集成点
//!
//! 1. 工具使用前：在执行 Bash/Shell 工具之前，对照
//! execpolicy 命令规则进行检查。
//! 2. 网络请求：在允许出站网络访问之前，对照
//! execpolicy 网络规则进行检查。
//! 3. 权限桥接：当 poem-execpolicy 中启用了 permission-bridge 时，
//! 现有的 PermissionRule 对象将被转换
//! 为 execpolicy 规则，以实现统一的策略管理。
//!
//! ## 用法
//!
//! ```rust,ignore
//! use poem_core::execpolicy_integration::ExecPolicyGuard;
//!
//! let guard = ExecPolicyGuard::from_config(policy_config)?;
//! let decision = guard.check_command(&["npm", "install", "lodash"])?;
//! match decision {
//!     ExecDecision::Allow => { /* proceed */ }
//!     ExecDecision::Prompt => { /* ask user */ }
//!     ExecDecision::Forbidden => { /* block */ }
//! }
//! ```

use poem_execpolicy::{
    Evaluation, ExecDecision, ExecPolicy, ExecPolicyError, ExecPolicyOptions, NetworkProtocol,
    NetworkRule, PolicyParser, PrefixRule,
};

/// 一个包装了 `ExecPolicy` 的守卫，用于核心执行循环中。  
///  
/// 这是 poem-execpolicy 与 poem-core 之间的主要集成点。  
/// 它可以从多种来源构建：  
///  
/// - 从 TOML 配置字符串（通过 `PolicyParser::from_toml`）  
/// - 从预构建的策略（strict、safe、default）  
/// - 从现有的 PermissionRules（通过 permission-bridge 特性）  
///  
/// 评估会修改内部决策缓存，因此 `check_command` / `check_network`  
/// 使用 `&mut self`（匹配 `ExecPolicy::evaluate_command` / `evaluate_network`）。
pub struct ExecPolicyGuard {
    policy: ExecPolicy,
    options: ExecPolicyOptions,
    wildcard_rules: Vec<ToolWildcardRule>,
}

/// Tool names whose scoped rules are stored as a leading argv token (`["Bash", ...]`).
fn is_shell_tool_name(name: &str) -> bool {
    matches!(name, "Bash" | "PowerShell")
}

struct ToolWildcardRule {
    tool_name: String,
    pattern: String,
    decision: ExecDecision,
    justification: Option<String>,
}

impl ExecPolicyGuard {
    /// 使用默认选项从现有的 ExecPolicy 创建守卫。
    pub fn new(policy: ExecPolicy) -> Self {
        Self {
            policy,
            options: ExecPolicyOptions::default(),
            wildcard_rules: Vec::new(),
        }
    }

    /// 从 TOML 配置字符串创建守卫。
    pub fn from_toml(toml_str: &str) -> Result<Self, ExecPolicyError> {
        let policy = PolicyParser::from_toml(toml_str)?;
        Ok(Self::new(policy))
    }

    /// 从 JSON 配置字符串创建守卫。
    pub fn from_json(json_str: &str) -> Result<Self, ExecPolicyError> {
        let policy = PolicyParser::from_json(json_str)?;
        Ok(Self::new(policy))
    }

    pub fn merge_toml(&mut self, source: &str) -> Result<(), ExecPolicyError> {
        self.policy.merge(PolicyParser::from_toml(source)?);
        Ok(())
    }

    pub fn merge_json(&mut self, source: &str) -> Result<(), ExecPolicyError> {
        self.policy.merge(PolicyParser::from_json(source)?);
        Ok(())
    }

    /// 使用最严格的策略（默认全部拒绝）创建守卫。
    pub fn strict() -> Self {
        Self::new(PolicyParser::strict_policy())
    }

    /// 使用安全策略（允许常见开发命令）创建守卫。
    pub fn safe() -> Self {
        Self::new(PolicyParser::default_safe_policy())
    }

    /// 使用空策略创建守卫（无规则；当未提供启发式规则时，评估回退到  
    /// 启发式规则或Forbidden）。
    pub fn default_policy() -> Self {
        Self::new(ExecPolicy::empty())
    }

    /// 根据执行策略检查一条命令。  
    ///  
    /// 返回包含匹配规则和决定的评估结果。  
    /// 未提供启发式回退；不匹配的命令评估为  
    /// `Forbidden`（故障关闭）。
    pub fn check_command(&mut self, cmd: &[String]) -> Evaluation {
        self.policy.evaluate_command(cmd, None, &self.options)
    }

    /// 首先根据工具作用域规则检查命令，然后回退到原始命令规则。
    /// 诸如 `Bash(git diff:*)` 之类的权限规则以前缀表示
    /// `["Bash", "git", "diff"]`，而独立的 Codex 风格规则继续使用
    /// `["git", "diff"]`。
    pub fn check_tool_command(&mut self, tool_name: &str, cmd: &[String]) -> Evaluation {
        let command = cmd.join(" ");
        let case_insensitive = tool_name == "PowerShell";
        let wildcard_matches = self
            .wildcard_rules
            .iter()
            .filter(|rule| rule.tool_name == tool_name)
            .filter(|rule| {
                poem_permission::match_wildcard_pattern(&rule.pattern, &command, case_insensitive)
            })
            .map(|rule| poem_execpolicy::RuleMatch::HeuristicsRuleMatch {
                command: cmd.to_vec(),
                decision: rule.decision,
                reason: rule
                    .justification
                    .clone()
                    .unwrap_or_else(|| format!("wildcard rule: {}", rule.pattern)),
            })
            .collect::<Vec<_>>();
        if !wildcard_matches.is_empty() {
            return Evaluation::from_matches(wildcard_matches);
        }
        let prompt_on_unmatched = |_: &[String]| ExecDecision::Prompt;
        let mut scoped = Vec::with_capacity(cmd.len() + 1);
        scoped.push(tool_name.to_string());
        scoped.extend_from_slice(cmd);
        let scoped_evaluation =
            self.policy
                .evaluate_command(&scoped, Some(&prompt_on_unmatched), &self.options);
        if scoped_evaluation
            .matched_rules
            .iter()
            .any(|matched| matches!(matched, poem_execpolicy::RuleMatch::PrefixRuleMatch { .. }))
        {
            return scoped_evaluation;
        }
        // Unscoped fallback: a command whose argv[0] names another shell tool
        // (e.g. PowerShell running `Bash git diff`) would otherwise match the
        // tool-scoped rule `["Bash", "git", "diff"]` through the bare path.
        if cmd
            .first()
            .is_some_and(|first| is_shell_tool_name(first) && first != tool_name)
        {
            return Evaluation::from_matches(vec![
                poem_execpolicy::RuleMatch::HeuristicsRuleMatch {
                    command: cmd.to_vec(),
                    decision: ExecDecision::Prompt,
                    reason: format!(
                        "command names shell tool {} while running under {tool_name}; requires explicit review",
                        cmd[0]
                    ),
                },
            ]);
        }
        self.policy
            .evaluate_command(cmd, Some(&prompt_on_unmatched), &self.options)
    }

    /// Evaluate the original shell command without losing quoting or compound
    /// command boundaries before policy matching.
    pub fn check_tool_command_line(
        &mut self,
        tool_name: &str,
        command: &str,
    ) -> Result<Evaluation, ExecPolicyError> {
        let case_insensitive = tool_name == "PowerShell";
        let wildcard_matches = self
            .wildcard_rules
            .iter()
            .filter(|rule| rule.tool_name == tool_name)
            .filter(|rule| {
                poem_permission::match_wildcard_pattern(&rule.pattern, command, case_insensitive)
            })
            .map(|rule| poem_execpolicy::RuleMatch::HeuristicsRuleMatch {
                command: vec![command.to_string()],
                decision: rule.decision,
                reason: rule
                    .justification
                    .clone()
                    .unwrap_or_else(|| format!("wildcard rule: {}", rule.pattern)),
            })
            .collect::<Vec<_>>();
        if !wildcard_matches.is_empty() {
            return Ok(Evaluation::from_matches(wildcard_matches));
        }
        if poem_execpolicy::contains_shell_control_syntax(command, case_insensitive) {
            return Ok(Evaluation::from_matches(vec![
                poem_execpolicy::RuleMatch::HeuristicsRuleMatch {
                    command: vec![command.to_string()],
                    decision: ExecDecision::Prompt,
                    reason: "compound shell syntax requires explicit full-command approval"
                        .to_string(),
                },
            ]));
        }
        let argv = match if case_insensitive {
            poem_execpolicy::tokenize_powershell_command_line(command)
        } else {
            poem_execpolicy::tokenize_command_line(command)
        } {
            Ok(argv) => argv,
            Err(error) => {
                // A malformed/incomplete command is not a backend failure. It
                // must remain gated behind explicit approval so Windows paths
                // ending in `\\` or an unfinished shell escape cannot make the
                // whole GUI operation fail before the permission flow runs.
                return Ok(Evaluation::from_matches(vec![
                    poem_execpolicy::RuleMatch::HeuristicsRuleMatch {
                        command: vec![command.to_string()],
                        decision: ExecDecision::Prompt,
                        reason: format!("command requires explicit review: {error}"),
                    },
                ]));
            }
        };
        Ok(self.check_tool_command(tool_name, &argv))
    }

    /// Add a command prefix after validating that it contains at least one non-empty token.
    pub fn add_command_prefix(
        &mut self,
        prefix: Vec<String>,
        decision: ExecDecision,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        let mut tokens = prefix
            .into_iter()
            .map(|token| token.trim().to_string())
            .collect::<Vec<_>>();
        if tokens.is_empty() || tokens.iter().any(String::is_empty) {
            return Err(ExecPolicyError::InvalidRule(
                "command prefix must contain non-empty tokens".to_string(),
            ));
        }
        let first = tokens.remove(0);
        self.add_command_rule(PrefixRule {
            pattern: poem_execpolicy::PrefixPattern {
                first,
                rest: tokens
                    .into_iter()
                    .map(poem_execpolicy::PatternToken::Single)
                    .collect(),
            },
            decision,
            justification,
        });
        Ok(())
    }

    pub fn add_allowed_command_prefix(
        &mut self,
        prefix: Vec<String>,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        self.add_command_prefix(prefix, ExecDecision::Allow, justification)
    }

    pub fn add_prompt_command_prefix(
        &mut self,
        prefix: Vec<String>,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        self.add_command_prefix(prefix, ExecDecision::Prompt, justification)
    }

    pub fn add_forbidden_command_prefix(
        &mut self,
        prefix: Vec<String>,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        self.add_command_prefix(prefix, ExecDecision::Forbidden, justification)
    }

    /// Check a command with a custom heuristics fallback.
    pub fn check_command_with_heuristics(
        &mut self,
        cmd: &[String],
        heuristics: &dyn Fn(&[String]) -> ExecDecision,
    ) -> Evaluation {
        self.policy
            .evaluate_command(cmd, Some(heuristics), &self.options)
    }

    /// 根据执行策略检查网络请求。  
    /// 返回包含匹配规则和决定的评估结果。
    pub fn check_network(&mut self, host: &str, protocol: NetworkProtocol) -> Evaluation {
        self.policy.evaluate_network(host, protocol)
    }

    /// 返回配置的网络规则的稳定快照，用于出站I/O守卫。  
    /// 这有意比暴露可变策略更窄：HTTP、MCP和Web工具仅需要主机/协议决策。
    pub fn network_rules(&self) -> Vec<NetworkRule> {
        self.policy.network_rules()
    }

    /// 获取底层策略（用于检查）。
    pub fn policy(&self) -> &ExecPolicy {
        &self.policy
    }

    /// 向策略中添加一条前缀规则。
    pub fn add_command_rule(&mut self, rule: PrefixRule) {
        self.policy.add_prefix_rule(rule);
    }

    pub fn add_tool_wildcard_rule(
        &mut self,
        tool_name: impl Into<String>,
        pattern: impl Into<String>,
        decision: ExecDecision,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        let tool_name = tool_name.into();
        let pattern = pattern.into();
        if tool_name.trim().is_empty() || pattern.trim().is_empty() {
            return Err(ExecPolicyError::InvalidRule(
                "tool wildcard rule must contain a tool name and pattern".to_string(),
            ));
        }
        self.wildcard_rules.push(ToolWildcardRule {
            tool_name,
            pattern,
            decision,
            justification,
        });
        Ok(())
    }

    pub fn add_allowed_tool_wildcard_rule(
        &mut self,
        tool_name: impl Into<String>,
        pattern: impl Into<String>,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        self.add_tool_wildcard_rule(tool_name, pattern, ExecDecision::Allow, justification)
    }

    pub fn add_prompt_tool_wildcard_rule(
        &mut self,
        tool_name: impl Into<String>,
        pattern: impl Into<String>,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        self.add_tool_wildcard_rule(tool_name, pattern, ExecDecision::Prompt, justification)
    }

    pub fn add_forbidden_tool_wildcard_rule(
        &mut self,
        tool_name: impl Into<String>,
        pattern: impl Into<String>,
        justification: Option<String>,
    ) -> Result<(), ExecPolicyError> {
        self.add_tool_wildcard_rule(tool_name, pattern, ExecDecision::Forbidden, justification)
    }

    /// 向策略中添加一条网络规则。
    pub fn add_network_rule(&mut self, rule: NetworkRule) {
        self.policy.add_network_rule(rule);
    }

    /// 获取当前策略的摘要。
    pub fn summary(&self) -> poem_execpolicy::ExecPolicySummary {
        self.policy.rule_summary()
    }
}

impl std::fmt::Debug for ExecPolicyGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecPolicyGuard")
            .field("summary", &self.policy.rule_summary())
            .finish()
    }
}

/// 便利方法：从预构建策略创建 `ExecPolicyGuard`。
pub enum PrebuiltPolicy {
    /// 拒绝所有命令和网络访问。
    Strict,
    /// 允许常见开发命令，其他情况提示。
    Safe,
    /// 空策略（大多数情况下提示，无匹配时故障关闭）。
    DefaultPolicy,
}

impl From<PrebuiltPolicy> for ExecPolicyGuard {
    fn from(prebuilt: PrebuiltPolicy) -> Self {
        match prebuilt {
            PrebuiltPolicy::Strict => Self::strict(),
            PrebuiltPolicy::Safe => Self::safe(),
            PrebuiltPolicy::DefaultPolicy => Self::default_policy(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strict_policy_denies_all() {
        let mut guard = ExecPolicyGuard::strict();
        let eval = guard.check_command(&["rm".into(), "-rf".into(), "/".into()]);
        assert_eq!(eval.decision, ExecDecision::Forbidden);
    }

    #[test]
    fn test_safe_policy_allows_common() {
        let mut guard = ExecPolicyGuard::safe();
        let eval = guard.check_command(&["ls".into(), "-la".into()]);
        // 安全策略应该允许或提示，而不是禁止常见命令
        assert_ne!(eval.decision, ExecDecision::Forbidden);
    }

    #[test]
    fn test_custom_rules() {
        let mut guard = ExecPolicyGuard::default_policy();
        guard.add_command_rule(PrefixRule {
            pattern: poem_execpolicy::PrefixPattern {
                first: "my-tool".into(),
                rest: vec![],
            },
            decision: ExecDecision::Allow,
            justification: Some("trusted tool".into()),
        });

        let eval = guard.check_command(&["my-tool".into(), "--help".into()]);
        assert_eq!(eval.decision, ExecDecision::Allow);
    }

    #[test]
    fn test_network_rules() {
        // strict_policy 只禁止特定命令，不自动拒绝所有网络。
        // 要测试网络禁止，需要显式添加网络拒绝规则。
        let mut guard = ExecPolicyGuard::strict();
        guard.add_network_rule(NetworkRule {
            host: "api.github.com".into(),
            protocol: NetworkProtocol::Https,
            decision: ExecDecision::Allow,
            justification: Some("GitHub API".into()),
        });

        let eval = guard.check_network("api.github.com", NetworkProtocol::Https);
        assert_eq!(eval.decision, ExecDecision::Allow);

        // 未匹配的网络请求返回 Prompt（evaluate_network 真实默认行为）
        let eval = guard.check_network("evil.com", NetworkProtocol::Https);
        assert_eq!(eval.decision, ExecDecision::Prompt);
    }

    #[test]
    fn prefix_allow_does_not_auto_allow_compound_command() {
        let mut guard = ExecPolicyGuard::default_policy();
        guard
            .add_allowed_command_prefix(vec!["git".into(), "status".into()], None)
            .unwrap();
        let evaluation = guard
            .check_tool_command_line("Bash", "git status && rm -rf .")
            .unwrap();
        assert_eq!(evaluation.decision, ExecDecision::Prompt);
    }

    #[test]
    fn incomplete_command_escape_requires_review_instead_of_failing_backend() {
        let mut guard = ExecPolicyGuard::default_policy();
        let evaluation = guard
            .check_tool_command_line("Bash", "cd D:\\workspace\\")
            .expect("malformed command should become a prompt evaluation");
        assert_eq!(evaluation.decision, ExecDecision::Prompt);
        assert!(evaluation.explanation.contains("incomplete escape"));
    }

    #[test]
    fn bash_scoped_rule_does_not_match_powershell_call() {
        let mut guard = ExecPolicyGuard::default_policy();
        guard
            .add_allowed_command_prefix(vec!["Bash".into(), "git".into(), "diff".into()], None)
            .unwrap();
        // Bash scoped rule is honored for Bash.
        let bash = guard.check_tool_command("Bash", &["git".into(), "diff".into()]);
        assert_eq!(bash.decision, ExecDecision::Allow);
        // A PowerShell call whose argv spells the Bash scope must not inherit it.
        let powershell =
            guard.check_tool_command("PowerShell", &["Bash".into(), "git".into(), "diff".into()]);
        assert_ne!(powershell.decision, ExecDecision::Allow);
        assert_eq!(powershell.decision, ExecDecision::Prompt);
    }

    #[test]
    fn explicit_tool_wildcard_can_decide_complete_compound_command() {
        let mut guard = ExecPolicyGuard::default_policy();
        guard
            .add_forbidden_tool_wildcard_rule(
                "PowerShell",
                "Get-ChildItem*; Remove-Item*",
                Some("managed compound deny".into()),
            )
            .unwrap();
        let evaluation = guard
            .check_tool_command_line("PowerShell", "Get-ChildItem .; Remove-Item unsafe.txt")
            .unwrap();
        assert_eq!(evaluation.decision, ExecDecision::Forbidden);
    }
}
