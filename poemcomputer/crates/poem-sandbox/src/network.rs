//! 网络限制模块（从 poem-network-sandbox 合并）。
//!
//! 提供域名白名单/黑名单、代理配置和线程安全的
//! 沙箱执行网络守卫。
//!
//! ## 网络强制执行
//!
//! NetworkEnforcer 提供出站请求预检查和代理配置。代理环境变量本身不能阻止
//! 任意子进程直接建立套接字；进程级隔离由 SandboxManager 选择的 OS 后端执行。
//! 后端无法落实请求的网络/文件系统策略时，capability preflight 必须拒绝执行。

use crate::common::{NetworkPolicy, ProxyConfig};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 网络权限级别。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum NetworkPermission {
    /// 允许所有网络访问。
    AllowAll,
    /// 拒绝所有网络访问。
    DenyAll,
    /// 仅允许特定域名。
    AllowDomains(Vec<String>),
}

/// 从出站 I/O 边界处导入的托管执行策略决策。
/// `Prompt` 故意不被视为允许：传输实现不拥有交互式权限 UI，
/// 必须失败关闭而非静默继续。
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum ManagedNetworkDecision {
    Allow,
    Prompt,
    Forbidden,
}

/// 协议范围的托管网络规则。主机支持与沙箱域名规则
/// 相同的精确匹配和通配符形式（`*`、`*.example.com`）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagedNetworkRule {
    pub host: String,
    pub protocol: ManagedNetworkProtocol,
    pub decision: ManagedNetworkDecision,
    pub justification: Option<String>,
}

/// 托管网络规则理解的传输协议。
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ManagedNetworkProtocol {
    Http,
    Https,
    Socks5Tcp,
    Socks5Udp,
    All,
}

impl Default for NetworkPermission {
    fn default() -> Self {
        Self::AllowAll
    }
}

/// 用于控制沙箱网络访问的网络守卫。
///
/// 结合了全栈沙箱中的 `NetworkPolicy` 和
/// `poem-network-sandbox` 的域名过滤。
#[derive(Debug, Clone)]
pub struct NetworkGuard {
    /// 网络权限。
    permission: NetworkPermission,
    /// 网络策略（来自 SandboxPolicy）。
    policy: NetworkPolicy,
    /// 额外阻止的域名。
    blocked_domains: Vec<String>,
    /// 代理配置。
    proxy: Option<ProxyConfig>,
    /// 是否启用强制执行。
    enforce: bool,
    /// 从托管执行策略加载的规则。与沙箱白名单分开保存，
    /// 因为托管策略区分允许、询问和禁止以及协议。
    managed_rules: Vec<ManagedNetworkRule>,
    /// 仅测试用的传输固定装置需要实际的回环套接字。
    /// 这永远不会来自配置或环境，仅通过 CLI 的
    /// `cfg(test)` 构造函数分支启用。
    allow_loopback_for_tests: bool,
}

impl NetworkGuard {
    /// 创建新的网络守卫。
    pub fn new(permission: NetworkPermission) -> Self {
        Self {
            permission,
            policy: NetworkPolicy {
                level: crate::common::NetworkAccessLevel::Restricted,
                allowed_hosts: vec![],
                denied_hosts: vec![],
                proxy: None,
            },
            blocked_domains: Vec::new(),
            proxy: None,
            enforce: false,
            managed_rules: Vec::new(),
            allow_loopback_for_tests: false,
        }
    }

    /// 从启用强制执行的网络策略创建网络守卫。
    pub fn from_policy(policy: NetworkPolicy) -> Self {
        let permission = match policy.level {
            crate::common::NetworkAccessLevel::Full => NetworkPermission::AllowAll,
            crate::common::NetworkAccessLevel::Disabled => NetworkPermission::DenyAll,
            crate::common::NetworkAccessLevel::Restricted => {
                if policy.allowed_hosts.is_empty() {
                    NetworkPermission::DenyAll
                } else {
                    NetworkPermission::AllowDomains(policy.allowed_hosts.clone())
                }
            }
        };
        let proxy = policy.proxy.clone();
        Self {
            permission,
            policy,
            blocked_domains: Vec::new(),
            proxy,
            enforce: true, // 从策略创建时启用强制执行
            managed_rules: Vec::new(),
            allow_loopback_for_tests: false,
        }
    }

    /// 启用强制执行模式。
    pub fn with_enforcement(mut self, enforce: bool) -> Self {
        self.enforce = enforce;
        self
    }

    /// 附加来自托管执行策略的规则。
    ///
    /// 提供空向量保留普通沙箱行为。一旦至少存在一条托管规则，
    /// 未匹配的请求将被视为需要批准，并在此非交互边界处被拒绝。
    pub fn with_managed_network_rules(mut self, rules: Vec<ManagedNetworkRule>) -> Self {
        self.managed_rules = rules;
        self
    }

    /// 允许进程内传输固定装置的回环 URL。
    ///
    /// 故意没有配置或环境绑定。唯一的生产调用者不存在；
    /// `poem-cli` 在 `cfg(test)` 后面使用它，以便 HTTP/SSE 生命周期
    /// 测试可以使用真实的本地套接字，而不削弱生产 SSRF 保护。
    #[doc(hidden)]
    pub fn with_loopback_for_tests(mut self) -> Self {
        self.allow_loopback_for_tests = true;
        self
    }

    /// 阻止域名。
    pub fn block_domain(&mut self, domain: impl Into<String>) {
        self.blocked_domains.push(domain.into());
    }

    /// 设置代理配置。
    pub fn with_proxy(mut self, proxy: ProxyConfig) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// 检查域名是否被允许。
    pub fn check_domain(&self, domain: &str) -> Result<(), crate::SandboxError> {
        let lower = domain.to_ascii_lowercase();

        // 检查被阻止的域名
        if self
            .blocked_domains
            .iter()
            .any(|d| domain_matches(&lower, d))
        {
            return Err(crate::SandboxError::NetworkDenied(format!(
                "Domain {} is blocked",
                domain
            )));
        }

        // 检查策略拒绝的主机
        if self
            .policy
            .denied_hosts
            .iter()
            .any(|d| domain_matches(&lower, d))
        {
            return Err(crate::SandboxError::NetworkDenied(format!(
                "Domain {} is in deny list",
                domain
            )));
        }

        match &self.permission {
            NetworkPermission::DenyAll => Err(crate::SandboxError::NetworkDenied(
                "Sandbox denies all network access".to_string(),
            )),
            NetworkPermission::AllowAll => Ok(()),
            NetworkPermission::AllowDomains(domains) => {
                if domains.iter().any(|d| domain_matches(&lower, d)) {
                    Ok(())
                } else {
                    Err(crate::SandboxError::NetworkDenied(format!(
                        "Domain {} is not in allow list",
                        domain
                    )))
                }
            }
        }
    }

    /// 检查 URL 是否被允许。
    pub fn check_url(&self, url: &str) -> Result<(), crate::SandboxError> {
        let normalized = if url.contains("://") {
            url.to_string()
        } else {
            format!("https://{url}")
        };
        let parsed = url::Url::parse(&normalized)
            .map_err(|error| crate::SandboxError::NetworkDenied(format!("Invalid URL: {error}")))?;
        match parsed.scheme() {
            "http" | "https" | "ws" | "wss" => {}
            scheme => {
                return Err(crate::SandboxError::NetworkDenied(format!(
                    "URL scheme {scheme} is not allowed"
                )));
            }
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| crate::SandboxError::NetworkDenied("URL has no host".to_string()))?;
        let address = match parsed.host() {
            Some(url::Host::Ipv4(address)) => Some(IpAddr::V4(address)),
            Some(url::Host::Ipv6(address)) => Some(IpAddr::V6(address)),
            _ => None,
        };
        if let Some(address) = address {
            if is_restricted_ip(address)
                && !(self.allow_loopback_for_tests && address.is_loopback())
            {
                return Err(crate::SandboxError::NetworkDenied(format!(
                    "IP address {address} is not allowed"
                )));
            }
        } else if is_restricted_hostname(host)
            && !(self.allow_loopback_for_tests && host.eq_ignore_ascii_case("localhost"))
        {
            return Err(crate::SandboxError::NetworkDenied(format!(
                "Host {host} is not allowed"
            )));
        }
        self.check_domain(host)?;
        self.check_managed_rules(host, protocol_for_scheme(parsed.scheme()))
    }

    /// Validate the actual connection address without applying hostname patterns
    /// to the IP literal. Callers must connect to this same resolved address.
    pub fn check_resolved_ip(&self, address: IpAddr) -> Result<(), crate::SandboxError> {
        if is_restricted_ip(address) && !(self.allow_loopback_for_tests && address.is_loopback()) {
            return Err(crate::SandboxError::NetworkDenied(format!(
                "Resolved IP address {address} is not allowed"
            )));
        }
        Ok(())
    }

    /// 检查域名是否被允许（布尔值）。
    pub fn is_domain_allowed(&self, domain: &str) -> bool {
        self.check_domain(domain).is_ok()
    }

    /// 获取 URL 的代理地址。
    pub fn proxy_for(&self, url: &str) -> Option<String> {
        self.proxy.as_ref()?.proxy_for(url)
    }

    /// 检查域名是否应绕过代理。
    pub fn should_bypass_proxy(&self, domain: &str) -> bool {
        self.proxy
            .as_ref()
            .map(|p| p.should_bypass(domain))
            .unwrap_or(false)
    }

    /// 获取强制执行的代理环境变量。
    pub fn proxy_env_vars(&self) -> std::collections::HashMap<String, String> {
        self.proxy
            .as_ref()
            .map(|p| p.to_env_vars())
            .unwrap_or_default()
    }

    /// 获取强制执行环境变量。
    ///
    /// 这些变量告诉子进程使用网络强制执行。
    pub fn enforcement_env_vars(&self) -> std::collections::HashMap<String, String> {
        let mut vars = self.proxy_env_vars();

        // 添加强制执行标记
        if self.enforce {
            vars.insert("POEM_SANDBOX_NETWORK_ENFORCED".to_string(), "1".to_string());
        }

        // 将允许的主机添加为环境变量（用于子进程）
        if let NetworkPermission::AllowDomains(domains) = &self.permission {
            vars.insert(
                "POEM_SANDBOX_ALLOWED_DOMAINS".to_string(),
                domains.join(","),
            );
        }

        vars
    }

    /// 渲染调试状态。
    pub fn render_status(&self) -> String {
        format!(
            "NetworkGuard: permission={:?}, blocked={}, managed_rules={}, proxy={}, enforce={}",
            self.permission,
            self.blocked_domains.len(),
            self.managed_rules.len(),
            self.proxy.is_some(),
            self.enforce
        )
    }

    /// 强制执行是否已启用。
    pub fn is_enforcement_enabled(&self) -> bool {
        self.enforce
    }

    fn check_managed_rules(
        &self,
        host: &str,
        protocol: ManagedNetworkProtocol,
    ) -> Result<(), crate::SandboxError> {
        if self.managed_rules.is_empty() {
            return Ok(());
        }
        let matches = self
            .managed_rules
            .iter()
            .filter(|rule| {
                domain_matches(host, &rule.host)
                    && (rule.protocol == ManagedNetworkProtocol::All || rule.protocol == protocol)
            })
            .collect::<Vec<_>>();
        let decision = matches
            .iter()
            .map(|rule| rule.decision)
            .max()
            .unwrap_or(ManagedNetworkDecision::Prompt);
        match decision {
            ManagedNetworkDecision::Allow => Ok(()),
            ManagedNetworkDecision::Prompt => Err(crate::SandboxError::NetworkDenied(format!(
                "Managed execution policy requires approval for {host}; outbound transports cannot auto-approve network access"
            ))),
            ManagedNetworkDecision::Forbidden => Err(crate::SandboxError::NetworkDenied(format!(
                "Managed execution policy forbids network access to {host}"
            ))),
        }
    }
}

fn protocol_for_scheme(scheme: &str) -> ManagedNetworkProtocol {
    match scheme {
        "http" | "ws" => ManagedNetworkProtocol::Http,
        "https" | "wss" => ManagedNetworkProtocol::Https,
        // `check_url` 在此处之前已拒绝其他协议。
        _ => ManagedNetworkProtocol::All,
    }
}

/// 用于阻止未授权网络请求的网络执行器。
///
/// 提供实际阻止网络流量的执行层。
#[derive(Debug, Clone)]
pub struct NetworkEnforcer {
    guard: NetworkGuard,
}

impl NetworkEnforcer {
    /// 从守卫创建新的网络执行器。
    pub fn new(guard: NetworkGuard) -> Self {
        Self { guard }
    }

    /// 从网络策略创建。
    pub fn from_policy(policy: NetworkPolicy) -> Self {
        Self::new(NetworkGuard::from_policy(policy))
    }

    /// 在请求前检查并可能阻止 URL。
    ///
    /// 如果 URL 被允许则返回 Ok(())，如果应被阻止则返回 Err。
    pub fn check_url(&self, url: &str) -> Result<(), crate::SandboxError> {
        self.guard.check_url(url)
    }

    /// 在请求前检查并可能阻止域名。
    pub fn check_domain(&self, domain: &str) -> Result<(), crate::SandboxError> {
        self.guard.check_domain(domain)
    }

    /// 获取子进程网络控制的环境变量。
    pub fn env_vars_for_subprocess(&self) -> std::collections::HashMap<String, String> {
        self.guard.enforcement_env_vars()
    }

    /// 获取底层守卫。
    pub fn guard(&self) -> &NetworkGuard {
        &self.guard
    }
}

/// 用于异步访问的线程安全网络守卫。
#[derive(Debug, Clone)]
pub struct SharedNetworkGuard {
    inner: Arc<RwLock<NetworkGuard>>,
}

impl SharedNetworkGuard {
    /// 创建新的共享网络守卫。
    pub fn new(permission: NetworkPermission) -> Self {
        Self {
            inner: Arc::new(RwLock::new(NetworkGuard::new(permission))),
        }
    }

    /// 从网络策略创建。
    pub fn from_policy(policy: NetworkPolicy) -> Self {
        Self {
            inner: Arc::new(RwLock::new(NetworkGuard::from_policy(policy))),
        }
    }

    /// 检查域名是否被允许。
    pub async fn check_domain(&self, domain: &str) -> Result<(), crate::SandboxError> {
        self.inner.read().await.check_domain(domain)
    }

    /// 检查 URL 是否被允许。
    pub async fn check_url(&self, url: &str) -> Result<(), crate::SandboxError> {
        self.inner.read().await.check_url(url)
    }

    /// 检查域名是否被允许（布尔值）。
    pub async fn is_domain_allowed(&self, domain: &str) -> bool {
        self.inner.read().await.is_domain_allowed(domain)
    }

    /// 阻止域名。
    pub async fn block_domain(&self, domain: impl Into<String>) {
        self.inner.write().await.block_domain(domain);
    }

    /// 获取 URL 的代理地址。
    pub async fn proxy_for(&self, url: &str) -> Option<String> {
        self.inner.read().await.proxy_for(url)
    }

    /// 获取代理环境变量。
    pub async fn proxy_env_vars(&self) -> std::collections::HashMap<String, String> {
        self.inner.read().await.proxy_env_vars()
    }
}

/// 检查域名是否匹配支持通配符的模式。
///
/// 支持：
/// - 精确匹配：`example.com`
/// - 通配符：`*` 匹配所有
/// - 子域通配符：`*.example.com` 匹配 `api.example.com`
/// - 隐式子域：`example.com` 匹配 `www.example.com`
pub fn domain_matches(domain: &str, pattern: &str) -> bool {
    let domain = normalize_domain_pattern(domain);
    let pattern = normalize_domain_pattern(pattern);
    if domain.is_empty() || pattern.is_empty() {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return domain != suffix && domain.ends_with(&format!(".{suffix}"));
    }
    domain == pattern || domain.ends_with(&format!(".{pattern}"))
}

fn normalize_domain_pattern(value: &str) -> String {
    value.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn is_restricted_hostname(host: &str) -> bool {
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "localhost" | "metadata.google.internal" | "instance-data.ec2.internal"
    ) || normalized.ends_with(".localhost")
}

fn is_restricted_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 240
                || (ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
                || (ip.octets()[0] == 198 && matches!(ip.octets()[1], 18 | 19))
                || ip.octets() == [169, 254, 169, 254]
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_multicast()
                || (ip.segments()[0] & 0xffc0) == 0xfec0
                || ip.is_unicast_link_local()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|ip| is_restricted_ip(IpAddr::V4(ip)))
        }
    }
}

pub fn extract_domain(url: &str) -> Result<String, String> {
    // 如果未提供协议，假设为 https
    let url = if !url.contains("://") {
        format!("https://{}", url)
    } else {
        url.to_string()
    };

    let parsed = url::Url::parse(&url).map_err(|e| format!("Cannot parse URL: {}", e))?;

    parsed
        .host_str()
        .map(|h| h.to_string())
        .ok_or_else(|| "No host in URL".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_policy_rejects_local_and_private_targets() {
        let guard = NetworkGuard::new(NetworkPermission::AllowAll);
        assert!(
            guard
                .check_resolved_ip("127.0.0.1".parse().unwrap())
                .is_err()
        );
        assert!(
            guard
                .check_resolved_ip("10.0.0.1".parse().unwrap())
                .is_err()
        );
        assert!(
            guard
                .check_resolved_ip("::ffff:127.0.0.1".parse().unwrap())
                .is_err()
        );
        assert!(guard.check_resolved_ip("8.8.8.8".parse().unwrap()).is_ok());
        assert!(guard.check_url("http://127.0.0.1:8080").is_err());
        assert!(
            guard
                .check_url("http://169.254.169.254/latest/meta-data")
                .is_err()
        );
        assert!(guard.check_url("http://localhost:8080").is_err());
        for target in [
            "http://[::1]:8080",
            "http://[fc00::1]",
            "http://[fe80::1]",
            "http://[::ffff:127.0.0.1]",
        ] {
            assert!(guard.check_url(target).is_err(), "{target}");
        }

        assert!(guard.check_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn domain_matching_normalizes_case_and_trailing_dot() {
        assert!(domain_matches("API.Example.COM.", "example.com"));
        assert!(domain_matches("api.example.com", "EXAMPLE.COM."));
        assert!(!domain_matches("example.com", "*.example.com"));
    }

    #[test]
    fn domain_matching_requires_label_boundary() {
        assert!(!domain_matches("evil-example.com", "example.com"));
        assert!(!domain_matches("api.example.com.evil", "example.com"));
        assert!(!domain_matches("example.com", "*.example.com"));
    }

    #[test]
    fn domain_matching_rejects_empty_patterns() {
        assert!(!domain_matches("example.com", ""));
        assert!(!domain_matches("", "*"));
    }

    #[test]
    fn test_domain_matches_wildcard() {
        assert!(domain_matches("sub.example.com", "*"));
        assert!(domain_matches("sub.example.com", "*.example.com"));
        assert!(!domain_matches("evil.com", "*.example.com"));
    }

    #[test]
    fn test_domain_matches_subdomain() {
        assert!(domain_matches("www.example.com", "example.com"));
        assert!(domain_matches("api.example.com", "example.com"));
    }

    #[test]
    fn test_guard_allow_all() {
        let guard = NetworkGuard::new(NetworkPermission::AllowAll);
        assert!(guard.is_domain_allowed("example.com"));
        assert!(guard.is_domain_allowed("evil.com"));
    }

    #[test]
    fn managed_rules_enforce_protocol_and_fail_closed_for_prompt() {
        let guard =
            NetworkGuard::new(NetworkPermission::AllowAll).with_managed_network_rules(vec![
                ManagedNetworkRule {
                    host: "api.example.com".to_string(),
                    protocol: ManagedNetworkProtocol::Https,
                    decision: ManagedNetworkDecision::Allow,
                    justification: None,
                },
                ManagedNetworkRule {
                    host: "blocked.example.com".to_string(),
                    protocol: ManagedNetworkProtocol::All,
                    decision: ManagedNetworkDecision::Forbidden,
                    justification: None,
                },
            ]);

        assert!(guard.check_url("https://api.example.com/v1").is_ok());
        assert!(guard.check_url("http://api.example.com/v1").is_err());
        assert!(guard.check_url("https://blocked.example.com/v1").is_err());
        assert!(guard.check_url("https://unmatched.example.com/v1").is_err());
    }

    #[test]
    fn managed_forbid_wins_over_matching_allow() {
        let guard =
            NetworkGuard::new(NetworkPermission::AllowAll).with_managed_network_rules(vec![
                ManagedNetworkRule {
                    host: "api.example.com".to_string(),
                    protocol: ManagedNetworkProtocol::Https,
                    decision: ManagedNetworkDecision::Allow,
                    justification: None,
                },
                ManagedNetworkRule {
                    host: "*.example.com".to_string(),
                    protocol: ManagedNetworkProtocol::All,
                    decision: ManagedNetworkDecision::Forbidden,
                    justification: None,
                },
            ]);
        assert!(guard.check_url("https://api.example.com/v1").is_err());
    }

    #[test]
    fn test_guard_deny_all() {
        let guard = NetworkGuard::new(NetworkPermission::DenyAll);
        assert!(!guard.is_domain_allowed("example.com"));
    }

    #[test]
    fn test_guard_allow_domains() {
        let guard = NetworkGuard::new(NetworkPermission::AllowDomains(vec![
            "example.com".to_string(),
            "*.test.com".to_string(),
        ]));
        assert!(guard.is_domain_allowed("example.com"));
        assert!(guard.is_domain_allowed("sub.test.com"));
        assert!(!guard.is_domain_allowed("evil.com"));
    }

    #[test]
    fn test_guard_blocked_domain() {
        let mut guard = NetworkGuard::new(NetworkPermission::AllowAll);
        guard.block_domain("evil.com");
        assert!(!guard.is_domain_allowed("evil.com"));
        assert!(guard.is_domain_allowed("example.com"));
    }

    #[test]
    fn test_extract_domain() {
        assert_eq!(
            extract_domain("https://example.com/path").unwrap(),
            "example.com"
        );
        assert_eq!(extract_domain("example.com").unwrap(), "example.com");
        assert!(extract_domain("").is_err());
    }

    #[test]
    fn test_proxy_config() {
        let proxy = ProxyConfig::new()
            .with_http("http://proxy:8080")
            .with_https("http://proxy:8443")
            .no_proxy("localhost");

        assert_eq!(
            proxy.proxy_for("http://example.com"),
            Some("http://proxy:8080".to_string())
        );
        assert_eq!(
            proxy.proxy_for("https://example.com"),
            Some("http://proxy:8443".to_string())
        );
        assert!(proxy.should_bypass("localhost"));
        assert!(!proxy.should_bypass("example.com"));
    }

    #[tokio::test]
    async fn test_shared_guard() {
        let guard = SharedNetworkGuard::new(NetworkPermission::AllowDomains(vec![
            "example.com".to_string(),
        ]));

        assert!(guard.is_domain_allowed("example.com").await);
        assert!(!guard.is_domain_allowed("evil.com").await);

        guard.block_domain("blocked.com").await;
        assert!(!guard.is_domain_allowed("blocked.com").await);
    }
}
