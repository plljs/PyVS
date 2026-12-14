//! 执行策略规则类型。
//!
//! 受 Codex execpolicy 的 `PrefixRule` / `NetworkRule` / `PatternToken` 启发，
//! 重新设计以与 PoemAI 现有的 `PermissionRule` 体系集成。

use crate::decision::{ExecDecision, NetworkProtocol, RuleMatch};
use serde::{Deserialize, Serialize};

// ── 模式匹配 ────────────────────────────────────────────────────────

/// 单个令牌模式 —— 固定字符串或备选列表。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PatternToken {
    Single(String),
    Alts(Vec<String>),
}

/// 规范化程序名：取最后一个 `/` 或 `\` 之后的文件名，转小写，并去掉
/// 末尾的 `.exe` / `.cmd` / `.bat` / `.com`。规则存储与查找必须使用同一规范化，
/// 才能让 `C:\Windows\System32\CMD.EXE` 与 `cmd` 规则匹配。
pub fn normalize_program(program: &str) -> String {
    let file_name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(stem) = file_name.strip_suffix(suffix) {
            if !stem.is_empty() {
                return stem.to_string();
            }
        }
    }
    file_name
}

/// 程序名里是否带目录部分（含 `/` 或 `\\`）。
pub fn has_path_component(program: &str) -> bool {
    program.contains(['/', '\\'])
}

/// 带目录的程序是否位于**系统目录**：这些目录里的程序由操作系统管理，普通用户/仓库无法在
/// 其中放置同名程序，所以 `C:\Windows\System32\cmd.exe`、`/usr/bin/git` 可以放心地与裸名
/// 规则 `cmd`、`git` 等同。判断**只看目录前缀**，不访问文件系统。
///
/// 目录前缀比较时统一分隔符并忽略大小写（Windows 路径不区分大小写；Unix 路径区分大小写，
/// 但这里放宽只会让 `/USR/BIN/git` 也被当成系统目录，而 `/USR/BIN` 在真实 Unix 上通常不存在，
/// 风险可以接受并且不会让攻击者借此放置程序）。
pub fn is_in_system_directory(program: &str) -> bool {
    let unified = program.replace('\\', "/").to_ascii_lowercase();
    // 不允许任何 `..` 段：`/usr/bin/../../tmp/evil/git` 规范化后不在系统目录里。
    if unified.split('/').any(|segment| segment == "..") {
        return false;
    }
    let directory = match unified.rsplit_once('/') {
        Some((directory, _)) => directory,
        None => return false,
    };
    const UNIX_SYSTEM_DIRECTORIES: &[&str] = &["/bin", "/usr/bin", "/sbin", "/usr/sbin"];
    if UNIX_SYSTEM_DIRECTORIES.contains(&directory) {
        return true;
    }
    // Windows：<盘符>:/windows/system32 及其 windowspowershell/v1.0 子目录。
    let bytes = directory.as_bytes();
    let rest = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &directory[2..]
    } else {
        return false;
    };
    matches!(
        rest,
        "/windows/system32" | "/windows/system32/windowspowershell/v1.0" | "/windows/syswow64"
    )
}

/// 命令侧的程序名能否被规则侧的程序名"代表"。
///
/// - 规则侧自己带路径（例如 `C:\Tools\git.exe`）：沿用既有的宽松规范化，两边按 basename 比较，
///   因为管理员**明确写了**自己信任的路径，这个方向没有被冒充的风险。
/// - 规则侧是裸名（`git`）：命令侧是裸名（由 PATH 解析，规则本来就是这个意思）或位于系统目录时
///   才匹配；**命令侧带有非系统目录的路径（`./git`、`/tmp/evil/git`）不匹配**——否则仓库里任何
///   可写目录放一个同名程序，就能借这条规则免确认执行。
pub fn program_identity_matches(rule_program: &str, command_program: &str) -> bool {
    if has_path_component(rule_program) {
        return true;
    }
    if !has_path_component(command_program) {
        return true;
    }
    is_in_system_directory(command_program)
}

impl PatternToken {
    pub fn matches(&self, token: &str) -> bool {
        match self {
            Self::Single(expected) => wildcard_match(expected, token, false),
            Self::Alts(alternatives) => alternatives
                .iter()
                .any(|alternative| wildcard_match(alternative, token, false)),
        }
    }
}

/// 多令牌前缀模式。第一个令牌始终是固定字符串（用作主查找键），
/// 后跟零个或多个模式令牌。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PrefixPattern {
    pub first: String,
    pub rest: Vec<PatternToken>,
}

impl PrefixPattern {
    /// 与 [`Self::matches_prefix`] 相同，但**不做**程序身份检查（`program_identity_matches`）。
    /// 只用于"限制性规则对带路径程序仍然适用"的场景，绝不能用来决定 `Allow`。
    pub(crate) fn matches_prefix_ignoring_identity(&self, cmd: &[String]) -> Option<Vec<String>> {
        let pattern_len = self.rest.len() + 1;
        if cmd.len() < pattern_len
            || !wildcard_match(
                &normalize_program(&self.first),
                &normalize_program(&cmd[0]),
                false,
            )
        {
            return None;
        }
        for (token, expected) in self.rest.iter().zip(cmd[1..pattern_len].iter()) {
            if !token.matches(expected) {
                return None;
            }
        }
        Some(cmd[..pattern_len].to_vec())
    }

    pub fn matches_prefix(&self, cmd: &[String]) -> Option<Vec<String>> {
        let pattern_len = self.rest.len() + 1;
        if cmd.len() < pattern_len
            || !wildcard_match(
                &normalize_program(&self.first),
                &normalize_program(&cmd[0]),
                false,
            )
            || !program_identity_matches(&self.first, &cmd[0])
        {
            return None;
        }
        for (token, expected) in self.rest.iter().zip(cmd[1..pattern_len].iter()) {
            if !token.matches(expected) {
                return None;
            }
        }
        Some(cmd[..pattern_len].to_vec())
    }
}

// ── 规则类型 ────────────────────────────────────────────────────────

/// 命令前缀规则 —— 与命令的前导令牌匹配。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrefixRule {
    pub pattern: PrefixPattern,
    pub decision: ExecDecision,
    pub justification: Option<String>,
}

impl PrefixRule {
    pub fn matches(&self, cmd: &[String]) -> Option<RuleMatch> {
        self.pattern
            .matches_prefix(cmd)
            .map(|matched_prefix| RuleMatch::PrefixRuleMatch {
                matched_prefix,
                decision: self.decision,
                justification: self.justification.clone(),
            })
    }
}

/// 网络访问规则 —— 与主机 + 协议匹配。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkRule {
    pub host: String,
    pub protocol: NetworkProtocol,
    pub decision: ExecDecision,
    pub justification: Option<String>,
}

impl NetworkRule {
    pub fn matches(&self, host: &str, protocol: NetworkProtocol) -> bool {
        let host_matches = host_pattern_matches(&self.host, host);
        let proto_matches = self.protocol == NetworkProtocol::All || self.protocol == protocol;
        host_matches && proto_matches
    }

    pub fn to_rule_match(&self) -> RuleMatch {
        RuleMatch::NetworkRuleMatch {
            host: self.host.clone(),
            protocol: self.protocol,
            decision: self.decision,
            justification: self.justification.clone(),
        }
    }
}

fn host_pattern_matches(pattern: &str, host: &str) -> bool {
    let pattern = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return host == suffix || host.ends_with(&format!(".{suffix}"));
    }
    wildcard_match(&pattern, &host, true)
}

fn wildcard_match(pattern: &str, value: &str, case_insensitive: bool) -> bool {
    let pattern = if case_insensitive {
        pattern.to_ascii_lowercase()
    } else {
        pattern.to_string()
    };
    let value = if case_insensitive {
        value.to_ascii_lowercase()
    } else {
        value.to_string()
    };
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let (mut pattern_index, mut value_index) = (0usize, 0usize);
    let (mut star_index, mut star_value_index) = (None, 0usize);
    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == b'?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
            star_index = Some(pattern_index);
            pattern_index += 1;
            star_value_index = value_index;
        } else if let Some(star) = star_index {
            pattern_index = star + 1;
            star_value_index += 1;
            value_index = star_value_index;
        } else {
            return false;
        }
    }
    while pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

/// 将 PoemAI `PermissionRule` 包装为 execpolicy 规则的组合规则。
///
/// 这是 poem-permission 与 poem-execpolicy 之间的**融合桥**。
#[cfg(feature = "permission-bridge")]
pub struct BridgedPermissionRule {
    inner: poem_permission::rule::PermissionRule,
    decision: ExecDecision,
    justification: Option<String>,
}

#[cfg(feature = "permission-bridge")]
impl BridgedPermissionRule {
    pub fn new(
        rule: poem_permission::rule::PermissionRule,
        decision: ExecDecision,
        justification: Option<String>,
    ) -> Self {
        Self {
            inner: rule,
            decision,
            justification,
        }
    }

    /// 将此桥接规则转换为 execpolicy 的 PrefixRule。
    ///
    /// PermissionRule 的操作名成为第一个令牌，
    /// 目标路径（若有）成为模式的其余部分。
    pub fn to_prefix_rule(&self) -> PrefixRule {
        let first = self.inner.operation.to_string();
        let rest = match &self.inner.target {
            poem_permission::rule::RuleTarget::Any => vec![],
            poem_permission::rule::RuleTarget::PathPrefix(target)
            | poem_permission::rule::RuleTarget::GlobPattern(target) => {
                vec![PatternToken::Single(target.clone())]
            }
            poem_permission::rule::RuleTarget::ToolContent {
                content_pattern, ..
            } => vec![PatternToken::Single(content_pattern.clone())],
        };
        PrefixRule {
            pattern: PrefixPattern { first, rest },
            decision: self.decision,
            justification: self.justification.clone(),
        }
    }
}

/// 桥接：将 poem-permission 的 `PermissionRule` 转换为 execpolicy 的 `PrefixRule`。
///
/// 这是 permission → execpolicy 桥接的关键函数。
#[cfg(feature = "permission-bridge")]
pub fn permission_rule_to_prefix_rule(rule: &poem_permission::rule::PermissionRule) -> PrefixRule {
    let first = rule.operation.to_string();
    let rest = match &rule.target {
        poem_permission::rule::RuleTarget::Any => vec![],
        poem_permission::rule::RuleTarget::PathPrefix(target)
        | poem_permission::rule::RuleTarget::GlobPattern(target) => {
            vec![PatternToken::Single(target.clone())]
        }
        poem_permission::rule::RuleTarget::ToolContent {
            content_pattern, ..
        } => vec![PatternToken::Single(content_pattern.clone())],
    };
    let decision = match rule.effect {
        poem_permission::decision::PermissionEffect::Allow => ExecDecision::Allow,
        poem_permission::decision::PermissionEffect::Ask => ExecDecision::Prompt,
        poem_permission::decision::PermissionEffect::Deny => ExecDecision::Forbidden,
    };
    PrefixRule {
        pattern: PrefixPattern { first, rest },
        decision,
        justification: (!rule.reason.trim().is_empty()).then(|| rule.reason.clone()),
    }
}

/// 桥接：将 poem-permission 的 `PermissionRule` 向量转换为 `ExecPolicy`。
///
/// 这使得从旧权限系统到新 execpolicy 引擎的迁移可以无缝进行。
#[cfg(feature = "permission-bridge")]
pub fn permission_rules_to_exec_policy(
    rules: &[poem_permission::rule::PermissionRule],
) -> crate::policy::ExecPolicy {
    let mut policy = crate::policy::ExecPolicy::empty();
    for rule in rules {
        let prefix_rule = permission_rule_to_prefix_rule(rule);
        policy.add_prefix_rule(prefix_rule);
    }
    policy
}

// ── 可序列化规则集 ──────────────────────────────────────────────────

/// 完整的执行策略规则集，可从 TOML/YAML 序列化。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExecPolicyRules {
    /// 命令前缀规则。
    #[serde(default)]
    pub command_rules: Vec<SerializableCommandRule>,
    /// 网络访问规则。
    #[serde(default)]
    pub network_rules: Vec<SerializableNetworkRule>,
}

/// 供配置文件使用的可序列化命令规则。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SerializableCommandRule {
    /// 命令前缀（例如 `["npm", "install"]` 或 `["git", "push"]`）。
    pub prefix: Vec<String>,
    /// 决策："allow"、"prompt"、"forbidden"。
    pub decision: String,
    /// 可选的理由说明。
    pub justification: Option<String>,
}

impl SerializableCommandRule {
    pub fn to_rule(&self) -> Result<PrefixRule, String> {
        let decision = ExecDecision::parse(&self.decision)?;
        if self.prefix.is_empty() {
            return Err("command rule prefix cannot be empty".to_string());
        }
        let first = self.prefix[0].clone();
        let rest = self.prefix[1..]
            .iter()
            .map(|t| PatternToken::Single(t.clone()))
            .collect();
        Ok(PrefixRule {
            pattern: PrefixPattern { first, rest },
            decision,
            justification: self.justification.clone(),
        })
    }
}

/// 供配置文件使用的可序列化网络规则。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SerializableNetworkRule {
    pub host: String,
    pub protocol: Option<String>,
    pub decision: String,
    pub justification: Option<String>,
}

impl SerializableNetworkRule {
    pub fn to_rule(&self) -> Result<NetworkRule, String> {
        let decision = ExecDecision::parse(&self.decision)?;
        let protocol = match &self.protocol {
            Some(p) => NetworkProtocol::parse(p)?,
            None => NetworkProtocol::All,
        };
        Ok(NetworkRule {
            host: self.host.clone(),
            protocol,
            decision,
            justification: self.justification.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_program_strips_path_case_and_executable_suffix() {
        assert_eq!(normalize_program("cmd"), "cmd");
        assert_eq!(normalize_program("CMD.EXE"), "cmd");
        assert_eq!(normalize_program("cmd.cmd"), "cmd");
        assert_eq!(normalize_program("cmd.bat"), "cmd");
        assert_eq!(normalize_program("cmd.com"), "cmd");
        assert_eq!(normalize_program(r"C:\Windows\System32\CMD.EXE"), "cmd");
        assert_eq!(normalize_program("/usr/bin/git"), "git");
        assert_eq!(normalize_program("git.exe.bak"), "git.exe.bak");
        assert_eq!(normalize_program(".exe"), ".exe");
    }

    #[test]
    fn windows_path_and_extension_variants_match_plain_rule() {
        let pattern = PrefixPattern {
            first: "cmd".into(),
            rest: vec![PatternToken::Single("/c".into())],
        };
        let full_path = vec![
            r"C:\Windows\System32\CMD.EXE".into(),
            "/c".into(),
            "dir".into(),
        ];
        assert!(pattern.matches_prefix(&full_path).is_some());
        assert!(
            pattern
                .matches_prefix(&["cmd.bat".into(), "/c".into()])
                .is_some()
        );
        assert!(
            pattern
                .matches_prefix(&["CMD".into(), "/c".into()])
                .is_some()
        );
        assert!(
            pattern
                .matches_prefix(&["cmd".into(), "/k".into()])
                .is_none()
        );
        assert!(
            pattern
                .matches_prefix(&["powershell.exe".into(), "/c".into()])
                .is_none()
        );
    }

    #[test]
    fn test_prefix_pattern_match() {
        let pat = PrefixPattern {
            first: "npm".into(),
            rest: vec![PatternToken::Single("install".into())],
        };
        let cmd = vec!["npm".into(), "install".into(), "lodash".into()];
        assert!(pat.matches_prefix(&cmd).is_some());

        let no_match = vec!["npm".into(), "run".into()];
        assert!(pat.matches_prefix(&no_match).is_none());
    }

    #[test]
    fn test_network_rule_match() {
        let rule = NetworkRule {
            host: "api.github.com".into(),
            protocol: NetworkProtocol::Https,
            decision: ExecDecision::Allow,
            justification: None,
        };
        assert!(rule.matches("api.github.com", NetworkProtocol::Https));
        assert!(!rule.matches("evil.com", NetworkProtocol::Https));
        assert!(!rule.matches("api.github.com", NetworkProtocol::Http));
    }

    #[test]
    fn wildcard_rules_match_arguments_executables_and_domain_boundaries() {
        let command = PrefixPattern {
            first: "python?".into(),
            rest: vec![
                PatternToken::Single("-m".into()),
                PatternToken::Alts(vec!["pytest*".into(), "unittest".into()]),
            ],
        };
        assert!(
            command
                .matches_prefix(&["python3".into(), "-m".into(), "pytest-xdist".into()])
                .is_some()
        );
        assert!(
            command
                .matches_prefix(&["python".into(), "-m".into(), "pytest".into()])
                .is_none()
        );

        let network = NetworkRule {
            host: "*.example.com".into(),
            protocol: NetworkProtocol::Https,
            decision: ExecDecision::Allow,
            justification: None,
        };
        assert!(network.matches("example.com", NetworkProtocol::Https));
        assert!(network.matches("API.EXAMPLE.COM.", NetworkProtocol::Https));
        assert!(!network.matches("evil-example.com", NetworkProtocol::Https));
        assert!(!network.matches("example.com.evil", NetworkProtocol::Https));
    }

    #[test]
    fn test_serializable_to_rule() {
        let ser = SerializableCommandRule {
            prefix: vec!["git".into(), "push".into()],
            decision: "forbidden".into(),
            justification: Some("no pushing".into()),
        };
        let rule = ser.to_rule().unwrap();
        assert_eq!(rule.decision, ExecDecision::Forbidden);
    }

    #[cfg(feature = "permission-bridge")]
    #[test]
    fn permission_bridge_converts_current_rule_target_shape() {
        let permission_rule = poem_permission::PermissionRule::new(
            "Bash",
            poem_permission::RuleTarget::Any,
            poem_permission::PermissionEffect::Deny,
            "managed shell deny",
        )
        .unwrap();
        let mut policy = permission_rules_to_exec_policy(&[permission_rule]);
        let evaluation = policy.evaluate_command(
            &["Bash".to_string(), "rm".to_string()],
            None,
            &crate::ExecPolicyOptions::default(),
        );

        assert_eq!(evaluation.decision, ExecDecision::Forbidden);
        assert!(evaluation.explanation.contains("managed shell deny"));
    }
}
