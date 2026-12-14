//! 供 TUI 和 GUI 适配器使用的共享沙盒权限辅助工具。

use poem_config::PermissionsConfig;

/// 共享 WebFetch 沙盒网络策略产生的决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxNetworkDecision {
    /// 请求被持久化配置拒绝。
    DenyPersisted,
    /// 请求命中持久化权限配置中的 ask 规则，必须交由 UI 询问。
    AskPersisted,
    /// 请求被持久化权限配置允许。
    AllowPersisted,
    /// 请求被标准沙盒网络配置允许。
    AllowConfigured,
    /// 没有持久化规则适用；UI/运行时解析器必须询问用户。
    Prompt,
}

/// 共享策略要求显式 WebFetch 沙盒决策后，由 UI 适配器提供的面向用户的决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxPromptDecision {
    AllowOnce,
    AllowAlways,
    Deny,
}

/// 最终网络沙盒决策，供 UI 适配器构建协议响应而无需重复策略优先级判断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SandboxNetworkResolution {
    pub allow: bool,
    pub persist_to_settings: bool,
    pub prompted: bool,
}

impl SandboxNetworkResolution {
    pub const fn allow_once() -> Self {
        Self {
            allow: true,
            persist_to_settings: false,
            prompted: true,
        }
    }

    pub const fn allow_always() -> Self {
        Self {
            allow: true,
            persist_to_settings: true,
            prompted: true,
        }
    }

    pub const fn deny_prompted() -> Self {
        Self {
            allow: false,
            persist_to_settings: false,
            prompted: true,
        }
    }

    const fn deny_persisted() -> Self {
        Self {
            allow: false,
            persist_to_settings: true,
            prompted: false,
        }
    }

    const fn allow_persisted() -> Self {
        Self {
            allow: true,
            persist_to_settings: true,
            prompted: false,
        }
    }

    const fn allow_configured() -> Self {
        Self {
            allow: true,
            persist_to_settings: false,
            prompted: false,
        }
    }
}

impl From<SandboxPromptDecision> for SandboxNetworkResolution {
    fn from(decision: SandboxPromptDecision) -> Self {
        match decision {
            SandboxPromptDecision::AllowOnce => Self::allow_once(),
            SandboxPromptDecision::AllowAlways => Self::allow_always(),
            SandboxPromptDecision::Deny => Self::deny_prompted(),
        }
    }
}

/// WebFetch 沙盒主机规则的标准化进程内视图。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxHostRules {
    pub allow_hosts: Vec<String>,
    pub deny_hosts: Vec<String>,
    pub ask_hosts: Vec<String>,
}

impl SandboxHostRules {
    pub fn from_permissions(permissions: &PermissionsConfig) -> Self {
        let mut rules = SandboxHostRules::default();
        for rule in &permissions.allow {
            if let Some(host) = webfetch_domain_from_permission_rule(rule) {
                push_host_rule(&mut rules.allow_hosts, host);
            }
        }
        for rule in &permissions.deny {
            if let Some(host) = webfetch_domain_from_permission_rule(rule) {
                push_host_rule(&mut rules.deny_hosts, host);
            }
        }
        for rule in &permissions.ask {
            if let Some(host) = webfetch_domain_from_permission_rule(rule) {
                push_host_rule(&mut rules.ask_hosts, host);
            }
        }
        rules
    }

    pub fn host_is_allowed(&self, host: &str) -> bool {
        let host = normalize_sandbox_host(host);
        // Persisted WebFetch(domain:...) rules use the same matching semantics
        // as sandbox.network.allowedDomains, including wildcard suffixes such
        // as `*.example.com`.  Exact-string comparison caused allow-list
        // entries for subdomains to be silently ignored and prompted again.
        self.allow_hosts
            .iter()
            .any(|allowed| sandbox_domain_rule_matches_host(allowed, &host))
    }

    pub fn host_is_denied(&self, host: &str) -> bool {
        let host = normalize_sandbox_host(host);
        self.deny_hosts
            .iter()
            .any(|denied| sandbox_domain_rule_matches_host(denied, &host))
    }

    pub fn host_is_asked(&self, host: &str) -> bool {
        let host = normalize_sandbox_host(host);
        self.ask_hosts
            .iter()
            .any(|asked| sandbox_domain_rule_matches_host(asked, &host))
    }
}

/// 从 TUI/CLI 配置派生的共享 WebFetch 沙盒策略。
///
/// 权限规则具有权威性，deny 优先于 allow。标准沙盒网络允许列表在显式权限规则之后
/// 作为允许来源处理，而所有其他主机仍通过 UI 解析器流转。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxNetworkPolicy {
    host_rules: SandboxHostRules,
    allowed_domains: Vec<String>,
}

impl SandboxNetworkPolicy {
    pub fn from_permissions_and_sandbox(
        permissions: &PermissionsConfig,
        sandbox: Option<&serde_json::Value>,
    ) -> Self {
        let mut policy = Self {
            host_rules: SandboxHostRules::from_permissions(permissions),
            allowed_domains: Vec::new(),
        };
        if let Some(domains) = sandbox_allowed_domains(sandbox) {
            for domain in domains {
                push_host_rule(&mut policy.allowed_domains, domain);
            }
        }
        policy
    }

    pub fn from_host_rules_and_allowed_domains(
        allow_hosts: impl IntoIterator<Item = impl AsRef<str>>,
        deny_hosts: impl IntoIterator<Item = impl AsRef<str>>,
        allowed_domains: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        Self::from_host_rules_asks_and_allowed_domains(
            allow_hosts,
            deny_hosts,
            std::iter::empty::<&str>(),
            allowed_domains,
        )
    }

    pub fn from_host_rules_asks_and_allowed_domains(
        allow_hosts: impl IntoIterator<Item = impl AsRef<str>>,
        deny_hosts: impl IntoIterator<Item = impl AsRef<str>>,
        ask_hosts: impl IntoIterator<Item = impl AsRef<str>>,
        allowed_domains: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        let mut policy = Self::default();
        for host in allow_hosts {
            push_host_rule(&mut policy.host_rules.allow_hosts, host.as_ref());
        }
        for host in deny_hosts {
            push_host_rule(&mut policy.host_rules.deny_hosts, host.as_ref());
        }
        for host in ask_hosts {
            push_host_rule(&mut policy.host_rules.ask_hosts, host.as_ref());
        }
        for domain in allowed_domains {
            push_host_rule(&mut policy.allowed_domains, domain.as_ref());
        }
        policy
    }

    pub fn decide(&self, host: &str) -> SandboxNetworkDecision {
        if self.host_rules.host_is_denied(host) {
            return SandboxNetworkDecision::DenyPersisted;
        }
        if self.host_rules.host_is_asked(host) {
            return SandboxNetworkDecision::AskPersisted;
        }
        if self.host_rules.host_is_allowed(host) {
            return SandboxNetworkDecision::AllowPersisted;
        }
        if self.host_is_in_allowed_domains(host) {
            return SandboxNetworkDecision::AllowConfigured;
        }
        SandboxNetworkDecision::Prompt
    }

    pub fn host_is_in_allowed_domains(&self, host: &str) -> bool {
        let host = normalize_sandbox_host(host);
        self.allowed_domains
            .iter()
            .any(|allowed| sandbox_domain_rule_matches_host(allowed, &host))
    }

    pub fn host_rules(&self) -> &SandboxHostRules {
        &self.host_rules
    }

    pub fn allowed_domains(&self) -> &[String] {
        &self.allowed_domains
    }
}

/// 通过共享策略解析 WebFetch 沙盒主机。`None` 表示策略要求 UI 适配器询问用户；
/// 在这种情况下，适配器应排队或提示，而不是伪造 allow/deny 结果。
pub fn resolve_sandbox_network_permission(
    policy: &SandboxNetworkPolicy,
    host: &str,
    prompt_decision: Option<SandboxPromptDecision>,
) -> Option<SandboxNetworkResolution> {
    match policy.decide(host) {
        SandboxNetworkDecision::DenyPersisted => Some(SandboxNetworkResolution::deny_persisted()),
        SandboxNetworkDecision::AskPersisted => prompt_decision.map(Into::into),
        SandboxNetworkDecision::AllowPersisted => Some(SandboxNetworkResolution::allow_persisted()),
        SandboxNetworkDecision::AllowConfigured => {
            Some(SandboxNetworkResolution::allow_configured())
        }
        SandboxNetworkDecision::Prompt => prompt_decision.map(Into::into),
    }
}

/// 构建标准 TS 兼容的 WebFetch 域名权限规则文本。
pub fn sandbox_webfetch_rule(host: &str) -> String {
    format!("WebFetch(domain:{host})")
}

/// 从标准权限规则中提取 WebFetch 沙盒域名。
pub fn webfetch_domain_from_permission_rule(rule: &str) -> Option<&str> {
    let content = rule.strip_prefix("WebFetch(")?.strip_suffix(')')?;
    let host = content.strip_prefix("domain:")?.trim();
    if host.is_empty() { None } else { Some(host) }
}

/// 标准化沙盒主机名称以进行当前进程匹配。
pub fn normalize_sandbox_host(host: &str) -> String {
    host.trim().to_ascii_lowercase()
}

fn push_host_rule(values: &mut Vec<String>, host: &str) {
    let host = normalize_sandbox_host(host);
    if !values.iter().any(|item| item == &host) {
        values.push(host);
    }
}

fn sandbox_allowed_domains(sandbox: Option<&serde_json::Value>) -> Option<Vec<&str>> {
    let domains = sandbox?.get("network")?.get("allowedDomains")?.as_array()?;
    Some(domains.iter().filter_map(|value| value.as_str()).collect())
}

pub fn sandbox_domain_rule_matches_host(rule: &str, host: &str) -> bool {
    if rule == "*" {
        return true;
    }
    if let Some(suffix) = rule.strip_prefix("*.") {
        return host == suffix || host.ends_with(&format!(".{suffix}"));
    }
    host == rule
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_webfetch_domain_rule() {
        assert_eq!(
            webfetch_domain_from_permission_rule("WebFetch(domain:Example.COM)"),
            Some("Example.COM")
        );
        assert_eq!(webfetch_domain_from_permission_rule("WebFetch()"), None);
        assert_eq!(webfetch_domain_from_permission_rule("Bash(ls)"), None);
    }

    #[test]
    fn host_rules_normalize_and_prefer_explicit_lists() {
        let permissions = PermissionsConfig {
            allow: vec![sandbox_webfetch_rule("Example.COM")],
            deny: vec![sandbox_webfetch_rule("blocked.example.com")],
            ask: Vec::new(),
            ..PermissionsConfig::default()
        };
        let rules = SandboxHostRules::from_permissions(&permissions);
        assert!(rules.host_is_allowed("example.com"));
        assert!(rules.host_is_denied("BLOCKED.EXAMPLE.COM"));
        assert!(!rules.host_is_allowed("other.example.com"));
    }

    #[test]
    fn persisted_webfetch_ask_precedes_allow_and_allowed_domains() {
        let permissions = PermissionsConfig {
            allow: vec![sandbox_webfetch_rule("example.com")],
            deny: Vec::new(),
            ask: vec![sandbox_webfetch_rule("example.com")],
            ..PermissionsConfig::default()
        };
        let sandbox = serde_json::json!({
            "network": { "allowedDomains": ["example.com"] }
        });
        let policy =
            SandboxNetworkPolicy::from_permissions_and_sandbox(&permissions, Some(&sandbox));
        assert_eq!(
            policy.decide("EXAMPLE.COM"),
            SandboxNetworkDecision::AskPersisted
        );
        let callback = resolve_sandbox_network_permission(
            &policy,
            "example.com",
            Some(SandboxPromptDecision::AllowOnce),
        )
        .unwrap();
        assert!(callback.allow);
        assert!(!callback.persist_to_settings);
        assert!(callback.prompted);
    }

    #[test]
    fn persisted_webfetch_rules_support_wildcard_subdomains() {
        let permissions = PermissionsConfig {
            allow: vec![sandbox_webfetch_rule("*.example.com")],
            deny: vec![sandbox_webfetch_rule("*.blocked.example.com")],
            ask: Vec::new(),
            ..PermissionsConfig::default()
        };
        let rules = SandboxHostRules::from_permissions(&permissions);
        assert!(rules.host_is_allowed("api.example.com"));
        assert!(rules.host_is_allowed("example.com"));
        assert!(rules.host_is_denied("x.blocked.example.com"));
        assert!(rules.host_is_denied("blocked.example.com"));
    }

    #[test]
    fn sandbox_network_policy_denies_before_allows() {
        let permissions = PermissionsConfig {
            allow: vec![sandbox_webfetch_rule("example.com")],
            deny: vec![sandbox_webfetch_rule("example.com")],
            ask: Vec::new(),
            ..PermissionsConfig::default()
        };
        let policy = SandboxNetworkPolicy::from_permissions_and_sandbox(&permissions, None);
        assert_eq!(
            policy.decide("EXAMPLE.com"),
            SandboxNetworkDecision::DenyPersisted
        );
    }

    #[test]
    fn sandbox_network_policy_distinguishes_persisted_and_configured_allows() {
        let permissions = PermissionsConfig {
            allow: vec![sandbox_webfetch_rule("example.com")],
            deny: Vec::new(),
            ask: Vec::new(),
            ..PermissionsConfig::default()
        };
        let sandbox = serde_json::json!({
            "network": {
                "allowedDomains": ["api.example.com", "*.trusted.example"]
            }
        });
        let policy =
            SandboxNetworkPolicy::from_permissions_and_sandbox(&permissions, Some(&sandbox));
        assert_eq!(
            policy.decide("example.com"),
            SandboxNetworkDecision::AllowPersisted
        );
        assert_eq!(
            policy.decide("API.EXAMPLE.COM"),
            SandboxNetworkDecision::AllowConfigured
        );
        assert_eq!(
            policy.decide("cdn.trusted.example"),
            SandboxNetworkDecision::AllowConfigured
        );
        assert_eq!(
            policy.decide("other.example.com"),
            SandboxNetworkDecision::Prompt
        );
    }

    #[test]
    fn sandbox_network_policy_allows_standard_allowed_domains() {
        let permissions = PermissionsConfig::default();
        let sandbox = serde_json::json!({
            "network": {
                "allowedDomains": ["api.example.com", "*.trusted.example"]
            }
        });
        let policy =
            SandboxNetworkPolicy::from_permissions_and_sandbox(&permissions, Some(&sandbox));
        assert_eq!(
            policy.decide("API.EXAMPLE.COM"),
            SandboxNetworkDecision::AllowConfigured
        );
        assert_eq!(
            policy.decide("cdn.trusted.example"),
            SandboxNetworkDecision::AllowConfigured
        );
        assert_eq!(
            policy.decide("other.example.com"),
            SandboxNetworkDecision::Prompt
        );
    }

    #[test]
    fn sandbox_network_policy_prompts_without_matching_config() {
        let permissions = PermissionsConfig::default();
        let policy = SandboxNetworkPolicy::from_permissions_and_sandbox(&permissions, None);
        assert_eq!(policy.decide("example.com"), SandboxNetworkDecision::Prompt);
    }

    #[test]
    fn sandbox_resolution_uses_policy_before_prompt_decision() {
        let permissions = PermissionsConfig {
            allow: vec![sandbox_webfetch_rule("allowed.example.com")],
            deny: vec![sandbox_webfetch_rule("blocked.example.com")],
            ask: Vec::new(),
            ..PermissionsConfig::default()
        };
        let sandbox = serde_json::json!({
            "network": {
                "allowedDomains": ["configured.example.com"]
            }
        });
        let policy =
            SandboxNetworkPolicy::from_permissions_and_sandbox(&permissions, Some(&sandbox));

        assert_eq!(
            resolve_sandbox_network_permission(
                &policy,
                "blocked.example.com",
                Some(SandboxPromptDecision::AllowAlways)
            ),
            Some(SandboxNetworkResolution {
                allow: false,
                persist_to_settings: true,
                prompted: false,
            })
        );
        assert_eq!(
            resolve_sandbox_network_permission(&policy, "allowed.example.com", None),
            Some(SandboxNetworkResolution {
                allow: true,
                persist_to_settings: true,
                prompted: false,
            })
        );
        assert_eq!(
            resolve_sandbox_network_permission(&policy, "configured.example.com", None),
            Some(SandboxNetworkResolution {
                allow: true,
                persist_to_settings: false,
                prompted: false,
            })
        );
    }

    #[test]
    fn sandbox_resolution_requires_prompt_when_policy_has_no_match() {
        let policy = SandboxNetworkPolicy::default();

        assert_eq!(
            resolve_sandbox_network_permission(&policy, "example.com", None),
            None
        );
        assert_eq!(
            resolve_sandbox_network_permission(
                &policy,
                "example.com",
                Some(SandboxPromptDecision::AllowOnce)
            ),
            Some(SandboxNetworkResolution::allow_once())
        );
        assert_eq!(
            resolve_sandbox_network_permission(
                &policy,
                "example.com",
                Some(SandboxPromptDecision::AllowAlways)
            ),
            Some(SandboxNetworkResolution::allow_always())
        );
        assert_eq!(
            resolve_sandbox_network_permission(
                &policy,
                "example.com",
                Some(SandboxPromptDecision::Deny)
            ),
            Some(SandboxNetworkResolution::deny_prompted())
        );
    }
}
