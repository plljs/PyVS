//! SSRF 防护。
//!
//! 对齐 TS `utils/hooks/ssrfGuard.ts`，提供 HTTP 钩子的 SSRF 防护。
//! 默认阻止向环回、内网、链路本地、唯一本地（ULA）和未指定地址发送请求，
//! 只有显式列入 allowlist 的主机才会放行。

use poem_i18n::t_with_params;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// SSRF 防护错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsrfError {
    /// 环回地址被阻止。
    LoopbackAddressBlocked(String),
    /// 内网地址被阻止。
    PrivateAddressBlocked(String),
    /// 链路本地地址被阻止。
    LinkLocalAddressBlocked(String),
    /// 未指定地址被阻止。
    UnspecifiedAddressBlocked(String),
    /// 共享地址空间被阻止。
    SharedAddressBlocked(String),
    /// 无效 URL。
    InvalidUrl(String),
}

impl std::fmt::Display for SsrfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            SsrfError::LoopbackAddressBlocked(addr) => {
                write!(f, "[{code}] SSRF blocked: loopback address {}", addr)
            }
            SsrfError::PrivateAddressBlocked(addr) => {
                write!(f, "[{code}] SSRF blocked: private address {}", addr)
            }
            SsrfError::LinkLocalAddressBlocked(addr) => {
                write!(f, "[{code}] SSRF blocked: link-local address {}", addr)
            }
            SsrfError::UnspecifiedAddressBlocked(addr) => {
                write!(f, "[{code}] SSRF blocked: unspecified address {}", addr)
            }
            SsrfError::SharedAddressBlocked(addr) => {
                write!(f, "[{code}] SSRF blocked: shared address {}", addr)
            }
            SsrfError::InvalidUrl(url) => write!(f, "[{code}] SSRF blocked: invalid URL {}", url),
        }
    }
}

impl SsrfError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-hooks SSRF guard 子范围 0xP0015001–0xP0015006。
    pub fn error_code(&self) -> &'static str {
        match self {
            SsrfError::PrivateAddressBlocked(_) => "0xP0015001",
            SsrfError::LinkLocalAddressBlocked(_) => "0xP0015002",
            SsrfError::UnspecifiedAddressBlocked(_) => "0xP0015003",
            SsrfError::SharedAddressBlocked(_) => "0xP0015004",
            SsrfError::InvalidUrl(_) => "0xP0015005",
            SsrfError::LoopbackAddressBlocked(_) => "0xP0015006",
        }
    }
}

impl std::error::Error for SsrfError {}

/// 检查 URL 是否安全。
///
/// 默认拒绝环回、内网、链路本地、唯一本地（fc00::/7）和未指定地址，以及
/// 100.64.0.0/10 共享地址空间。`allowlist` 中的主机（域名或 IP 字面量，大小写不敏感）
/// 显式放行，跳过检查。
pub fn check_url_safety(url: &str, allowlist: &[String]) -> Result<(), SsrfError> {
    check_http_target(url, allowlist).map(|_| ())
}

/// 校验 HTTP 钩子目标，并返回需要固定（pin）到 HTTP 客户端的已校验地址。
///
/// 返回 `Some((host, addrs))` 表示域名已经过 DNS 解析且所有地址都通过检查，
/// 调用方应把 `host` 固定解析到 `addrs`，避免二次解析时出现 DNS rebinding。
/// 返回 `None` 表示 IP 字面量已校验，或主机位于 allowlist 中、无需固定。
pub fn check_http_target(
    url: &str,
    allowlist: &[String],
) -> Result<Option<(String, Vec<SocketAddr>)>, SsrfError> {
    // 提取主机名
    let host = extract_host(url).ok_or_else(|| SsrfError::InvalidUrl(url.to_string()))?;

    if is_allowlisted(&host, allowlist) {
        return Ok(None);
    }

    // 尝试解析为 IP 地址
    if let Ok(ip) = host.parse::<IpAddr>() {
        check_ip_safety(ip)?;
        return Ok(None);
    }

    // 对于域名，通过 DNS 解析获取 IP 地址后逐一检查
    use std::net::ToSocketAddrs;
    let addr_str = format!("{}:80", host);
    let resolved: Vec<IpAddr> = match addr_str.to_socket_addrs() {
        Ok(addrs) => addrs.map(|addr| addr.ip()).collect(),
        Err(_) => {
            return Err(SsrfError::InvalidUrl(t_with_params(
                "hooks.dnsResolutionFailed",
                &[("host", host.as_str())],
            )));
        }
    };
    if resolved.is_empty() {
        return Err(SsrfError::InvalidUrl(host));
    }
    for ip in &resolved {
        check_ip_safety(*ip)?;
    }
    let pinned = resolved
        .into_iter()
        .map(|ip| SocketAddr::new(ip, 0))
        .collect();
    Ok(Some((host, pinned)))
}

fn is_allowlisted(host: &str, allowlist: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    allowlist.iter().any(|entry| {
        let entry = entry.trim().trim_end_matches('.').to_ascii_lowercase();
        !entry.is_empty() && entry == host
    })
}

/// 检查 IP 地址是否安全。
pub fn check_ip_safety(ip: IpAddr) -> Result<(), SsrfError> {
    match ip {
        IpAddr::V4(ipv4) => check_ipv4_safety(ipv4),
        IpAddr::V6(ipv6) => check_ipv6_safety(ipv6),
    }
}

/// 检查 IPv4 地址是否安全。
fn check_ipv4_safety(ip: Ipv4Addr) -> Result<(), SsrfError> {
    let addr = ip.to_string();
    let [a, b, _, _] = ip.octets();

    // 环回地址 127.0.0.0/8
    if a == 127 {
        return Err(SsrfError::LoopbackAddressBlocked(addr));
    }

    // 未指定地址 0.0.0.0/8
    if a == 0 {
        return Err(SsrfError::UnspecifiedAddressBlocked(addr));
    }

    // 私有地址 10.0.0.0/8
    if a == 10 {
        return Err(SsrfError::PrivateAddressBlocked(addr));
    }

    // 共享地址空间 100.64.0.0/10
    if a == 100 && (64..=127).contains(&b) {
        return Err(SsrfError::SharedAddressBlocked(addr));
    }

    // 私有地址 172.16.0.0/12
    if a == 172 && (b & 0xF0) == 16 {
        return Err(SsrfError::PrivateAddressBlocked(addr));
    }

    // 私有地址 192.168.0.0/16
    if a == 192 && b == 168 {
        return Err(SsrfError::PrivateAddressBlocked(addr));
    }

    // 链路本地地址 169.254.0.0/16
    if a == 169 && b == 254 {
        return Err(SsrfError::LinkLocalAddressBlocked(addr));
    }

    Ok(())
}

/// 检查 IPv6 地址是否安全。
fn check_ipv6_safety(ip: Ipv6Addr) -> Result<(), SsrfError> {
    let addr = ip.to_string();

    // IPv4 映射地址 ::ffff:a.b.c.d 需要按嵌入的 IPv4 检查（包括环回）。
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return check_ipv4_safety(mapped);
    }

    // 未指定地址 ::
    if ip.is_unspecified() {
        return Err(SsrfError::UnspecifiedAddressBlocked(addr));
    }

    // 环回地址 ::1
    if ip.is_loopback() {
        return Err(SsrfError::LoopbackAddressBlocked(addr));
    }

    let segments = ip.segments();

    // 已废弃的 IPv4 兼容地址 ::a.b.c.d（前 96 位为 0），按嵌入的 IPv4 检查。
    if segments[..6].iter().all(|segment| *segment == 0) {
        let [s6, s7] = [segments[6], segments[7]];
        let embedded = Ipv4Addr::new(
            (s6 >> 8) as u8,
            (s6 & 0xFF) as u8,
            (s7 >> 8) as u8,
            (s7 & 0xFF) as u8,
        );
        return check_ipv4_safety(embedded);
    }

    // 链路本地地址 fe80::/10
    if (segments[0] & 0xFFC0) == 0xFE80 {
        return Err(SsrfError::LinkLocalAddressBlocked(addr));
    }

    // 唯一本地地址 fc00::/7（ULA）
    if (segments[0] & 0xFE00) == 0xFC00 {
        return Err(SsrfError::PrivateAddressBlocked(addr));
    }

    Ok(())
}

/// 从 URL 提取主机名。
fn extract_host(url: &str) -> Option<String> {
    // 简单的 URL 解析
    let url = url.trim();
    let url = if let Some(rest) = url.strip_prefix("http://") {
        rest
    } else if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else {
        url
    };

    // 处理 IPv6 地址 [::1]
    if url.starts_with('[') {
        let end = url.find(']')?;
        let host = &url[1..end];
        if host.is_empty() {
            return None;
        }
        return Some(host.to_string());
    }

    // 提取主机部分（到第一个 / 或 : 或末尾）
    let host = url.split(['/', ':']).next()?;
    if host.is_empty() {
        return None;
    }
    Some(host.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> Vec<String> {
        Vec::new()
    }

    fn allow(hosts: &[&str]) -> Vec<String> {
        hosts.iter().map(|h| h.to_string()).collect()
    }

    #[test]
    fn test_loopback_blocked_by_default() {
        assert!(check_url_safety("http://127.0.0.1", &none()).is_err());
        assert!(check_url_safety("http://127.0.0.1:8080", &none()).is_err());
        assert!(check_url_safety("http://127.5.5.5", &none()).is_err());
        assert!(check_url_safety("http://[::1]", &none()).is_err());
        assert!(check_url_safety("http://[::ffff:127.0.0.1]", &none()).is_err());
    }

    #[test]
    fn test_loopback_error_code() {
        let err = check_url_safety("http://127.0.0.1", &none()).unwrap_err();
        assert_eq!(err.error_code(), "0xP0015006");
        assert!(matches!(err, SsrfError::LoopbackAddressBlocked(_)));
    }

    #[test]
    fn test_loopback_allowed_when_allowlisted() {
        assert!(check_url_safety("http://127.0.0.1:8080", &allow(&["127.0.0.1"])).is_ok());
        assert!(check_url_safety("http://[::1]", &allow(&["::1"])).is_ok());
        assert!(check_url_safety("http://localhost:9000", &allow(&["LOCALHOST"])).is_ok());
        // allowlist 只放行列出的主机
        assert!(check_url_safety("http://127.0.0.2", &allow(&["127.0.0.1"])).is_err());
    }

    #[test]
    fn test_private_address_blocked() {
        assert!(check_url_safety("http://10.0.0.1", &none()).is_err());
        assert!(check_url_safety("http://172.16.0.1", &none()).is_err());
        assert!(check_url_safety("http://172.31.255.255", &none()).is_err());
        assert!(check_url_safety("http://192.168.1.1", &none()).is_err());
        assert!(check_url_safety("http://10.0.0.1", &allow(&["10.0.0.1"])).is_ok());
    }

    #[test]
    fn test_private_range_boundaries() {
        assert!(check_url_safety("http://172.32.0.1", &none()).is_ok());
        assert!(check_url_safety("http://192.169.0.1", &none()).is_ok());
    }

    #[test]
    fn test_link_local_blocked() {
        assert!(check_url_safety("http://169.254.1.1", &none()).is_err());
        assert!(check_url_safety("http://169.254.169.254", &none()).is_err());
        assert!(check_url_safety("http://[fe80::1]", &none()).is_err());
        assert!(check_url_safety("http://[febf::1]", &none()).is_err());
    }

    #[test]
    fn test_unique_local_ipv6_blocked() {
        assert!(check_url_safety("http://[fd00::1]", &none()).is_err());
        assert!(check_url_safety("http://[fc00::1]", &none()).is_err());
        assert!(check_url_safety("http://[fdff::1]", &none()).is_err());
        assert!(check_url_safety("http://[fe00::1]", &none()).is_ok());
    }

    #[test]
    fn test_unspecified_and_shared_address_blocked() {
        assert!(check_url_safety("http://0.0.0.0", &none()).is_err());
        assert!(check_url_safety("http://100.64.0.1", &none()).is_err());
        assert!(check_url_safety("http://100.127.255.255", &none()).is_err());
        assert!(check_url_safety("http://100.128.0.1", &none()).is_ok());
        assert!(check_url_safety("http://[::]", &none()).is_err());
    }

    #[test]
    fn test_ipv4_mapped_and_compatible_ipv6_blocked() {
        assert!(check_url_safety("http://[::ffff:169.254.169.254]", &none()).is_err());
        assert!(check_url_safety("http://[::ffff:10.0.0.1]", &none()).is_err());
        assert!(check_url_safety("http://[::127.0.0.1]", &none()).is_err());
        assert!(check_url_safety("http://[::10.0.0.1]", &none()).is_err());
        assert!(check_url_safety("http://[::ffff:8.8.8.8]", &none()).is_ok());
    }

    #[test]
    fn test_public_address_allowed() {
        assert!(check_url_safety("http://8.8.8.8", &none()).is_ok());
        assert!(check_url_safety("http://1.1.1.1", &none()).is_ok());
        assert!(check_url_safety("http://[2606:4700:4700::1111]", &none()).is_ok());
    }

    #[test]
    fn test_domain_allowlist_skips_dns_check() {
        // 允许列表中的域名不做 DNS 解析检查，且不需要固定地址。
        let target = check_http_target(
            "https://internal.example.test",
            &allow(&["internal.example.test"]),
        );
        assert_eq!(target, Ok(None));
    }

    #[test]
    fn test_invalid_url_blocked() {
        assert!(check_url_safety("", &none()).is_err());
        assert!(check_url_safety("http://", &none()).is_err());
        assert!(check_url_safety("http://[]", &none()).is_err());
    }

    #[test]
    fn test_domain_allowed() {
        assert!(check_url_safety("http://example.com", &none()).is_ok());
        assert!(check_url_safety("https://api.anthropic.com", &none()).is_ok());
    }

    #[test]
    fn test_extract_host() {
        assert_eq!(
            extract_host("http://example.com/path"),
            Some("example.com".to_string())
        );
        assert_eq!(
            extract_host("https://example.com:8080/path"),
            Some("example.com".to_string())
        );
        assert_eq!(
            extract_host("http://127.0.0.1"),
            Some("127.0.0.1".to_string())
        );
        assert_eq!(extract_host(""), None);
    }
}
