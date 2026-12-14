use crate::{ParsedUrl, WebError, html_to_markdown, sanitize_html};
use poem_i18n::{t, t_with_params};
use poem_protocol::{OutboundAuditChannel, OutboundAuditEvent, record_outbound_audit};
use poem_sandbox::NetworkGuard;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// WebFetch 请求的 Accept 头。
///
/// 对齐 TS `WebFetchTool/utils.ts` 中 axios 请求使用的 header。
const WEB_FETCH_ACCEPT: &str = "text/markdown, text/html, */*";

#[derive(Debug)]
struct GuardedResolver(Option<NetworkGuard>);

impl ureq::unversioned::resolver::Resolver for GuardedResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let addresses = ureq::unversioned::resolver::DefaultResolver::default()
            .resolve(uri, config, timeout)?;
        if let Some(guard) = &self.0 {
            for address in addresses.iter() {
                guard.check_resolved_ip(address.ip()).map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string())
                })?;
            }
        }
        Ok(addresses)
    }
}

/// WebFetch 请求的 User-Agent 头。
///
/// TS 通过 `getWebFetchUserAgent()` 返回 `Poem-User (...)` 形态；Rust 目前没有完整
/// TS 版本/entrypoint 上下文，这里保留同一公开 agent 前缀和支持链接。
const WEB_FETCH_USER_AGENT: &str = "Poem-User (poem-cli-rust; +https://support.poemai.com/)";

/// WebFetch URL 缓存 TTL。
///
/// 对齐 TS `WebFetchTool/utils.ts` 的 `CACHE_TTL_MS = 15 * 60 * 1000`。
const URL_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

/// WebFetch URL cache 总容量。
///
/// 对齐 TS `WebFetchTool/utils.ts` 的 `MAX_CACHE_SIZE_BYTES = 50 * 1024 * 1024`。
const URL_CACHE_MAX_SIZE_BYTES: usize = 50 * 1024 * 1024;

/// WebFetch 域名黑名单预检缓存 TTL。
///
/// 对齐 TS `DOMAIN_CHECK_CACHE` 的 `ttl: 5 * 60 * 1000`。
const DOMAIN_CHECK_CACHE_TTL: Duration = Duration::from_secs(5 * 60);

/// WebFetch domain blocklist preflight cache 容量。
///
/// 对齐 TS `DOMAIN_CHECK_CACHE` 的 `max: 128`。
const DOMAIN_CHECK_CACHE_MAX_ENTRIES: usize = 128;

/// TS WebFetch domain_info endpoint。
const DEFAULT_DOMAIN_INFO_ENDPOINT: &str = "https://api.anthropic.com/api/web/domain_info";

static URL_CACHE: OnceLock<Mutex<WebFetchUrlCache>> = OnceLock::new();
static DOMAIN_CHECK_CACHE: OnceLock<Mutex<DomainCheckCache>> = OnceLock::new();
static TLS_PANIC_HOOK_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// WebFetch 请求。
///
/// 请求包含 URL、超时和取消标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebFetchRequest {
    /// 目标 URL。
    pub url: String,
    /// 超时时间。
    pub timeout: Duration,
    /// 是否取消。
    pub cancelled: bool,
    /// 最大响应字节数。
    pub max_bytes: usize,
    /// 最大重定向次数。
    pub max_redirects: usize,
    /// 内容处理提示。
    ///
    /// 用于指导如何处理获取的内容（如提取特定信息、总结等）。
    pub prompt: Option<String>,
}

/// WebFetch 响应。
///
/// 响应包含状态码、原始正文、清理文本和 Markdown。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebFetchResponse {
    /// HTTP 状态码。
    pub status_code: u16,
    /// 原始响应头。
    pub headers: String,
    /// 原始正文。
    pub body: String,
    /// 清理后文本。
    pub sanitized_text: String,
    /// Markdown 文本。
    pub markdown: String,
    /// 跨来源重定向信息。
    pub redirect: Option<WebFetchRedirect>,
    /// A domain reputation outage was handled using local network checks.
    pub preflight_warning: Option<String>,
}

/// WebFetch domain blocklist preflight 设置。
///
/// TS 通过 `skipWebFetchPreflight` 跳过该预检；Rust 保留可注入 endpoint 便于测试和
/// 企业部署覆盖，默认 endpoint 对齐 TS 的 `api.anthropic.com/api/web/domain_info`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebFetchPreflightConfig {
    /// 是否跳过 domain blocklist 预检。
    pub skip_web_fetch_preflight: bool,
    /// domain_info endpoint base，不包含 `?domain=...`。
    pub domain_info_endpoint: String,
    /// 预检超时时间。
    pub timeout: Duration,
    /// Permit local URL/DNS checks when the reputation service has no verdict.
    /// Explicit blocked verdicts and local network denials always remain fatal.
    pub allow_local_fallback: bool,
}

impl Default for WebFetchPreflightConfig {
    fn default() -> Self {
        Self {
            skip_web_fetch_preflight: false,
            domain_info_endpoint: DEFAULT_DOMAIN_INFO_ENDPOINT.to_string(),
            timeout: Duration::from_secs(10),
            allow_local_fallback: false,
        }
    }
}

/// WebFetch domain blocklist 预检结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainCheckResult {
    /// domain 可 fetch。
    Allowed,
    /// domain 被 blocklist 阻断。
    Blocked,
    /// 预检请求失败或返回不可识别数据。
    CheckFailed,
}

/// WebFetch 跨来源重定向信息。
///
/// 当 URL 重定向到未被允许自动跟随的来源时，返回该结构让调用方提示用户重新授权。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebFetchRedirect {
    /// 原始 URL。
    pub original_url: String,
    /// 重定向目标 URL。
    pub redirect_url: String,
    /// 重定向状态码。
    pub status_code: u16,
}

/// HTTP fetcher。
///
/// HTTP fetcher。
///
/// 明文 HTTP 使用标准库 TCP；HTTPS 使用 `ureq` native-tls client。
#[derive(Debug, Clone, Default)]
pub struct HttpFetcher {
    network_guard: Option<NetworkGuard>,
}

impl HttpFetcher {
    /// 创建不带额外网络策略的 fetcher。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注入统一网络 Sandbox 门控。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    fn check_network_url(&self, url: &str) -> Result<(), WebError> {
        let Some(network_guard) = self.network_guard.as_ref() else {
            return Ok(());
        };
        network_guard.check_url(url).map_err(|_| {
            let domain = ParsedUrl::parse(url)
                .map(|parsed| parsed.host)
                .unwrap_or_else(|_| url.to_string());
            WebError::EgressBlocked { domain }
        })
    }

    /// 执行 HTTP 获取。
    ///
    /// `request` 是请求；返回值包含正文和清理后的文本。
    pub fn fetch(&self, request: WebFetchRequest) -> Result<WebFetchResponse, WebError> {
        let target = request.url.clone();
        let result = self.fetch_without_preflight(request);
        record_outbound_audit(
            OutboundAuditEvent::new(
                OutboundAuditChannel::Web,
                "fetch",
                target,
                if result.is_ok() { "success" } else { "error" },
            )
            .with_transport("http"),
        );
        result
    }

    /// 执行带 TS domain blocklist preflight 的 HTTP 获取。
    ///
    /// 该入口对齐 TS `getURLMarkdownContent()` 中 URL_CACHE 命中先返回、随后按
    /// `skipWebFetchPreflight` 决定是否调用 `checkDomainBlocklist()` 的顺序。
    pub fn fetch_with_preflight(
        &self,
        request: WebFetchRequest,
        config: WebFetchPreflightConfig,
    ) -> Result<WebFetchResponse, WebError> {
        let audit_target = request.url.clone();
        let result = self.fetch_with_preflight_inner(request, config);
        record_outbound_audit(
            OutboundAuditEvent::new(
                OutboundAuditChannel::Web,
                "fetch_with_preflight",
                audit_target,
                if result.is_ok() { "success" } else { "error" },
            )
            .with_transport("http"),
        );
        result
    }

    fn fetch_with_preflight_inner(
        &self,
        request: WebFetchRequest,
        config: WebFetchPreflightConfig,
    ) -> Result<WebFetchResponse, WebError> {
        if request.cancelled {
            return Err(WebError::Cancelled);
        }
        let max_bytes = request.max_bytes.max(1);
        let max_redirects = request.max_redirects;
        let original_url = request.url;
        let current_url = upgrade_http_url_to_https(&original_url);
        self.check_network_url(&current_url)?;
        if let Some(response) = url_cache()
            .lock()
            .ok()
            .and_then(|mut cache| cache.get(&original_url, Instant::now()))
            .filter(|response| response.preflight_warning.is_none() || config.allow_local_fallback)
        {
            return Ok(response);
        }
        if !config.skip_web_fetch_preflight {
            let hostname = ParsedUrl::parse(&current_url)?.host;
            match self.check_domain_blocklist_with_config(&hostname, &config)? {
                DomainCheckResult::Allowed => {}
                DomainCheckResult::Blocked => {
                    return Err(WebError::DomainBlocked { domain: hostname });
                }
                DomainCheckResult::CheckFailed => {
                    if config.allow_local_fallback {
                        return self.fetch_with_local_preflight_fallback(
                            original_url,
                            current_url,
                            request.timeout,
                            max_bytes,
                            max_redirects,
                        );
                    }
                    return Err(WebError::DomainCheckFailed { domain: hostname });
                }
            }
        }
        self.fetch_uncached(
            original_url,
            current_url,
            request.timeout,
            max_bytes,
            max_redirects,
        )
    }

    fn fetch_with_local_preflight_fallback(
        &self,
        original_url: String,
        current_url: String,
        timeout: Duration,
        max_bytes: usize,
        max_redirects: usize,
    ) -> Result<WebFetchResponse, WebError> {
        // The fallback must enforce public connection addresses even when the
        // caller did not supply a policy. Existing stricter policies are retained.
        let guard = self
            .network_guard
            .clone()
            .unwrap_or_else(|| NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll));
        let fetcher = Self::new().with_network_guard(guard);
        fetcher.check_network_url(&current_url)?;
        // Cache only after annotating the fallback. A strict caller must never
        // mistake an unchecked cache entry for a successful reputation verdict.
        let mut response =
            fetcher.fetch_resolved_url(current_url, timeout, max_bytes, max_redirects)?;
        response.preflight_warning = Some("The domain-check service is unavailable. Fetched using local URL, DNS and network-policy checks; no domain reputation verdict was obtained.".into());
        if response.redirect.is_none() {
            if let Ok(mut cache) = url_cache().lock() {
                cache.insert(
                    original_url,
                    response.clone(),
                    response.markdown.len().max(1),
                    Instant::now(),
                );
            }
        }
        Ok(response)
    }

    /// 执行不带 domain blocklist preflight 的 HTTP 获取。
    pub fn fetch_without_preflight(
        &self,
        request: WebFetchRequest,
    ) -> Result<WebFetchResponse, WebError> {
        if request.cancelled {
            return Err(WebError::Cancelled);
        }
        let max_bytes = request.max_bytes.max(1);
        let max_redirects = request.max_redirects;
        let original_url = request.url;
        let current_url = upgrade_http_url_to_https(&original_url);
        self.check_network_url(&current_url)?;
        if let Some(response) = url_cache()
            .lock()
            .ok()
            .and_then(|mut cache| cache.get(&original_url, Instant::now()))
        {
            return Ok(response);
        }
        self.fetch_uncached(
            original_url,
            current_url,
            request.timeout,
            max_bytes,
            max_redirects,
        )
    }

    fn fetch_uncached(
        &self,
        original_url: String,
        current_url: String,
        timeout: Duration,
        max_bytes: usize,
        max_redirects: usize,
    ) -> Result<WebFetchResponse, WebError> {
        let response = self.fetch_resolved_url(current_url, timeout, max_bytes, max_redirects)?;
        if response.redirect.is_none() {
            let size = response.markdown.len().max(1);
            if let Ok(mut cache) = url_cache().lock() {
                cache.insert(original_url, response.clone(), size, Instant::now());
            }
        }
        Ok(response)
    }

    /// 检查 domain blocklist，并按 TS 语义只缓存 allowed 结果。
    pub fn check_domain_blocklist(&self, domain: &str) -> Result<DomainCheckResult, WebError> {
        self.check_domain_blocklist_with_config(domain, &WebFetchPreflightConfig::default())
    }

    fn check_domain_blocklist_with_config(
        &self,
        domain: &str,
        config: &WebFetchPreflightConfig,
    ) -> Result<DomainCheckResult, WebError> {
        if is_loopback_host(domain) {
            return Ok(DomainCheckResult::Allowed);
        }
        if domain_check_cache()
            .lock()
            .ok()
            .is_some_and(|mut cache| cache.has_allowed(domain, Instant::now()))
        {
            return Ok(DomainCheckResult::Allowed);
        }
        let endpoint = domain_info_url(&config.domain_info_endpoint, domain);
        let Ok(response) = self.fetch_once(&endpoint, config.timeout, 16 * 1024) else {
            return Ok(DomainCheckResult::CheckFailed);
        };
        if response.status_code != 200 {
            return Ok(DomainCheckResult::CheckFailed);
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&response.body) else {
            return Ok(DomainCheckResult::CheckFailed);
        };
        if value.get("can_fetch").and_then(|value| value.as_bool()) == Some(true) {
            if let Ok(mut cache) = domain_check_cache().lock() {
                cache.insert_allowed(domain.to_string(), Instant::now());
            }
            return Ok(DomainCheckResult::Allowed);
        }
        // An unexpected service response is not a blocklist verdict.
        Ok(
            if value.get("can_fetch").and_then(|value| value.as_bool()) == Some(false) {
                DomainCheckResult::Blocked
            } else {
                DomainCheckResult::CheckFailed
            },
        )
    }

    /// 从已经完成入口规范化的 URL 开始执行获取。
    fn fetch_resolved_url(
        &self,
        mut current_url: String,
        timeout: Duration,
        max_bytes: usize,
        max_redirects: usize,
    ) -> Result<WebFetchResponse, WebError> {
        for redirect_count in 0..=max_redirects {
            self.check_network_url(&current_url)?;
            let response = self.fetch_once(&current_url, timeout, max_bytes)?;
            if is_redirect(response.status_code) {
                let location = extract_header(&response.headers, "location");
                let Some(location) = location else {
                    return Err(WebError::HttpStatus {
                        status_code: response.status_code,
                        reason: t("web.redirectResponseMissingLocation").to_string(),
                    });
                };
                if redirect_count == max_redirects {
                    return Err(WebError::RedirectLimit { max_redirects });
                }
                let redirect_url = resolve_redirect_url(&current_url, &location)?;
                self.check_network_url(&redirect_url)?;
                if !is_permitted_redirect(&current_url, &redirect_url)? {
                    return Ok(WebFetchResponse {
                        status_code: response.status_code,
                        headers: response.headers,
                        body: String::new(),
                        sanitized_text: String::new(),
                        markdown: String::new(),
                        preflight_warning: None,
                        redirect: Some(WebFetchRedirect {
                            original_url: current_url,
                            redirect_url,
                            status_code: response.status_code,
                        }),
                    });
                }
                current_url = redirect_url;
                continue;
            }
            if response.status_code == 403
                && extract_header(&response.headers, "x-proxy-error")
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case("blocked-by-allowlist"))
            {
                let domain = ParsedUrl::parse(&current_url)?.host;
                return Err(WebError::EgressBlocked { domain });
            }
            if !(200..300).contains(&response.status_code) {
                return Err(WebError::HttpStatus {
                    status_code: response.status_code,
                    reason: t("web.non2xxResponse").to_string(),
                });
            }
            return Ok(response);
        }
        Err(WebError::RedirectLimit { max_redirects })
    }

    /// 执行单次 HTTP 获取。
    ///
    /// `url` 是目标 URL；`timeout` 是超时；`max_bytes` 是响应体大小限制。
    fn fetch_once(
        &self,
        url: &str,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<WebFetchResponse, WebError> {
        self.check_network_url(url)?;
        let parsed = ParsedUrl::parse(url)?;
        if parsed.scheme == "https" {
            return self.fetch_tls_once(url, timeout, max_bytes);
        }
        let address = (parsed.host.as_str(), parsed.port)
            .to_socket_addrs()
            .map_err(|error| WebError::Io {
                context: t("web.resolveHttpHostFailed").to_string(),
                source: error,
            })?
            .next()
            .ok_or_else(|| WebError::InvalidInput {
                reason: t("web.httpHostHasNoAddress").to_string(),
            })?;
        if let Some(guard) = &self.network_guard {
            guard
                .check_resolved_ip(address.ip())
                .map_err(|_| WebError::EgressBlocked {
                    domain: parsed.host.clone(),
                })?;
        }
        let mut stream =
            TcpStream::connect_timeout(&address, timeout).map_err(|error| WebError::Io {
                context: t("web.connectHttpHostFailed").to_string(),
                source: error,
            })?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|error| WebError::Io {
                context: t("web.setReadTimeoutFailed").to_string(),
                source: error,
            })?;
        let request_text = format!(
            "GET {} HTTP/1.0\r\nHost: {}\r\nAccept: {}\r\nUser-Agent: {}\r\n\r\n",
            parsed.path, parsed.host, WEB_FETCH_ACCEPT, WEB_FETCH_USER_AGENT
        );
        stream
            .write_all(request_text.as_bytes())
            .map_err(|error| WebError::Io {
                context: t("web.writeHttpRequestFailed").to_string(),
                source: error,
            })?;
        let mut response = String::new();
        stream
            .take((max_bytes + 4096) as u64)
            .read_to_string(&mut response)
            .map_err(|error| WebError::Io {
                context: t("web.readHttpResponseFailed").to_string(),
                source: error,
            })?;
        if response.len() > max_bytes + 4096 {
            return Err(WebError::ResponseTooLarge { max_bytes });
        }
        let (head, body) = response.split_once("\r\n\r\n").unwrap_or(("", &response));
        let status_code = head
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(0);
        if body.len() > max_bytes {
            return Err(WebError::ResponseTooLarge { max_bytes });
        }
        Ok(WebFetchResponse {
            status_code,
            headers: head.to_string(),
            body: body.to_string(),
            sanitized_text: sanitize_html(body),
            markdown: html_to_markdown(body),
            redirect: None,
            preflight_warning: None,
        })
    }

    /// 执行单次 HTTPS 获取。
    ///
    /// `url` 是 HTTPS URL；`timeout` 是超时；`max_bytes` 是响应体大小限制。
    fn fetch_tls_once(
        &self,
        url: &str,
        timeout: Duration,
        max_bytes: usize,
    ) -> Result<WebFetchResponse, WebError> {
        let response = catch_unwind_without_panic_hook(|| {
            let mut config = ureq::Agent::config_builder()
                .tls_config(crate::web_tls_config())
                .timeout_global(Some(timeout))
                .http_status_as_error(false)
                // 重定向由 `fetch_resolved_url` 处理，并在那里重新评估
                // 网络防护和同源策略。
                .max_redirects(0);
            if self.network_guard.is_some() {
                // A proxy can resolve the target itself, bypassing this resolver.
                config = config.proxy(None);
            }
            ureq::Agent::with_parts(
                config.build(),
                ureq::unversioned::transport::DefaultConnector::default(),
                GuardedResolver(self.network_guard.clone()),
            )
            .get(url)
            .header("Accept", WEB_FETCH_ACCEPT)
            .header("User-Agent", WEB_FETCH_USER_AGENT)
            .call()
        })
        .map_err(|panic| WebError::TlsUnavailable {
            reason: panic_payload_message(panic),
        })?
        .map_err(|error| match error {
            ureq::Error::Timeout(_) => WebError::TimedOut,
            ureq::Error::Io(source) => WebError::Io {
                context: "HTTPS request failed".into(),
                source,
            },
            error => WebError::TlsUnavailable {
                reason: error.to_string(),
            },
        })?;
        let status_code = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| format!("{}: {}\r\n", name.as_str(), value))
            })
            .collect::<String>();
        let body = response
            .into_body()
            .with_config()
            .limit((max_bytes + 1) as u64)
            .read_to_string()
            .map_err(|error| WebError::TlsUnavailable {
                reason: t_with_params(
                    "web.httpsResponseReadFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        if body.len() > max_bytes {
            return Err(WebError::ResponseTooLarge { max_bytes });
        }
        Ok(WebFetchResponse {
            status_code,
            headers,
            body: body.clone(),
            sanitized_text: sanitize_html(&body),
            markdown: html_to_markdown(&body),
            redirect: None,
            preflight_warning: None,
        })
    }
}

fn catch_unwind_without_panic_hook<F, R>(callback: F) -> std::thread::Result<R>
where
    F: FnOnce() -> R,
{
    let _lock = TLS_PANIC_HOOK_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap();
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback));
    std::panic::set_hook(original_hook);
    result
}

/// 将 TLS provider 初始化等边界 panic 转成普通错误文案。
///
/// `panic` 是 `ureq`/TLS 层在配置不可用时抛出的 payload。WebFetch 工具必须把这类
/// 失败报告给调用方，而不是让整个 Rust core 崩溃。
fn panic_payload_message(panic: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        t("web.httpsRequestFailedTlsProviderPanic").to_string()
    }
}

fn url_cache() -> &'static Mutex<WebFetchUrlCache> {
    URL_CACHE.get_or_init(|| {
        Mutex::new(WebFetchUrlCache::new(
            URL_CACHE_MAX_SIZE_BYTES,
            URL_CACHE_TTL,
        ))
    })
}

fn domain_check_cache() -> &'static Mutex<DomainCheckCache> {
    DOMAIN_CHECK_CACHE.get_or_init(|| {
        Mutex::new(DomainCheckCache::new(
            DOMAIN_CHECK_CACHE_MAX_ENTRIES,
            DOMAIN_CHECK_CACHE_TTL,
        ))
    })
}

/// 清空 WebFetch 的全局 URL/domain 预检缓存。
///
/// 该函数只用于测试和显式审计重置。生产路径需要保留 TS 等价的缓存行为。
pub fn reset_web_fetch_caches_for_test() {
    if let Ok(mut cache) = url_cache().lock() {
        cache.clear();
    }
    if let Ok(mut cache) = domain_check_cache().lock() {
        cache.clear();
    }
}

#[derive(Debug)]
struct WebFetchCacheEntry {
    response: WebFetchResponse,
    size: usize,
    inserted_at: Instant,
}

#[derive(Debug)]
struct WebFetchUrlCache {
    entries: HashMap<String, WebFetchCacheEntry>,
    lru: VecDeque<String>,
    total_size: usize,
    max_size: usize,
    ttl: Duration,
}

impl WebFetchUrlCache {
    fn new(max_size: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            lru: VecDeque::new(),
            total_size: 0,
            max_size,
            ttl,
        }
    }

    fn get(&mut self, url: &str, now: Instant) -> Option<WebFetchResponse> {
        let is_expired = self
            .entries
            .get(url)
            .map(|entry| now.duration_since(entry.inserted_at) >= self.ttl)
            .unwrap_or(false);
        if is_expired {
            self.remove(url);
            return None;
        }
        let response = self.entries.get(url)?.response.clone();
        self.touch(url);
        Some(response)
    }

    fn insert(&mut self, url: String, response: WebFetchResponse, size: usize, now: Instant) {
        let size = size.max(1);
        self.remove(&url);
        self.total_size = self.total_size.saturating_add(size);
        self.lru.push_back(url.clone());
        self.entries.insert(
            url,
            WebFetchCacheEntry {
                response,
                size,
                inserted_at: now,
            },
        );
        self.evict_oversized();
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
        self.total_size = 0;
    }

    fn remove(&mut self, url: &str) {
        if let Some(entry) = self.entries.remove(url) {
            self.total_size = self.total_size.saturating_sub(entry.size);
        }
        self.lru.retain(|candidate| candidate != url);
    }

    fn touch(&mut self, url: &str) {
        self.lru.retain(|candidate| candidate != url);
        self.lru.push_back(url.to_string());
    }

    fn evict_oversized(&mut self) {
        while self.total_size > self.max_size {
            let Some(url) = self.lru.pop_front() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&url) {
                self.total_size = self.total_size.saturating_sub(entry.size);
            }
        }
    }
}

#[derive(Debug)]
struct DomainCheckCache {
    entries: HashMap<String, Instant>,
    lru: VecDeque<String>,
    max_entries: usize,
    ttl: Duration,
}

impl DomainCheckCache {
    fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            lru: VecDeque::new(),
            max_entries,
            ttl,
        }
    }

    fn has_allowed(&mut self, domain: &str, now: Instant) -> bool {
        let is_expired = self
            .entries
            .get(domain)
            .map(|inserted_at| now.duration_since(*inserted_at) >= self.ttl)
            .unwrap_or(false);
        if is_expired {
            self.remove(domain);
            return false;
        }
        if self.entries.contains_key(domain) {
            self.touch(domain);
            return true;
        }
        false
    }

    fn insert_allowed(&mut self, domain: String, now: Instant) {
        self.remove(&domain);
        self.entries.insert(domain.clone(), now);
        self.lru.push_back(domain);
        self.evict_oversized();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
    }

    fn remove(&mut self, domain: &str) {
        self.entries.remove(domain);
        self.lru.retain(|candidate| candidate != domain);
    }

    fn touch(&mut self, domain: &str) {
        self.lru.retain(|candidate| candidate != domain);
        self.lru.push_back(domain.to_string());
    }

    fn evict_oversized(&mut self) {
        while self.entries.len() > self.max_entries {
            let Some(domain) = self.lru.pop_front() else {
                break;
            };
            self.entries.remove(&domain);
        }
    }
}

/// 将 WebFetch 的明文 HTTP 输入升级为 HTTPS。
///
/// TS `getURLMarkdownContent()` 在发起请求前执行 `parsedUrl.protocol = 'https:'`，
/// 并且仍以原始 URL 作为 cache key。Rust URL cache 也保留该 key 语义，本函数只负责
/// 对齐真实请求 URL 的升级行为。
fn upgrade_http_url_to_https(url: &str) -> String {
    let Ok(parsed) = ParsedUrl::parse(url) else {
        return url.to_string();
    };
    if parsed.scheme != "http" || is_loopback_host(&parsed.host) {
        return url.to_string();
    }
    url.strip_prefix("http://")
        .map(|rest| format!("https://{rest}"))
        .unwrap_or_else(|| url.to_string())
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host == "127.0.0.1" || host == "::1"
}

fn domain_info_url(endpoint_base: &str, domain: &str) -> String {
    format!(
        "{}?domain={}",
        endpoint_base,
        encode_query_component(domain)
    )
}

fn encode_query_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// 判断是否为重定向状态。
fn is_redirect(status_code: u16) -> bool {
    matches!(status_code, 301 | 302 | 303 | 307 | 308)
}

/// 从完整响应头中提取 header。
fn extract_header(raw_response: &str, name: &str) -> Option<String> {
    let target = name.to_ascii_lowercase();
    raw_response.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim().eq_ignore_ascii_case(&target)).then(|| value.trim().to_string())
    })
}

/// 解析重定向 URL。
fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String, WebError> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(location.to_string());
    }
    let parsed = ParsedUrl::parse(current_url)?;
    let authority = url_authority(&parsed);
    if location.starts_with('/') {
        Ok(format!("{}://{}{}", parsed.scheme, authority, location))
    } else {
        let base = parsed
            .path
            .rsplit_once('/')
            .map(|(base, _)| base)
            .unwrap_or("");
        Ok(format!(
            "{}://{}/{}{}",
            parsed.scheme,
            authority,
            base.trim_start_matches('/'),
            location
        ))
    }
}

/// 返回 URL authority。
///
/// `parsed` 是已解析 URL；默认端口省略，非默认端口保留。
fn url_authority(parsed: &ParsedUrl) -> String {
    let default_port = match parsed.scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => parsed.port,
    };
    if parsed.port == default_port {
        parsed.host.clone()
    } else {
        format!("{}:{}", parsed.host, parsed.port)
    }
}

/// 判断重定向是否可自动跟随。
///
/// 规则对齐 TS WebFetch：协议和端口必须一致，且 host 去掉 `www.` 后相同。
fn is_permitted_redirect(original_url: &str, redirect_url: &str) -> Result<bool, WebError> {
    let original = ParsedUrl::parse(original_url)?;
    let redirect = ParsedUrl::parse(redirect_url)?;
    if original.scheme != redirect.scheme || original.port != redirect.port {
        return Ok(false);
    }
    if original.host.contains('@') || redirect.host.contains('@') {
        return Ok(false);
    }
    Ok(strip_www(&original.host).eq_ignore_ascii_case(strip_www(&redirect.host)))
}

/// 去掉 host 前缀 `www.`。
fn strip_www(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

#[cfg(test)]
mod tests {
    use super::{
        DomainCheckCache, DomainCheckResult, HttpFetcher, WebFetchPreflightConfig, WebFetchRequest,
        WebFetchResponse, WebFetchUrlCache,
    };
    use crate::WebError;
    use poem_sandbox::{NetworkGuard, NetworkPermission};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn deny_all_guard() -> NetworkGuard {
        NetworkGuard::new(NetworkPermission::DenyAll).with_enforcement(true)
    }

    /// 启动一次性 HTTP 服务。
    fn one_shot_server(response: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
        });
        format!("http://{address}/")
    }

    /// 启动两次响应的 HTTP 服务。
    fn two_shot_server(first_response: String, second_response: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for response in [first_response, second_response] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0_u8; 1024];
                let _ = stream.read(&mut buffer).unwrap();
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        format!("http://{address}/")
    }

    /// 启动多次响应的 HTTP 服务，并记录收到的请求。
    fn request_recording_server(responses: Vec<String>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_for_thread = Arc::clone(&requests);
        thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0_u8; 2048];
                let size = stream.read(&mut buffer).unwrap();
                requests_for_thread
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buffer[..size]).to_string());
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        (format!("http://{address}/domain_info"), requests)
    }

    /// 构造测试请求。
    fn request(url: String) -> WebFetchRequest {
        WebFetchRequest {
            url,
            timeout: Duration::from_secs(2),
            cancelled: false,
            max_bytes: 1024,
            max_redirects: 2,
            prompt: None,
        }
    }

    /// 校验 WebFetch 会跟随重定向。
    #[test]
    fn fetch_follows_redirects() {
        let url = two_shot_server(
            "HTTP/1.0 302 Found\r\nLocation: /final\r\n\r\n".to_string(),
            "HTTP/1.0 200 OK\r\nContent-Length: 12\r\n\r\n<h1>ok</h1>".to_string(),
        );
        let response = HttpFetcher::new()
            .fetch_resolved_url(url, Duration::from_secs(2), 1024, 2)
            .unwrap();
        assert_eq!(response.status_code, 200);
        assert!(response.markdown.to_lowercase().contains("ok"));
    }

    #[test]
    fn network_guard_denies_before_opening_socket() {
        let fetcher = HttpFetcher::new().with_network_guard(deny_all_guard());
        let result = fetcher.fetch_without_preflight(request(
            "http://127.0.0.1:9/network-guard-denied".to_string(),
        ));
        assert!(matches!(
            result,
            Err(WebError::EgressBlocked { ref domain }) if domain == "127.0.0.1"
        ));
    }

    #[test]
    fn network_guard_is_checked_before_url_cache_hit() {
        let url = format!(
            "https://cached-denied-{}.example/page",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        super::url_cache().lock().unwrap().insert(
            url.clone(),
            response("cached"),
            6,
            Instant::now(),
        );
        let fetcher = HttpFetcher::new().with_network_guard(deny_all_guard());
        assert!(matches!(
            fetcher.fetch_without_preflight(request(url)),
            Err(WebError::EgressBlocked { .. })
        ));
    }

    #[test]
    fn network_guard_rechecks_redirect_target() {
        let redirect_url = one_shot_server(
            "HTTP/1.0 302 Found\r\nLocation: http://blocked.example/next\r\n\r\n".to_string(),
        );
        let guard = NetworkGuard::new(NetworkPermission::AllowDomains(vec![
            "127.0.0.1".to_string(),
        ]))
        .with_enforcement(true)
        .with_loopback_for_tests();
        let fetcher = HttpFetcher::new().with_network_guard(guard);
        assert!(matches!(
            fetcher.fetch_resolved_url(redirect_url, Duration::from_secs(2), 1024, 2),
            Err(WebError::EgressBlocked { ref domain }) if domain == "blocked.example"
        ));
    }

    /// 校验 WebFetch 不自动跟随跨 host 重定向。
    #[test]
    fn fetch_returns_cross_host_redirect_info() {
        let redirect_url = one_shot_server(
            "HTTP/1.0 302 Found\r\nLocation: http://example.test/next\r\n\r\n".to_string(),
        );
        let response = HttpFetcher::new()
            .fetch_resolved_url(redirect_url.clone(), Duration::from_secs(2), 1024, 2)
            .unwrap();
        let redirect = response.redirect.unwrap();
        assert_eq!(response.status_code, 302);
        assert_eq!(redirect.original_url, redirect_url);
        assert_eq!(redirect.redirect_url, "http://example.test/next");
        assert_eq!(redirect.status_code, 302);
    }

    /// 校验相对重定向会保留非默认端口。
    #[test]
    fn relative_redirect_preserves_non_default_port() {
        let resolved = super::resolve_redirect_url("http://127.0.0.1:4545/a/b", "/next").unwrap();
        assert_eq!(resolved, "http://127.0.0.1:4545/next");
    }

    /// 校验 WebFetch 会限制响应大小。
    #[test]
    fn fetch_limits_response_size() {
        let url = one_shot_server("HTTP/1.0 200 OK\r\n\r\nabcdef".to_string());
        let result = HttpFetcher::new().fetch_resolved_url(url, Duration::from_secs(2), 3, 2);
        assert!(matches!(result, Err(WebError::ResponseTooLarge { .. })));
    }

    /// 校验 egress proxy 403 阻断会返回 TS 兼容 JSON 错误，而不是普通 HTTP 状态错误。
    #[test]
    fn fetch_egress_proxy_block_returns_legacy_json_error() {
        let url = one_shot_server(
            "HTTP/1.0 403 Forbidden\r\nX-Proxy-Error: blocked-by-allowlist\r\n\r\nblocked"
                .to_string(),
        );
        let result = HttpFetcher::new().fetch_resolved_url(url, Duration::from_secs(2), 1024, 2);
        let Err(WebError::EgressBlocked { domain }) = result else {
            panic!("expected egress blocked error");
        };
        assert_eq!(domain, "127.0.0.1");

        let message = WebError::EgressBlocked { domain }.to_string();
        let value: serde_json::Value = serde_json::from_str(&message).unwrap();
        assert_eq!(value["error_type"], "EGRESS_BLOCKED");
        assert_eq!(value["domain"], "127.0.0.1");
        assert_eq!(
            value["message"],
            "Access to 127.0.0.1 is blocked by the network egress proxy."
        );
    }

    /// 校验 HTTPS URL 可以被解析到 TLS client 路径。
    #[test]
    fn fetch_uses_tls_client_for_https() {
        let result = HttpFetcher::new().fetch(request("https://example.test/".to_string()));
        assert!(matches!(
            result,
            Err(WebError::TlsUnavailable { .. } | WebError::Io { .. } | WebError::TimedOut)
        ));
    }

    /// 校验公开 WebFetch 入口会先把 HTTP 升级为 HTTPS。
    #[test]
    fn fetch_upgrades_http_to_https_like_legacy_ts() {
        assert_eq!(
            super::upgrade_http_url_to_https("http://example.com/a?b=1"),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            super::upgrade_http_url_to_https("https://example.com/a?b=1"),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            super::upgrade_http_url_to_https("http://127.0.0.1:8080/a?b=1"),
            "http://127.0.0.1:8080/a?b=1"
        );
    }

    /// 校验明文 HTTP 请求头包含 TS WebFetch 使用的 Accept 和公开 agent 前缀。
    #[test]
    fn fetch_once_sends_ts_webfetch_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0_u8; 2048];
            let size = stream.read(&mut buffer).unwrap();
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n<h1>ok</h1>")
                .unwrap();
            String::from_utf8_lossy(&buffer[..size]).to_string()
        });

        let url = format!("http://{address}/headers");
        let response = HttpFetcher::new()
            .fetch_once(&url, Duration::from_secs(2), 1024)
            .unwrap();
        assert_eq!(response.status_code, 200);

        let request = handle.join().unwrap();
        assert!(request.contains("Accept: text/markdown, text/html, */*"));
        assert!(request.contains("User-Agent: Poem-User ("));
    }

    /// 校验 URL_CACHE 使用原始 URL 作为 key，而不是 HTTP 升级后的 URL。
    #[test]
    fn fetch_url_cache_uses_original_url_key_like_legacy_ts() {
        let original_url = "http://example.com/cache-key".to_string();
        let cached = WebFetchResponse {
            status_code: 200,
            headers: "content-type: text/html".to_string(),
            body: "cached body".to_string(),
            sanitized_text: "cached body".to_string(),
            markdown: "cached markdown".to_string(),
            redirect: None,
            preflight_warning: None,
        };
        {
            let mut cache = super::url_cache().lock().unwrap();
            cache.clear();
            cache.insert(
                original_url.clone(),
                cached.clone(),
                cached.markdown.len(),
                Instant::now(),
            );
        }

        let response = HttpFetcher::new().fetch(request(original_url)).unwrap();
        assert_eq!(response, cached);

        super::url_cache().lock().unwrap().clear();
    }

    /// 校验 DOMAIN_CHECK_CACHE 使用 TS 语义：allowed 才缓存，blocked 不缓存。
    #[test]
    fn domain_check_cache_caches_allowed_but_not_blocked_like_legacy_ts() {
        super::domain_check_cache().lock().unwrap().clear();
        let (allowed_endpoint, allowed_requests) = request_recording_server(vec![
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"can_fetch\":true}"
                .to_string(),
        ]);
        let allowed_config = WebFetchPreflightConfig {
            domain_info_endpoint: allowed_endpoint,
            ..WebFetchPreflightConfig::default()
        };

        assert_eq!(
            HttpFetcher::new()
                .check_domain_blocklist_with_config("example.com", &allowed_config)
                .unwrap(),
            DomainCheckResult::Allowed
        );
        assert_eq!(
            HttpFetcher::new()
                .check_domain_blocklist_with_config("example.com", &allowed_config)
                .unwrap(),
            DomainCheckResult::Allowed
        );
        let allowed_requests = allowed_requests.lock().unwrap();
        assert_eq!(allowed_requests.len(), 1);
        assert!(allowed_requests[0].contains("GET /domain_info?domain=example.com HTTP/1.0"));
        drop(allowed_requests);
        super::domain_check_cache().lock().unwrap().clear();

        let (blocked_endpoint, blocked_requests) = request_recording_server(vec![
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"can_fetch\":false}"
                .to_string(),
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"can_fetch\":false}"
                .to_string(),
        ]);
        let blocked_config = WebFetchPreflightConfig {
            domain_info_endpoint: blocked_endpoint,
            ..WebFetchPreflightConfig::default()
        };

        assert_eq!(
            HttpFetcher::new()
                .check_domain_blocklist_with_config("blocked.example", &blocked_config)
                .unwrap(),
            DomainCheckResult::Blocked
        );
        assert_eq!(
            HttpFetcher::new()
                .check_domain_blocklist_with_config("blocked.example", &blocked_config)
                .unwrap(),
            DomainCheckResult::Blocked
        );
        assert_eq!(blocked_requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn domain_check_missing_or_invalid_verdict_is_not_blocked() {
        for (index, body) in ["{}", "{\"can_fetch\":null}", "{\"can_fetch\":\"false\"}"]
            .iter()
            .enumerate()
        {
            let (endpoint, _) = request_recording_server(vec![format!(
                "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{body}"
            )]);
            let config = WebFetchPreflightConfig {
                domain_info_endpoint: endpoint,
                ..Default::default()
            };
            assert_eq!(
                HttpFetcher::new()
                    .check_domain_blocklist_with_config(
                        &format!("invalid-verdict-{index}.example.test"),
                        &config
                    )
                    .unwrap(),
                DomainCheckResult::CheckFailed
            );
        }
    }

    #[test]
    fn domain_check_allows_loopback_without_preflight_request() {
        super::domain_check_cache().lock().unwrap().clear();
        let (endpoint, requests) = request_recording_server(vec![
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"can_fetch\":false}"
                .to_string(),
        ]);
        let config = WebFetchPreflightConfig {
            domain_info_endpoint: endpoint,
            timeout: Duration::from_secs(2),
            ..WebFetchPreflightConfig::default()
        };

        assert_eq!(
            HttpFetcher::new()
                .check_domain_blocklist_with_config("127.0.0.1", &config)
                .unwrap(),
            DomainCheckResult::Allowed
        );
        assert!(requests.lock().unwrap().is_empty());
    }

    /// 校验 domain_info 请求异常按 TS catch 分支归一为 check_failed。
    #[test]
    fn domain_check_request_error_returns_check_failed_like_legacy_ts() {
        super::domain_check_cache().lock().unwrap().clear();
        let config = WebFetchPreflightConfig {
            domain_info_endpoint: "http://127.0.0.1:1/domain_info".to_string(),
            timeout: Duration::from_millis(100),
            ..WebFetchPreflightConfig::default()
        };

        assert_eq!(
            HttpFetcher::new()
                .check_domain_blocklist_with_config("io-error.example", &config)
                .unwrap(),
            DomainCheckResult::CheckFailed
        );
    }

    /// 校验 DOMAIN_CHECK_CACHE 的 5 分钟 TTL 和 128 项 LRU 上限。
    #[test]
    fn domain_check_cache_uses_legacy_ttl_and_max_entries() {
        let now = Instant::now();
        let mut cache = DomainCheckCache::new(128, Duration::from_secs(5 * 60));
        cache.insert_allowed("a.example".to_string(), now);
        assert!(cache.has_allowed("a.example", now + Duration::from_secs(60)));
        assert!(!cache.has_allowed("a.example", now + Duration::from_secs(5 * 60)));

        for index in 0..128 {
            cache.insert_allowed(format!("domain-{index}.example"), now);
        }
        assert_eq!(cache.len(), 128);
        assert!(cache.has_allowed("domain-0.example", now + Duration::from_secs(1)));
        cache.insert_allowed(
            "domain-128.example".to_string(),
            now + Duration::from_secs(2),
        );

        assert_eq!(cache.len(), 128);
        assert!(cache.has_allowed("domain-0.example", now + Duration::from_secs(3)));
        assert!(!cache.has_allowed("domain-1.example", now + Duration::from_secs(3)));
        assert!(cache.has_allowed("domain-128.example", now + Duration::from_secs(3)));
    }

    /// 校验 skipWebFetchPreflight 分支不会访问 domain_info endpoint。
    #[test]
    fn fetch_with_preflight_skip_does_not_call_domain_info_like_legacy_ts() {
        super::domain_check_cache().lock().unwrap().clear();
        let (endpoint, requests) = request_recording_server(vec![
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"can_fetch\":false}"
                .to_string(),
        ]);
        let config = WebFetchPreflightConfig {
            skip_web_fetch_preflight: true,
            domain_info_endpoint: endpoint,
            timeout: Duration::from_secs(2),
            ..Default::default()
        };

        let result = HttpFetcher::new().fetch_with_preflight(
            request("https://example.test/preflight-skip".to_string()),
            config,
        );
        assert!(matches!(
            result,
            Err(WebError::TlsUnavailable { .. } | WebError::Io { .. } | WebError::TimedOut)
        ));
        assert!(requests.lock().unwrap().is_empty());
    }

    /// 校验 WebFetch URL_CACHE 的 15 分钟 TTL 和 LRU 淘汰语义。
    #[test]
    fn web_fetch_url_cache_expires_after_ttl_and_evicts_lru_entries() {
        let now = Instant::now();
        let mut cache = WebFetchUrlCache::new(10, Duration::from_secs(15 * 60));
        cache.insert("https://a.example/".to_string(), response("a"), 5, now);
        cache.insert("https://b.example/".to_string(), response("b"), 5, now);

        assert_eq!(
            cache
                .get("https://a.example/", now + Duration::from_secs(60))
                .unwrap()
                .markdown,
            "a"
        );
        cache.insert(
            "https://c.example/".to_string(),
            response("c"),
            5,
            now + Duration::from_secs(61),
        );

        assert!(
            cache
                .get("https://b.example/", now + Duration::from_secs(62))
                .is_none()
        );
        assert!(
            cache
                .get("https://a.example/", now + Duration::from_secs(62))
                .is_some()
        );
        assert!(
            cache
                .get("https://c.example/", now + Duration::from_secs(62))
                .is_some()
        );

        let expired = cache.get("https://a.example/", now + Duration::from_secs(15 * 60));
        assert!(expired.is_none());
    }

    fn response(markdown: &str) -> WebFetchResponse {
        WebFetchResponse {
            status_code: 200,
            headers: String::new(),
            body: markdown.to_string(),
            sanitized_text: markdown.to_string(),
            markdown: markdown.to_string(),
            redirect: None,
            preflight_warning: None,
        }
    }

    #[test]
    fn reported_tool_failures_local_fallback_preserves_network_denials() {
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::DenyAll)
            .with_enforcement(true);
        let denied = HttpFetcher::new()
            .with_network_guard(guard)
            .fetch_with_local_preflight_fallback(
                "https://example.com/denied".into(),
                "https://example.com/denied".into(),
                Duration::from_millis(50),
                1024,
                2,
            );
        assert!(matches!(denied, Err(crate::WebError::EgressBlocked { .. })));
        let private = HttpFetcher::new().fetch_with_local_preflight_fallback(
            "http://127.0.0.1:1/private".into(),
            "http://127.0.0.1:1/private".into(),
            Duration::from_millis(50),
            1024,
            2,
        );
        assert!(matches!(
            private,
            Err(crate::WebError::EgressBlocked { .. })
        ));
    }

    #[test]
    fn reported_tool_failures_preflight_keeps_blocked_verdicts_and_strict_mode() {
        let (blocked, _) = request_recording_server(vec![
            "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"can_fetch\":false}".into(),
        ]);
        let config = WebFetchPreflightConfig {
            domain_info_endpoint: blocked,
            allow_local_fallback: true,
            ..Default::default()
        };
        let result = HttpFetcher::new().fetch_with_preflight(
            request("https://reported-blocked.example.test/page".into()),
            config,
        );
        assert!(matches!(result, Err(crate::WebError::DomainBlocked { .. })));

        let (unavailable, _) = request_recording_server(vec![
            "HTTP/1.0 503 Unavailable\r\n\r\nunavailable".into(),
            "HTTP/1.0 503 Unavailable\r\n\r\nunavailable".into(),
        ]);
        let mut config = WebFetchPreflightConfig {
            domain_info_endpoint: unavailable,
            ..Default::default()
        };
        let result = HttpFetcher::new().fetch_with_preflight(
            request("https://reported-strict.example.test/page".into()),
            config.clone(),
        );
        assert!(matches!(
            result,
            Err(crate::WebError::DomainCheckFailed { .. })
        ));
        config.allow_local_fallback = true;
        let result = HttpFetcher::new().fetch_with_preflight(
            request("http://169.254.169.254/reported-private".into()),
            config,
        );
        assert!(matches!(result, Err(crate::WebError::EgressBlocked { .. })));
    }

    #[test]
    fn reported_tool_failures_local_fallback_returns_and_caches_warning() {
        let (url, _requests) = request_recording_server(vec![
            "HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n<h1>Verified page</h1>".into(),
        ]);
        let guard = poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
            .with_loopback_for_tests();
        let response = HttpFetcher::new()
            .with_network_guard(guard)
            .fetch_with_local_preflight_fallback(
                url.clone(),
                url.clone(),
                Duration::from_secs(2),
                1024,
                2,
            )
            .unwrap();
        assert!(response.markdown.contains("Verified page"));
        assert!(
            response
                .preflight_warning
                .as_deref()
                .unwrap()
                .contains("no domain reputation verdict")
        );
        assert!(
            super::url_cache()
                .lock()
                .unwrap()
                .get(&url, Instant::now())
                .unwrap()
                .preflight_warning
                .is_some()
        );
    }
}
