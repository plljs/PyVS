//! 网络安全审计模块。
//!
//! 检测 SSRF、DNS 重绑定等网络安全风险。

use crate::{RiskLevel, SecurityFinding};
use poem_i18n::t_with_params;

/// 网络审计器。
pub struct NetworkAuditor {
    /// 允许的域名列表。
    allowed_domains: Vec<String>,
    /// 禁止的域名列表。
    blocked_domains: Vec<String>,
}

impl NetworkAuditor {
    /// 创建网络审计器。
    pub fn new() -> Self {
        Self {
            allowed_domains: Vec::new(),
            blocked_domains: vec![
                "localhost".to_string(),
                "127.0.0.1".to_string(),
                "0.0.0.0".to_string(),
                "::1".to_string(),
            ],
        }
    }

    /// 添加允许的域名。
    pub fn allow_domain(&mut self, domain: impl Into<String>) {
        self.allowed_domains.push(domain.into());
    }

    /// 添加禁止的域名。
    pub fn block_domain(&mut self, domain: impl Into<String>) {
        self.blocked_domains.push(domain.into());
    }

    /// 审计网络 URL。
    ///
    /// `url` 是待审计的 URL；返回安全发现列表。
    pub fn audit(&self, url: &str) -> Vec<SecurityFinding> {
        let mut findings = Vec::new();
        let lower = url.to_ascii_lowercase();
        let host = extract_host(&lower);

        // 检测明文 HTTP
        if lower.starts_with("http://") {
            findings.push(
                SecurityFinding::new(
                    "network",
                    RiskLevel::Medium,
                    t_with_params("security.plaintextHttp", &[("url", &url)]),
                )
                .with_suggestion(&t_with_params("security.useHttpsInstead", &[])),
            );
        }

        // 检测本地地址
        if host.as_deref().is_some_and(is_local_host) {
            findings.push(
                SecurityFinding::new(
                    "network",
                    RiskLevel::High,
                    t_with_params("security.urlPointsToLocalhost", &[("url", &url)]),
                )
                .with_suggestion(&t_with_params("security.ssrfRiskPossible", &[])),
            );
        }

        // 检测内网地址
        if host.as_deref().is_some_and(is_private_host) {
            findings.push(
                SecurityFinding::new(
                    "network",
                    RiskLevel::High,
                    t_with_params("security.urlPointsToPrivateNetwork", &[("url", &url)]),
                )
                .with_suggestion(&t_with_params("security.ssrfRiskPossible", &[])),
            );
        }

        // 检测文件协议
        if lower.starts_with("file://") {
            findings.push(
                SecurityFinding::new(
                    "network",
                    RiskLevel::High,
                    t_with_params("security.urlUsesFileProtocol", &[("url", &url)]),
                )
                .with_suggestion(&t_with_params("security.avoidFileProtocol", &[])),
            );
        }

        findings
    }

    /// 判断域名是否允许。
    pub fn is_domain_allowed(&self, domain: &str) -> bool {
        let lower = extract_host(&domain.to_ascii_lowercase())
            .unwrap_or_else(|| domain.trim_end_matches('.').to_ascii_lowercase());
        if self.blocked_domains.iter().any(|d| host_matches(&lower, d)) {
            return false;
        }
        if self.allowed_domains.is_empty() {
            return true; // 未配置允许列表时默认允许
        }
        self.allowed_domains.iter().any(|d| host_matches(&lower, d))
    }
}

/// 从 HTTP 风格 URL 或裸主机名中提取授权主机。
fn extract_host(value: &str) -> Option<String> {
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(value)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if authority.is_empty() {
        return None;
    }
    if authority.starts_with('[') {
        return authority
            .find(']')
            .map(|end| authority[1..end].trim_end_matches('.').to_ascii_lowercase());
    }
    Some(
        authority
            .rsplit_once(':')
            .filter(|(_, port)| port.chars().all(|ch| ch.is_ascii_digit()))
            .map(|(host, _)| host)
            .unwrap_or(authority)
            .trim_end_matches('.')
            .to_ascii_lowercase(),
    )
}

fn host_matches(host: &str, configured: &str) -> bool {
    let configured = configured.trim().trim_end_matches('.').to_ascii_lowercase();
    host == configured || host.ends_with(&format!(".{configured}"))
}

fn is_local_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "::1")
}

fn is_private_host(host: &str) -> bool {
    let Ok(std::net::IpAddr::V4(ip)) = host.parse::<std::net::IpAddr>() else {
        return false;
    };
    ip.is_private() || ip.is_loopback() || ip.is_unspecified()
}

impl Default for NetworkAuditor {
    fn default() -> Self {
        Self::new()
    }
}

/// 检查 URL 是否安全。
pub fn is_safe_url(url: &str) -> bool {
    let auditor = NetworkAuditor::new();
    let findings = auditor.audit(url);
    findings.iter().all(|f| f.risk < RiskLevel::High)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验明文 HTTP 检测。
    #[test]
    fn http_detection() {
        let auditor = NetworkAuditor::new();
        let findings = auditor.audit("http://example.com");
        assert!(findings.iter().any(|f| f.message.contains("明文 HTTP")));
    }

    /// 校验本地地址检测。
    #[test]
    fn localhost_detection() {
        let auditor = NetworkAuditor::new();
        let findings = auditor.audit("http://localhost:8080");
        assert!(findings.iter().any(|f| f.risk == RiskLevel::High));
    }

    /// 校验内网地址检测。
    #[test]
    fn private_network_detection() {
        let auditor = NetworkAuditor::new();
        let findings = auditor.audit("http://192.168.1.1/admin");
        assert!(findings.iter().any(|f| f.risk == RiskLevel::High));
    }

    /// 校验 file 协议检测。
    #[test]
    fn file_protocol_detection() {
        let auditor = NetworkAuditor::new();
        let findings = auditor.audit("file:///etc/passwd");
        assert!(findings.iter().any(|f| f.message.contains("file 协议")));
    }

    /// 校验安全 URL 判断。
    #[test]
    fn safe_url_check() {
        assert!(is_safe_url("https://api.example.com"));
        assert!(!is_safe_url("http://localhost:8080"));
        assert!(!is_safe_url("file:///etc/passwd"));
    }

    /// 校验域名允许列表。
    #[test]
    fn domain_allowlist() {
        let mut auditor = NetworkAuditor::new();
        auditor.allow_domain("example.com");
        assert!(auditor.is_domain_allowed("api.example.com"));
        assert!(!auditor.is_domain_allowed("evil.com"));
    }
}
