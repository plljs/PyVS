use crate::WebError;
use poem_i18n::t;
use poem_protocol::{OutboundAuditChannel, OutboundAuditEvent, record_outbound_audit};
use poem_sandbox::NetworkGuard;

/// 搜索文档。
///
/// 文档用于静态搜索 provider 和后续真实搜索 provider 的统一数据形状。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchDocument {
    /// 标题。
    pub title: String,
    /// URL。
    pub url: String,
    /// 摘要。
    pub snippet: String,
}

/// 搜索结果。
///
/// 结果包含排序分数和文档。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    /// 相关性分数。
    pub score: usize,
    /// 命中文档。
    pub document: SearchDocument,
}

/// 搜索 provider。
///
/// 该 trait 让 WebSearch 可替换为真实 provider 或测试 provider。
/// `Send + Sync` bounds 使 provider 可以跨线程传递，支持并行工具执行。
pub trait SearchProvider: Send + Sync {
    /// 执行搜索。
    ///
    /// `query` 是查询文本；`limit` 是最大结果数。
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError>;
}

/// 未配置搜索 provider。
///
/// 生产默认路径使用该 provider fail-closed，避免把离线 fixture 当作真实 WebSearch。
#[derive(Debug, Clone, Default)]
pub struct UnconfiguredSearchProvider;

impl SearchProvider for UnconfiguredSearchProvider {
    /// 未配置时 fail-closed，避免与真实“无结果”混淆。
    fn search(&self, _query: &str, _limit: usize) -> Result<Vec<SearchResult>, WebError> {
        Err(WebError::InvalidInput {
            reason: t("web.searchProviderNotConfigured").to_string(),
        })
    }
}

/// 静态搜索 provider。
///
/// 该 provider 在内存文档集合上执行字面量搜索，便于离线验收。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StaticSearchProvider {
    /// 文档集合。
    pub documents: Vec<SearchDocument>,
}

impl SearchProvider for StaticSearchProvider {
    /// 执行静态搜索。
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        let query = query.to_lowercase();
        let mut results = self
            .documents
            .iter()
            .filter_map(|document| {
                let haystack = format!("{} {}", document.title, document.snippet).to_lowercase();
                haystack.find(&query).map(|position| SearchResult {
                    score: usize::MAX - position,
                    document: document.clone(),
                })
            })
            .collect::<Vec<_>>();
        results.sort_by(|left, right| right.score.cmp(&left.score));
        results.truncate(limit);
        Ok(results)
    }
}

/// HTTP 搜索 provider。
///
/// 该 provider 通过 HTTP 请求外部搜索引擎。
/// 支持 Bing、Google 等搜索 API，通过 JSON 响应解析结果。
#[derive(Debug, Clone)]
pub struct HttpSearchProvider {
    /// 搜索 API 端点。
    pub endpoint: String,
    /// API 密钥（可选）。
    pub api_key: Option<String>,
    network_guard: Option<NetworkGuard>,
}

fn build_search_url(endpoint: &str, query: &str, limit: usize) -> String {
    let separator = if endpoint.contains('?') { '&' } else { '?' };
    format!(
        "{}{}q={}&limit={}",
        endpoint,
        separator,
        urlencoding::encode(query),
        limit
    )
}

impl HttpSearchProvider {
    /// 创建 HTTP 搜索 provider。
    ///
    /// `endpoint` 是搜索 API 端点 URL。
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            api_key: None,
            network_guard: None,
        }
    }

    /// 设置 API 密钥。
    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

impl SearchProvider for HttpSearchProvider {
    /// 执行 HTTP 搜索。
    ///
    /// 通过 ureq 发送 GET 请求到搜索 API 端点，解析 JSON 响应。
    /// 支持通用的 JSON 响应格式，提取 title、url、snippet 字段。
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        if !self.endpoint.starts_with("http://") && !self.endpoint.starts_with("https://") {
            return Err(WebError::InvalidInput {
                reason: "WebSearch HTTP provider endpoint 必须以 http:// 或 https:// 开头"
                    .to_string(),
            });
        }
        // 在构造请求 URL 前对用户控制的查询文本进行编码。
        // 同时保留端点中已有的查询参数。
        let url = build_search_url(&self.endpoint, query, limit);
        check_search_url(self.network_guard.as_ref(), &url)?;
        let agent = search_agent();
        let mut request = agent.get(&url);

        if let Some(ref key) = self.api_key {
            request = request.header("Authorization", &format!("Bearer {}", key));
        }

        let mut response = request
            .call()
            .map_err(|error| map_search_transport_error("Search provider", error))?;

        let body: serde_json::Value = response
            .body_mut()
            .read_json()
            .map_err(|error| map_search_transport_error("Search response", error))?;

        // 尝试从 results 数组中提取搜索结果
        let results_array = body.get("results").and_then(|r| r.as_array()).or_else(|| {
            body.get("webPages")
                .and_then(|w| w.get("value"))
                .and_then(|v| v.as_array())
        });

        let Some(items) = results_array else {
            return Err(WebError::InvalidInput {
                reason: t("web.searchResponseMissingResults").to_string(),
            });
        };

        Ok(items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let title = item
                    .get("title")
                    .and_then(|t| t.as_str())
                    .unwrap_or("无标题")
                    .to_string();
                let url = item
                    .get("url")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string();
                let snippet = item
                    .get("snippet")
                    .or_else(|| item.get("description"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();

                if url.is_empty() {
                    return None;
                }

                Some(SearchResult {
                    score: limit.saturating_sub(i),
                    document: SearchDocument {
                        title,
                        url,
                        snippet,
                    },
                })
            })
            .collect())
    }
}

/// DuckDuckGo Lite 搜索 provider。
///
/// 使用 DuckDuckGo Lite HTML 搜索页面，无需 API 密钥，开箱即用。
/// 通过 HTML 解析提取搜索结果链接和摘要。
#[derive(Debug, Clone, Default)]
pub struct DuckDuckGoLiteSearchProvider {
    network_guard: Option<NetworkGuard>,
}

impl DuckDuckGoLiteSearchProvider {
    /// DuckDuckGo Lite 搜索端点。
    const ENDPOINT: &'static str = "https://lite.duckduckgo.com/lite/";

    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

impl SearchProvider for DuckDuckGoLiteSearchProvider {
    /// 执行 DuckDuckGo Lite 搜索。
    ///
    /// 通过 POST 请求 DuckDuckGo Lite，解析 HTML 响应提取搜索结果。
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        let body = format!("q={}", urlencoding::encode(query));

        check_search_url(self.network_guard.as_ref(), Self::ENDPOINT)?;
        let agent = search_agent();
        let response = agent
            .post(Self::ENDPOINT)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("User-Agent", "Mozilla/5.0 (compatible; PoemAI/1.0)")
            .send(body.as_bytes())
            .map_err(|error| map_search_transport_error("DuckDuckGo Lite", error));
        record_outbound_audit(
            OutboundAuditEvent::new(
                OutboundAuditChannel::Web,
                "search",
                Self::ENDPOINT,
                if response.is_ok() { "success" } else { "error" },
            )
            .with_transport("https"),
        );
        let mut response = response?;

        let html = response
            .body_mut()
            .read_to_string()
            .map_err(|error| map_search_transport_error("Search response", error))?;

        // 解析 HTML 提取搜索结果
        self.parse_duckduckgo_lite_html(&html, limit)
    }
}

impl DuckDuckGoLiteSearchProvider {
    /// 解析 DuckDuckGo Lite HTML 页面提取搜索结果。
    ///
    /// DuckDuckGo Lite 使用简单的表格布局，搜索结果位于 `<a class="result-link">` 中。
    fn parse_duckduckgo_lite_html(
        &self,
        html: &str,
        limit: usize,
    ) -> Result<Vec<SearchResult>, WebError> {
        let mut results: Vec<SearchResult> = Vec::new();

        // DuckDuckGo Lite 的搜索结果格式：
        // <a class="result-link" href="...">标题</a>
        // 后面跟着摘要文本
        // 使用简单的字符串匹配提取结果

        let mut pos = 0;
        while pos < html.len() && results.len() < limit {
            // 查找 result-link
            let Some(link_start) = html[pos..].find("class=\"result-link\"") else {
                break;
            };
            let link_pos = pos + link_start;

            // 查找 href
            let Some(href_start) = html[link_pos..].find("href=\"") else {
                pos = link_pos + 20;
                continue;
            };
            let href_pos = link_pos + href_start + 6;

            // 提取 URL
            let Some(href_end) = html[href_pos..].find('"') else {
                pos = href_pos;
                continue;
            };
            let href_end_pos = href_pos.saturating_add(href_end);
            if href_end_pos > html.len() {
                break;
            }
            let url = &html[href_pos..href_end_pos];

            // 跳过 DuckDuckGo 内部链接（重定向页）
            if url.contains("duckduckgo.com") && !url.contains("uddg=") {
                // 检查是否有 uddg 参数（真实 URL）
                if let Some(uddg_start) = url.find("uddg=") {
                    let real_url_start = uddg_start + 5;
                    if let Some(real_url_end) = html[real_url_start..].find('&') {
                        let encoded_url = &html[real_url_start..real_url_start + real_url_end];
                        let url = urlencoding::decode(encoded_url)
                            .map_err(|_| WebError::InvalidInput {
                                reason: t("web.urlDecodeFailed").to_string(),
                            })?
                            .to_string();
                        if !url.is_empty() && url.starts_with("http") {
                            // 提取标题
                            let title_start = href_end_pos.saturating_add(2);
                            let title = if let Some(title_end) = html
                                .get(title_start..)
                                .and_then(|remaining| remaining.find("</a>"))
                            {
                                html[title_start..title_start + title_end]
                                    .trim()
                                    .to_string()
                            } else {
                                t("web.untitled").to_string()
                            };

                            results.push(SearchResult {
                                score: limit.saturating_sub(results.len()),
                                document: SearchDocument {
                                    title,
                                    url,
                                    snippet: String::new(),
                                },
                            });
                        }
                    }
                }
                pos = href_end_pos.saturating_add(1);
                continue;
            }

            // 直接链接（非 DuckDuckGo 重定向）
            if url.starts_with("http") {
                // 提取标题
                let title_start = href_end_pos.saturating_add(2);
                let title_end = html
                    .get(title_start..)
                    .and_then(|remaining| remaining.find("</a>"));
                let title = if let Some(title_end) = title_end {
                    html[title_start..title_start + title_end]
                        .trim()
                        .to_string()
                } else {
                    t("web.untitled").to_string()
                };

                // 尝试提取摘要（在链接后面的文本中）
                let snippet_start = title_start
                    .saturating_add(title_end.unwrap_or(0))
                    .saturating_add(4);
                let snippet_end = html
                    .get(snippet_start..)
                    .and_then(|remaining| remaining.find('<'));
                let snippet = if let Some(snippet_end) = snippet_end {
                    html[snippet_start..snippet_start + snippet_end]
                        .trim()
                        .chars()
                        .take(200)
                        .collect::<String>()
                } else {
                    String::new()
                };

                results.push(SearchResult {
                    score: limit.saturating_sub(results.len()),
                    document: SearchDocument {
                        title,
                        url: url.to_string(),
                        snippet,
                    },
                });
            }

            pos = href_end_pos.saturating_add(1);
        }

        Ok(results)
    }
}

/// DuckDuckGo Instant Answer API 搜索 provider。
///
/// 使用 DuckDuckGo Instant Answer API（JSON 格式），比 HTML 解析更稳定。
/// 返回即时答案（定义/摘要）和相关主题链接。
/// 无需 API 密钥，开箱即用。
#[derive(Debug, Clone, Default)]
pub struct DuckDuckGoInstantAnswerProvider {
    network_guard: Option<NetworkGuard>,
}

impl DuckDuckGoInstantAnswerProvider {
    /// DuckDuckGo Instant Answer API 端点。
    const ENDPOINT: &'static str = "https://api.duckduckgo.com/";

    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

impl SearchProvider for DuckDuckGoInstantAnswerProvider {
    /// 执行 DuckDuckGo Instant Answer 搜索。
    ///
    /// 通过 GET 请求 DuckDuckGo API（format=json），解析 JSON 响应提取搜索结果。
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        let url = format!(
            "{}?q={}&format=json&no_html=1&skip_disambig=1",
            Self::ENDPOINT,
            urlencoding::encode(query)
        );
        check_search_url(self.network_guard.as_ref(), &url)?;
        let agent = search_agent();
        let mut response = agent
            .get(&url)
            .header("User-Agent", "PoemAI/1.0 (WebSearch)")
            .call()
            .map_err(|error| map_search_transport_error("DuckDuckGo Instant Answer", error))?;

        let json: serde_json::Value = response
            .body_mut()
            .read_json()
            .map_err(|error| map_search_transport_error("Search response", error))?;

        let mut results: Vec<SearchResult> = Vec::new();

        // 提取抽象（即时答案）
        if let Some(abstract_text) = json.get("Abstract").and_then(|v| v.as_str()) {
            if !abstract_text.is_empty() {
                let abstract_url = json
                    .get("AbstractURL")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let abstract_source = json
                    .get("AbstractSource")
                    .and_then(|v| v.as_str())
                    .unwrap_or("DuckDuckGo");
                if !abstract_url.is_empty() {
                    results.push(SearchResult {
                        score: limit,
                        document: SearchDocument {
                            title: abstract_source.to_string(),
                            url: abstract_url.to_string(),
                            snippet: abstract_text.chars().take(200).collect(),
                        },
                    });
                }
            }
        }

        // 提取相关主题
        if let Some(related_topics) = json.get("RelatedTopics").and_then(|v| v.as_array()) {
            for topic in related_topics {
                if results.len() >= limit {
                    break;
                }

                // 直接主题（有 text 和 FirstURL）
                if let (Some(text), Some(url)) = (
                    topic.get("Text").and_then(|v| v.as_str()),
                    topic.get("FirstURL").and_then(|v| v.as_str()),
                ) {
                    if !text.is_empty() && !url.is_empty() && url.starts_with("http") {
                        // 从文本提取标题（第一个破折号或句号之前的部分）
                        let title = text
                            .split(" - ")
                            .next()
                            .unwrap_or(text)
                            .chars()
                            .take(80)
                            .collect::<String>();
                        results.push(SearchResult {
                            score: limit.saturating_sub(results.len()),
                            document: SearchDocument {
                                title,
                                url: url.to_string(),
                                snippet: text.chars().take(200).collect(),
                            },
                        });
                        continue;
                    }
                }

                // 嵌套主题（Topics 数组）
                if let Some(sub_topics) = topic.get("Topics").and_then(|v| v.as_array()) {
                    for sub_topic in sub_topics {
                        if results.len() >= limit {
                            break;
                        }
                        if let (Some(text), Some(url)) = (
                            sub_topic.get("Text").and_then(|v| v.as_str()),
                            sub_topic.get("FirstURL").and_then(|v| v.as_str()),
                        ) {
                            if !text.is_empty() && !url.is_empty() && url.starts_with("http") {
                                let title = text
                                    .split(" - ")
                                    .next()
                                    .unwrap_or(text)
                                    .chars()
                                    .take(80)
                                    .collect::<String>();
                                results.push(SearchResult {
                                    score: limit.saturating_sub(results.len()),
                                    document: SearchDocument {
                                        title,
                                        url: url.to_string(),
                                        snippet: text.chars().take(200).collect(),
                                    },
                                });
                            }
                        }
                    }
                }
            }
        }

        // 提取 Infobox 链接
        if let Some(infobox) = json.get("Infobox") {
            if let Some(content) = infobox.get("content").and_then(|v| v.as_array()) {
                for item in content {
                    if results.len() >= limit {
                        break;
                    }
                    if let (Some(label), Some(value)) = (
                        item.get("label").and_then(|v| v.as_str()),
                        item.get("value").and_then(|v| v.as_str()),
                    ) {
                        if value.starts_with("http") {
                            results.push(SearchResult {
                                score: limit.saturating_sub(results.len()),
                                document: SearchDocument {
                                    title: label.to_string(),
                                    url: value.to_string(),
                                    snippet: String::new(),
                                },
                            });
                        }
                    }
                }
            }
        }

        if results.is_empty() {
            return Err(WebError::InvalidInput {
                reason: t("web.duckDuckGoNoResults").to_string(),
            });
        }

        Ok(results)
    }
}

/// SearXNG 搜索 provider。
///
/// 使用自托管或公共 SearXNG 实例作为搜索后端。
/// SearXNG 是一个隐私友好的元搜索引擎，聚合 Google/Bing/DuckDuckGo 等结果。
/// 需要提供 SearXNG 实例的 URL。
#[derive(Debug, Clone)]
pub struct SearXngProvider {
    /// SearXNG 实例 URL（如 https://searx.be）。
    pub instance_url: String,
    network_guard: Option<NetworkGuard>,
}

impl SearXngProvider {
    /// 创建 SearXNG 搜索 provider。
    pub fn new(instance_url: impl Into<String>) -> Self {
        Self {
            instance_url: instance_url.into(),
            network_guard: None,
        }
    }

    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }
}

impl SearchProvider for SearXngProvider {
    /// 执行 SearXNG 搜索。
    ///
    /// 通过 GET 请求 SearXNG 实例的 JSON API，解析搜索结果。
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        let url = format!(
            "{}/search?q={}&format=json&limit={}",
            self.instance_url.trim_end_matches('/'),
            urlencoding::encode(query),
            limit
        );
        check_search_url(self.network_guard.as_ref(), &url)?;
        let agent = search_agent();
        let mut response = agent
            .get(&url)
            .header("User-Agent", "PoemAI/1.0 (WebSearch)")
            .call()
            .map_err(|error| map_search_transport_error("SearXNG", error))?;

        let json: serde_json::Value = response
            .body_mut()
            .read_json()
            .map_err(|error| map_search_transport_error("Search response", error))?;

        let results: Vec<SearchResult> = json
            .get("results")
            .and_then(|r| r.as_array())
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        let title = item
                            .get("title")
                            .and_then(|t| t.as_str())
                            .unwrap_or("无标题")
                            .to_string();
                        let url = item
                            .get("url")
                            .and_then(|u| u.as_str())
                            .unwrap_or("")
                            .to_string();
                        let snippet = item
                            .get("content")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();

                        if url.is_empty() || !url.starts_with("http") {
                            return None;
                        }

                        Some(SearchResult {
                            score: limit.saturating_sub(i),
                            document: SearchDocument {
                                title,
                                url,
                                snippet,
                            },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        if results.is_empty() {
            return Err(WebError::InvalidInput {
                reason: t("web.searxngNoResults").to_string(),
            });
        }

        Ok(results)
    }
}

/// An RSS search source independent of DuckDuckGo's API and bot challenge pages.
#[derive(Debug, Clone, Default)]
pub struct BingRssSearchProvider {
    network_guard: Option<NetworkGuard>,
}

impl BingRssSearchProvider {
    fn checked_redirect_url(&self, location: &str) -> Result<String, WebError> {
        let parsed = crate::ParsedUrl::parse(location)?;
        let host = parsed.host.to_ascii_lowercase();
        if parsed.scheme != "https"
            || parsed.port != 443
            || !(host == "bing.com" || host.ends_with(".bing.com"))
        {
            return Err(WebError::EgressBlocked { domain: host });
        }
        check_search_url(self.network_guard.as_ref(), location)?;
        Ok(location.to_string())
    }

    fn parse_feed(source: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        #[derive(serde::Deserialize)]
        struct Feed {
            channel: Channel,
        }
        #[derive(serde::Deserialize)]
        struct Channel {
            #[serde(default)]
            item: Vec<Item>,
        }
        #[derive(serde::Deserialize)]
        struct Item {
            #[serde(default)]
            title: String,
            #[serde(default)]
            link: String,
            #[serde(default)]
            description: String,
        }
        let feed: Feed =
            quick_xml::de::from_str(source).map_err(|error| WebError::InvalidInput {
                reason: format!("Bing returned an invalid RSS search response: {error}"),
            })?;
        Ok(feed
            .channel
            .item
            .into_iter()
            .filter(|item| crate::ParsedUrl::parse(&item.link).is_ok())
            .take(limit)
            .enumerate()
            .map(|(index, item)| SearchResult {
                score: limit.saturating_sub(index),
                document: SearchDocument {
                    title: crate::sanitize_html(&item.title),
                    url: item.link,
                    snippet: crate::sanitize_html(&item.description),
                },
            })
            .collect())
    }
}

impl SearchProvider for BingRssSearchProvider {
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        let mut url = format!(
            "https://www.bing.com/search?format=rss&q={}",
            urlencoding::encode(query)
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        let agent = search_agent();
        for redirects in 0..=3 {
            check_search_url(self.network_guard.as_ref(), &url)?;
            let remaining = deadline
                .checked_duration_since(std::time::Instant::now())
                .ok_or(WebError::TimedOut)?;
            let mut response = agent
                .get(&url)
                .config()
                .timeout_global(Some(remaining))
                .build()
                .header("User-Agent", "PoemAI/1.0 (WebSearch)")
                .call()
                .map_err(|error| map_search_transport_error("Bing RSS", error))?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if redirects == 3 {
                    return Err(WebError::RedirectLimit { max_redirects: 3 });
                }
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| WebError::HttpStatus {
                        status_code: status,
                        reason: "Bing RSS redirect has no valid Location".into(),
                    })?;
                // Regional Bing redirects are common. Validate each host rather
                // than turning on automatic redirects outside the network guard.
                url = self.checked_redirect_url(location)?;
                continue;
            }
            if status != 200 {
                return Err(WebError::HttpStatus {
                    status_code: status,
                    reason: "Bing RSS search response".into(),
                });
            }
            let body = response
                .body_mut()
                .with_config()
                .limit(1024 * 1024)
                .read_to_string()
                .map_err(|error| map_search_transport_error("Bing RSS response", error))?;
            return Self::parse_feed(&body, limit);
        }
        Err(WebError::RedirectLimit { max_redirects: 3 })
    }
}

/// 组合搜索 provider。
///
/// 按顺序尝试多个 provider，第一个成功即返回。
/// 用于实现回退策略（如 Instant Answer → Lite → SearXNG）。
pub struct FallbackSearchProvider {
    /// provider 列表，按优先级排序。
    pub providers: Vec<Box<dyn SearchProvider>>,
}

impl std::fmt::Debug for FallbackSearchProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FallbackSearchProvider")
            .field("provider_count", &self.providers.len())
            .finish()
    }
}

impl FallbackSearchProvider {
    /// 创建组合搜索 provider。
    pub fn new(providers: Vec<Box<dyn SearchProvider>>) -> Self {
        Self { providers }
    }

    /// Prefer full web results, with an independent host when DuckDuckGo is unavailable.
    pub fn default_chain() -> Self {
        Self {
            providers: vec![
                Box::new(DuckDuckGoLiteSearchProvider::new()),
                Box::new(BingRssSearchProvider::default()),
                Box::new(DuckDuckGoInstantAnswerProvider::new()),
            ],
        }
    }

    pub fn default_chain_with_network_guard(network_guard: NetworkGuard) -> Self {
        Self {
            providers: vec![
                Box::new(
                    DuckDuckGoLiteSearchProvider::new().with_network_guard(network_guard.clone()),
                ),
                Box::new(BingRssSearchProvider {
                    network_guard: Some(network_guard.clone()),
                }),
                Box::new(DuckDuckGoInstantAnswerProvider::new().with_network_guard(network_guard)),
            ],
        }
    }
}

impl SearchProvider for FallbackSearchProvider {
    /// 按顺序尝试 provider，第一个成功即返回。
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        let mut last_error = None;
        for provider in &self.providers {
            match provider.search(query, limit) {
                Ok(results) if !results.is_empty() => return Ok(results),
                Ok(_) => continue,
                Err(e) => {
                    last_error = Some(e);
                    continue;
                }
            }
        }
        Err(last_error.unwrap_or_else(|| WebError::InvalidInput {
            reason: t("web.allSearchProvidersReturnedNoResults").to_string(),
        }))
    }
}

/// URL 编码模块。
///
/// 查询参数必须按 UTF-8 字节进行 percent-encoding；按 Unicode code point
/// 编码会生成非法的 `%4E2D` 形式并导致非 ASCII 查询被服务端截断。
mod urlencoding {
    /// URL 编码字符串。
    pub fn encode(s: &str) -> String {
        let mut output = String::with_capacity(s.len());
        for byte in s.as_bytes() {
            if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
                output.push(*byte as char);
            } else {
                output.push('%');
                output.push_str(&format!("{byte:02X}"));
            }
        }
        output
    }

    /// URL 解码字符串。
    pub fn decode(s: &str) -> Result<String, std::string::FromUtf8Error> {
        let source = s.as_bytes();
        let mut bytes = Vec::with_capacity(source.len());
        let mut i = 0;
        while i < source.len() {
            match source[i] {
                b'%' if i + 2 < source.len() => {
                    let hi = (source[i + 1] as char).to_digit(16);
                    let lo = (source[i + 2] as char).to_digit(16);
                    if let (Some(hi), Some(lo)) = (hi, lo) {
                        bytes.push(((hi << 4) | lo) as u8);
                        i += 3;
                    } else {
                        bytes.push(source[i]);
                        i += 1;
                    }
                }
                b'+' => {
                    bytes.push(b' ');
                    i += 1;
                }
                byte => {
                    bytes.push(byte);
                    i += 1;
                }
            }
        }
        String::from_utf8(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DuckDuckGoInstantAnswerProvider, DuckDuckGoLiteSearchProvider, FallbackSearchProvider,
        HttpSearchProvider, SearXngProvider, SearchDocument, SearchProvider, StaticSearchProvider,
        UnconfiguredSearchProvider,
    };
    use crate::WebError;
    use poem_sandbox::{NetworkGuard, NetworkPermission};

    #[test]
    fn urlencoding_round_trips_utf8_and_reserved_bytes() {
        let encoded = super::urlencoding::encode("中 文&x");
        assert_eq!(encoded, "%E4%B8%AD%20%E6%96%87%26x");
        assert_eq!(super::urlencoding::decode(&encoded).unwrap(), "中 文&x");
    }

    #[test]
    fn urlencoding_decode_never_slices_non_ascii_input() {
        assert_eq!(super::urlencoding::decode("原文+ok").unwrap(), "原文 ok");
    }

    #[test]
    fn http_search_url_encodes_query_and_preserves_existing_parameters() {
        assert_eq!(
            super::build_search_url("https://search.example/api", "a b&c", 5),
            "https://search.example/api?q=a%20b%26c&limit=5"
        );
        assert_eq!(
            super::build_search_url("https://search.example/api?key=1", "rust", 10),
            "https://search.example/api?key=1&q=rust&limit=10"
        );
    }

    fn deny_all_guard() -> NetworkGuard {
        NetworkGuard::new(NetworkPermission::DenyAll).with_enforcement(true)
    }

    /// 校验静态搜索 provider 可排序返回结果。
    #[test]
    fn static_provider_searches_documents() {
        let provider = StaticSearchProvider {
            documents: vec![SearchDocument {
                title: "PoemAI".to_string(),
                url: "http://example.test".to_string(),
                snippet: "Rust migration".to_string(),
            }],
        };
        assert_eq!(provider.search("rust", 10).unwrap().len(), 1);
    }

    #[test]
    fn unconfigured_provider_fails_closed() {
        let provider = UnconfiguredSearchProvider;
        let error = provider.search("rust", 10).unwrap_err();
        assert_eq!(error.error_code(), "0xP000H001");
    }

    #[test]
    fn http_provider_rejects_invalid_endpoint_before_request() {
        let provider = HttpSearchProvider::new("file:///tmp/search");
        let error = provider.search("rust", 10).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("endpoint 必须以 http:// 或 https:// 开头")
        );
    }

    #[test]
    fn duckduckgo_lite_provider_can_parse_html() {
        let provider = DuckDuckGoLiteSearchProvider::new();
        let html = r#"
            <html><body>
            <a class="result-link" href="https://example.com/test">Example Result</a>
            <span class="result-snippet">This is a test snippet</span>
            <a class="result-link" href="https://example.org/another">Another Result</a>
            </body></html>
        "#;
        let results = provider.parse_duckduckgo_lite_html(html, 10).unwrap();
        assert!(!results.is_empty());
        assert!(
            results
                .iter()
                .any(|r| r.document.url == "https://example.com/test")
        );
    }

    #[test]
    fn duckduckgo_lite_provider_has_correct_endpoint() {
        assert_eq!(
            DuckDuckGoLiteSearchProvider::ENDPOINT,
            "https://lite.duckduckgo.com/lite/"
        );
    }

    #[test]
    fn duckduckgo_instant_answer_provider_has_correct_endpoint() {
        assert_eq!(
            DuckDuckGoInstantAnswerProvider::ENDPOINT,
            "https://api.duckduckgo.com/"
        );
    }

    #[test]
    fn searxng_provider_stores_instance_url() {
        let provider = SearXngProvider::new("https://searx.be");
        assert_eq!(provider.instance_url, "https://searx.be");
    }

    #[test]
    fn fallback_search_provider_default_chain_has_providers() {
        let provider = FallbackSearchProvider::default_chain();
        assert_eq!(provider.providers.len(), 3);
    }

    #[test]
    fn fallback_search_provider_debug_shows_count() {
        let provider = FallbackSearchProvider::default_chain();
        let debug = format!("{:?}", provider);
        assert!(debug.contains("provider_count"));
        assert!(debug.contains('3'));
    }

    #[test]
    fn http_provider_obeys_network_guard_before_request() {
        let provider = HttpSearchProvider::new("https://search.example/api")
            .with_network_guard(deny_all_guard());
        assert!(matches!(
            provider.search("rust", 10),
            Err(WebError::EgressBlocked { ref domain }) if domain == "search.example"
        ));
    }

    #[test]
    fn duckduckgo_lite_obeys_network_guard_before_request() {
        let provider = DuckDuckGoLiteSearchProvider::new().with_network_guard(deny_all_guard());
        assert!(matches!(
            provider.search("rust", 10),
            Err(WebError::EgressBlocked { ref domain }) if domain == "lite.duckduckgo.com"
        ));
    }

    #[test]
    fn duckduckgo_instant_obeys_network_guard_before_request() {
        let provider = DuckDuckGoInstantAnswerProvider::new().with_network_guard(deny_all_guard());
        assert!(matches!(
            provider.search("rust", 10),
            Err(WebError::EgressBlocked { ref domain }) if domain == "api.duckduckgo.com"
        ));
    }

    #[test]
    fn searxng_obeys_network_guard_before_request() {
        let provider =
            SearXngProvider::new("https://searx.example").with_network_guard(deny_all_guard());
        assert!(matches!(
            provider.search("rust", 10),
            Err(WebError::EgressBlocked { ref domain }) if domain == "searx.example"
        ));
    }
}

fn check_search_url(network_guard: Option<&NetworkGuard>, url: &str) -> Result<(), WebError> {
    let Some(network_guard) = network_guard else {
        return Ok(());
    };
    network_guard.check_url(url).map_err(|_| {
        let domain = crate::ParsedUrl::parse(url)
            .map(|parsed| parsed.host)
            .unwrap_or_else(|_| url.to_string());
        WebError::EgressBlocked { domain }
    })
}

fn map_search_transport_error(provider: &str, error: ureq::Error) -> WebError {
    match error {
        ureq::Error::StatusCode(status_code) => WebError::HttpStatus {
            status_code,
            reason: format!("{provider} search HTTP response"),
        },
        ureq::Error::Timeout(_) => WebError::TimedOut,
        error => WebError::Io {
            context: format!(
                "{provider} search request failed; check network and proxy connectivity"
            ),
            source: std::io::Error::other(error),
        },
    }
}

fn search_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(crate::web_tls_config())
        // Reserve time for another host before the enclosing tool deadline.
        .timeout_global(Some(std::time::Duration::from_secs(8)))
        .timeout_connect(Some(std::time::Duration::from_secs(4)))
        .max_redirects(0)
        .build()
        .new_agent()
}

#[cfg(test)]
mod reported_transport_regressions {
    use super::*;
    #[test]
    fn reported_tool_failures_tls_and_regional_redirects_keep_network_policy() {
        let agent = search_agent();
        assert_eq!(
            agent.config().tls_config().provider(),
            ureq::tls::TlsProvider::NativeTls
        );
        assert!(!agent.config().tls_config().disable_verification());
        let provider = BingRssSearchProvider::default();
        assert!(
            provider
                .checked_redirect_url("https://cn.bing.com/search?format=rss&q=rust")
                .is_ok()
        );
        for denied in [
            "http://cn.bing.com/search",
            "https://cn.bing.com.evil.test/search",
            "https://127.0.0.1/search",
            "https://cn.bing.com:8443/search",
        ] {
            assert!(provider.checked_redirect_url(denied).is_err());
        }
        let provider = BingRssSearchProvider {
            network_guard: Some(
                NetworkGuard::new(poem_sandbox::NetworkPermission::AllowDomains(vec![
                    "www.bing.com".into(),
                ]))
                .with_enforcement(true),
            ),
        };
        assert!(matches!(
            provider.checked_redirect_url("https://cn.bing.com/search"),
            Err(WebError::EgressBlocked { .. })
        ));
    }
    #[test]
    fn reported_tool_failures_rss_decodes_entities_and_bounds_results() {
        let feed = r#"<rss><channel><item><title>Rust &amp; tools</title><link>https://example.com/a?q=1&amp;b=2</link><description><![CDATA[<b>Useful</b> reference]]></description></item><item><title>bad</title><link>javascript:alert(1)</link></item><item><title>next</title><link>https://example.com/next</link></item></channel></rss>"#;
        let results = BingRssSearchProvider::parse_feed(feed, 1).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].document.title, "Rust & tools");
        assert_eq!(results[0].document.url, "https://example.com/a?q=1&b=2");
        assert!(!results[0].document.snippet.contains("<b>"));
        assert_eq!(BingRssSearchProvider::parse_feed(feed, 8).unwrap().len(), 2);
        assert!(BingRssSearchProvider::parse_feed("<html>challenge</html>", 8).is_err());
    }

    #[test]
    fn reported_tool_failures_timeout_falls_back() {
        struct Timeout;
        impl SearchProvider for Timeout {
            fn search(&self, _: &str, _: usize) -> Result<Vec<SearchResult>, WebError> {
                Err(WebError::TimedOut)
            }
        }
        let fallback = FallbackSearchProvider::new(vec![
            Box::new(Timeout),
            Box::new(StaticSearchProvider {
                documents: vec![SearchDocument {
                    title: "reference".into(),
                    url: "https://example.com".into(),
                    snippet: "reference".into(),
                }],
            }),
        ]);
        assert_eq!(fallback.search("reference", 8).unwrap().len(), 1);
    }
    #[test]
    fn connection_refused_is_not_an_invalid_query() {
        let error = map_search_transport_error(
            "fixture",
            ureq::Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionRefused)),
        );
        assert!(matches!(error, WebError::Io { .. }));
        assert!(matches!(
            map_search_transport_error("fixture", ureq::Error::StatusCode(503)),
            WebError::HttpStatus {
                status_code: 503,
                ..
            }
        ));
    }
}
