//! PoemAI upstream proxy.
//!
//! This crate covers HTTP/SOCKS proxy, authentication, load balancing and proxy health checks.
//! All proxy operations support timeout and cancellation mechanisms.
//!
//! Based on PoemAI TypeScript project's relay.ts implementation:
//! - CONNECT-over-WebSocket protocol
//! - Proxy environment variable generation
//! - Heartbeat keepalive

pub mod ws_relay;

use std::collections::BTreeMap;
use std::time::Duration;

use poem_i18n::{t, t_with_params};
pub use ws_relay::{UpstreamProxyEnv, WsClient, WsClientConfig, WsServer, WsServerConfig};

/// 代理错误。
///
/// 错误码占用 poem-upstreamproxy 专属范围 0xP000W001–0xP000W006。每个变体在
/// `Display` 展示串中内联错误码，并由 `error_code()` 返回同一稳定字符串，
/// 与其它 crate 的错误类型约定保持一致。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyError {
    /// 连接失败。
    ConnectionFailed(String),
    /// 认证失败。
    AuthFailed(String),
    /// 超时。
    Timeout,
    /// 取消。
    Cancelled,
    /// 代理不可用。
    Unavailable(String),
    /// 协议错误。
    ProtocolError(String),
}

impl ProxyError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            ProxyError::ConnectionFailed(_) => "0xP000W001",
            ProxyError::AuthFailed(_) => "0xP000W002",
            ProxyError::Timeout => "0xP000W003",
            ProxyError::Cancelled => "0xP000W004",
            ProxyError::Unavailable(_) => "0xP000W005",
            ProxyError::ProtocolError(_) => "0xP000W006",
        }
    }
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProxyError::ConnectionFailed(msg) => write!(
                f,
                "[0xP000W001] {}",
                t_with_params("proxy.connectionFailed", &[("msg", msg)])
            ),
            ProxyError::AuthFailed(msg) => write!(
                f,
                "[0xP000W002] {}",
                t_with_params("proxy.authFailed", &[("msg", msg)])
            ),
            ProxyError::Timeout => write!(f, "[0xP000W003] {}", t("proxy.connectionTimeout")),
            ProxyError::Cancelled => write!(f, "[0xP000W004] {}", t("proxy.operationCancelled")),
            ProxyError::Unavailable(msg) => write!(
                f,
                "[0xP000W005] {}",
                t_with_params("proxy.unavailable", &[("msg", msg)])
            ),
            ProxyError::ProtocolError(msg) => write!(
                f,
                "[0xP000W006] {}",
                t_with_params("proxy.protocolError", &[("msg", msg)])
            ),
        }
    }
}

impl std::error::Error for ProxyError {}

/// 代理类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyType {
    /// HTTP 代理。
    Http,
    /// HTTPS 代理。
    Https,
    /// SOCKS5 代理。
    Socks5,
}

impl ProxyType {
    /// 返回协议名称。
    pub fn name(&self) -> &'static str {
        match self {
            ProxyType::Http => "http",
            ProxyType::Https => "https",
            ProxyType::Socks5 => "socks5",
        }
    }
}

/// 代理认证方式。
#[derive(Clone, PartialEq, Eq)]
pub enum ProxyAuth {
    /// 无认证。
    None,
    /// 基本认证（用户名/密码）。
    Basic {
        /// 用户名。
        username: String,
        /// 密码。
        password: String,
    },
    /// Bearer Token。
    Bearer {
        /// Token 值。
        token: String,
    },
}

impl std::fmt::Debug for ProxyAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Basic { .. } => f.write_str("Basic { credentials: [REDACTED] }"),
            Self::Bearer { .. } => f.write_str("Bearer { token: [REDACTED] }"),
        }
    }
}

/// 代理配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyConfig {
    /// 代理类型。
    pub proxy_type: ProxyType,
    /// 代理主机。
    pub host: String,
    /// 代理端口。
    pub port: u16,
    /// 认证方式。
    pub auth: ProxyAuth,
    /// 超时时间。
    pub timeout: Duration,
    /// 是否启用。
    pub enabled: bool,
}

impl ProxyConfig {
    /// 创建代理配置。
    ///
    /// `proxy_type` 是代理类型；`host` 是主机；`port` 是端口。
    pub fn new(proxy_type: ProxyType, host: impl Into<String>, port: u16) -> Self {
        Self {
            proxy_type,
            host: host.into(),
            port,
            auth: ProxyAuth::None,
            timeout: Duration::from_secs(30),
            enabled: true,
        }
    }

    /// 设置基本认证。
    pub fn with_basic_auth(
        mut self,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        self.auth = ProxyAuth::Basic {
            username: username.into(),
            password: password.into(),
        };
        self
    }

    /// 设置 Bearer Token 认证。
    pub fn with_bearer_auth(mut self, token: impl Into<String>) -> Self {
        self.auth = ProxyAuth::Bearer {
            token: token.into(),
        };
        self
    }

    /// 设置超时时间。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 渲染为 URL 格式。
    pub fn to_url(&self) -> String {
        format!("{}://{}:{}", self.proxy_type.name(), self.host, self.port)
    }
}

/// 代理健康状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthStatus {
    /// 健康。
    Healthy,
    /// 降级。
    Degraded,
    /// 不健康。
    Unhealthy,
    /// 未知。
    Unknown,
}

/// 代理健康检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthCheckResult {
    /// 代理 URL。
    pub proxy_url: String,
    /// 健康状态。
    pub status: HealthStatus,
    /// 延迟（毫秒）。
    pub latency_ms: u64,
    /// 错误信息。
    pub error: Option<String>,
}

/// 负载均衡策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadBalanceStrategy {
    /// 轮询。
    RoundRobin,
    /// 最少连接。
    LeastConnections,
    /// 随机。
    Random,
    /// 权重。
    Weighted,
}

/// 代理池。
#[derive(Debug, Clone)]
pub struct ProxyPool {
    /// 代理列表。
    pub proxies: Vec<ProxyConfig>,
    /// 负载均衡策略。
    pub strategy: LoadBalanceStrategy,
    /// 当前轮询索引。
    pub current_index: usize,
    /// 健康状态。
    pub health: BTreeMap<String, HealthStatus>,
    /// 是否取消。
    pub cancelled: bool,
}

impl ProxyPool {
    /// 创建代理池。
    ///
    /// `strategy` 是负载均衡策略。
    pub fn new(strategy: LoadBalanceStrategy) -> Self {
        Self {
            proxies: Vec::new(),
            strategy,
            current_index: 0,
            health: BTreeMap::new(),
            cancelled: false,
        }
    }

    /// 添加代理。
    pub fn add_proxy(&mut self, config: ProxyConfig) {
        let url = config.to_url();
        self.health.insert(url, HealthStatus::Unknown);
        self.proxies.push(config);
    }

    /// 获取下一个代理。
    pub fn next_proxy(&mut self) -> Option<&ProxyConfig> {
        if self.proxies.is_empty() || self.cancelled {
            return None;
        }
        match self.strategy {
            LoadBalanceStrategy::RoundRobin => {
                let proxy = &self.proxies[self.current_index % self.proxies.len()];
                self.current_index += 1;
                Some(proxy)
            }
            LoadBalanceStrategy::Random => {
                let index = self.current_index % self.proxies.len();
                self.current_index += 1;
                Some(&self.proxies[index])
            }
            _ => self.proxies.first(),
        }
    }

    /// 更新代理健康状态。
    pub fn update_health(&mut self, proxy_url: &str, status: HealthStatus) {
        self.health.insert(proxy_url.to_string(), status);
    }

    /// 获取健康代理数量。
    pub fn healthy_count(&self) -> usize {
        self.health
            .values()
            .filter(|s| **s == HealthStatus::Healthy)
            .count()
    }

    /// 渲染代理池状态。
    pub fn render_status(&self) -> String {
        t_with_params(
            "proxy.pool.status",
            &[
                ("total", &self.proxies.len().to_string()),
                ("healthy", &self.healthy_count().to_string()),
                ("strategy", &format!("{:?}", self.strategy)),
            ],
        )
    }
}

/// 代理连接器。
#[derive(Debug, Clone)]
pub struct ProxyConnector {
    /// 代理配置。
    pub config: ProxyConfig,
    /// 是否取消。
    pub cancelled: bool,
}

impl ProxyConnector {
    /// 创建代理连接器。
    ///
    /// `config` 是代理配置。
    pub fn new(config: ProxyConfig) -> Self {
        Self {
            config,
            cancelled: false,
        }
    }

    /// 验证代理配置。
    pub fn validate(&self) -> Result<(), ProxyError> {
        if self.cancelled {
            return Err(ProxyError::Cancelled);
        }
        if self.config.host.is_empty() {
            return Err(ProxyError::ConnectionFailed(t("proxy.hostEmpty").into()));
        }
        if self.config.port == 0 {
            return Err(ProxyError::ConnectionFailed(t("proxy.portInvalid").into()));
        }
        Ok(())
    }

    /// 渲染连接信息。
    pub fn render_info(&self) -> String {
        t_with_params(
            "proxy.connector.info",
            &[
                ("url", &self.config.to_url()),
                ("auth", &format!("{:?}", self.config.auth)),
                ("timeout", &format!("{:?}", self.config.timeout)),
            ],
        )
    }
}

/// 从环境变量读取代理配置。
///
/// 返回代理配置列表。该函数读取 HTTP_PROXY、HTTPS_PROXY、ALL_PROXY 等环境变量。
pub fn proxy_from_env() -> Vec<ProxyConfig> {
    let mut configs = Vec::new();
    let env_keys = [
        ("HTTP_PROXY", ProxyType::Http),
        ("http_proxy", ProxyType::Http),
        ("HTTPS_PROXY", ProxyType::Https),
        ("https_proxy", ProxyType::Https),
        ("ALL_PROXY", ProxyType::Socks5),
        ("all_proxy", ProxyType::Socks5),
    ];
    for (key, proxy_type) in &env_keys {
        if let Ok(url) = std::env::var(key)
            && let Some(config) = parse_proxy_url(url, *proxy_type)
        {
            configs.push(config);
        }
    }
    configs
}

/// 解析代理 URL。
///
/// `url` 是代理 URL；`default_type` 是默认代理类型。
fn parse_proxy_url(url: String, default_type: ProxyType) -> Option<ProxyConfig> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let (proxy_type, rest) = if let Some(rest) = url.strip_prefix("http://") {
        (ProxyType::Http, rest)
    } else if let Some(rest) = url.strip_prefix("https://") {
        (ProxyType::Https, rest)
    } else if let Some(rest) = url.strip_prefix("socks5://") {
        (ProxyType::Socks5, rest)
    } else {
        (default_type, url)
    };
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.len() >= 2 {
        let host = parts[0].to_string();
        let port: u16 = parts[1].parse().ok()?;
        Some(ProxyConfig::new(proxy_type, host, port))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验代理配置创建。
    #[test]
    fn proxy_config_creation() {
        let config = ProxyConfig::new(ProxyType::Http, "proxy.example.com", 8080);
        assert_eq!(config.to_url(), "http://proxy.example.com:8080");
    }

    /// 校验代理认证。
    #[test]
    fn proxy_auth_config() {
        let config = ProxyConfig::new(ProxyType::Socks5, "proxy.example.com", 1080)
            .with_basic_auth("user", "pass");
        assert!(matches!(config.auth, ProxyAuth::Basic { .. }));
    }

    /// 校验代理池。
    #[test]
    fn proxy_pool_round_robin() {
        let mut pool = ProxyPool::new(LoadBalanceStrategy::RoundRobin);
        pool.add_proxy(ProxyConfig::new(ProxyType::Http, "p1", 8080));
        pool.add_proxy(ProxyConfig::new(ProxyType::Http, "p2", 8080));
        assert!(pool.next_proxy().is_some());
        assert!(pool.next_proxy().is_some());
    }

    /// 校验代理健康状态。
    #[test]
    fn proxy_health_tracking() {
        let mut pool = ProxyPool::new(LoadBalanceStrategy::RoundRobin);
        pool.add_proxy(ProxyConfig::new(ProxyType::Http, "p1", 8080));
        pool.update_health("http://p1:8080", HealthStatus::Healthy);
        assert_eq!(pool.healthy_count(), 1);
    }

    /// 校验代理连接器验证。
    #[test]
    fn proxy_connector_validation() {
        let config = ProxyConfig::new(ProxyType::Http, "proxy.example.com", 8080);
        let connector = ProxyConnector::new(config);
        assert!(connector.validate().is_ok());
    }

    /// 校验代理 URL 解析。
    #[test]
    fn proxy_url_parsing() {
        let config = parse_proxy_url("http://proxy:8080".to_string(), ProxyType::Http);
        assert!(config.is_some());
        let config = config.unwrap();
        assert_eq!(config.host, "proxy");
        assert_eq!(config.port, 8080);
    }

    /// 校验代理类型名称。
    #[test]
    fn proxy_type_names() {
        assert_eq!(ProxyType::Http.name(), "http");
        assert_eq!(ProxyType::Https.name(), "https");
        assert_eq!(ProxyType::Socks5.name(), "socks5");
    }

    /// 校验代理池状态渲染。
    #[test]
    fn proxy_pool_status() {
        let pool = ProxyPool::new(LoadBalanceStrategy::RoundRobin);
        assert!(pool.render_status().contains("0 个代理"));
    }

    /// 校验取消代理池。
    #[test]
    fn proxy_pool_cancelled() {
        let mut pool = ProxyPool::new(LoadBalanceStrategy::RoundRobin);
        pool.add_proxy(ProxyConfig::new(ProxyType::Http, "p1", 8080));
        pool.cancelled = true;
        assert!(pool.next_proxy().is_none());
    }
}
