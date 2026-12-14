#[path = "plugin_marketplace_plan.rs"]
mod dependency_plan;
#[path = "plugin_marketplace_revocations.rs"]
pub(crate) mod revocations;
#[path = "plugin_marketplace_transfer.rs"]
mod transfers;
use crate::GuiState;
#[cfg(test)]
use base64::{Engine as _, engine::general_purpose};
use reqwest::{Client, Response, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use tauri::State;

const MAX_PLUGIN_PACKAGE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct PluginMarketplaceConfig {
    pub base_url: Option<String>,
    pub configured: bool,
    pub public_key_configured: bool,
    pub public_key_fingerprints: Vec<String>,
    pub platform: String,
    pub arch: String,
    pub app_version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePluginQuery {
    pub query: Option<String>,
    #[serde(rename = "type")]
    pub plugin_type: Option<String>,
    pub tag: Option<String>,
    pub sort: Option<String>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub locale: Option<String>,
    pub platform: Option<String>,
    pub arch: Option<String>,
    pub app_version: Option<String>,
    pub include_prerelease: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePublisher {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePluginSummary {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub summary: String,
    #[serde(rename = "type")]
    pub plugin_type: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    pub publisher: MarketplacePublisher,
    pub latest_version: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub review_count: u64,
    #[serde(default)]
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub installed: bool,
    /// 本地已安装版本。由本地状态计算，覆盖服务端的 `installed` 布尔值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    /// 市场最新版本是否高于本地已安装版本。
    #[serde(default)]
    pub update_available: bool,
    #[serde(default = "default_true")]
    pub compatible: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePagination {
    pub page: u32,
    pub page_size: u32,
    pub total: u64,
    pub total_pages: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePluginList {
    #[serde(default)]
    pub items: Vec<MarketplacePluginSummary>,
    pub pagination: MarketplacePagination,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceCompatibility {
    pub minimum_app_version: Option<String>,
    pub maximum_app_version: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub architectures: Vec<String>,
    #[serde(default = "default_true")]
    pub compatible: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePermission {
    pub name: String,
    pub description: String,
    pub risk: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceCapabilities {
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceChangelogEntry {
    pub version: String,
    #[serde(default, alias = "date")]
    pub published_at: String,
    #[serde(default, alias = "notes", alias = "changelog_md")]
    pub content: String,
    /// 破坏性更新：不应被静默自动更新，界面要提示用户确认。
    #[serde(default)]
    pub breaking: bool,
    #[serde(default)]
    pub prerelease: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceReviewAuthor {
    pub id: Option<String>,
    pub name: String,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceReview {
    pub id: String,
    pub author: MarketplaceReviewAuthor,
    #[serde(default)]
    pub rating: u8,
    #[serde(default, alias = "review_md")]
    pub content: String,
    pub created_at: String,
}

/// 专用 PoemAI 评分端点返回的评分记录。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceRating {
    pub id: String,
    pub rating: u8,
    #[serde(default)]
    pub review_md: String,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub user_id: Option<String>,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceComment {
    pub id: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub review_md: Option<String>,
    pub created_at: String,
    pub updated_at: Option<String>,
    pub user_id: Option<String>,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub author: Option<MarketplaceReviewAuthor>,
    pub rating: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceCommentRequest {
    #[serde(rename = "targetType")]
    pub target_type: String,
    #[serde(rename = "targetId")]
    pub target_id: String,
    pub content: String,
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceCommentReportRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MarketplaceCollection<T> {
    Array(Vec<T>),
    Items { items: Vec<T> },
    Data { data: Vec<T> },
}

impl<T> MarketplaceCollection<T> {
    fn into_vec(self) -> Vec<T> {
        match self {
            Self::Array(items) | Self::Items { items } | Self::Data { data: items } => items,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePluginDetail {
    pub id: String,
    pub slug: String,
    pub uuid: Option<String>,
    pub name: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "type")]
    pub plugin_type: String,
    pub icon_url: Option<String>,
    pub banner_url: Option<String>,
    pub homepage_url: Option<String>,
    pub repository_url: Option<String>,
    pub license: Option<String>,
    pub publisher: MarketplacePublisher,
    pub latest_version: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub review_count: u64,
    #[serde(default)]
    pub rating_distribution: BTreeMap<String, u64>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub compatibility: MarketplaceCompatibility,
    #[serde(default)]
    pub permissions: Vec<MarketplacePermission>,
    #[serde(default)]
    pub capabilities: MarketplaceCapabilities,
    #[serde(default)]
    pub changelog: Vec<MarketplaceChangelogEntry>,
    #[serde(default)]
    pub reviews: Vec<MarketplaceReview>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplacePluginVersion {
    pub id: String,
    pub plugin_id: String,
    pub version: String,
    #[serde(default)]
    pub changelog_md: String,
    pub compatibility_min: Option<String>,
    pub compatibility_max: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub architectures: Vec<String>,
    #[serde(default)]
    pub prerelease: bool,
    pub file_id: String,
    pub file_name: String,
    #[serde(default)]
    pub size: u64,
    pub sha256: String,
    pub signature: String,
    pub signature_algorithm: String,
    pub manifest_url: Option<String>,
    pub release_status: String,
    pub published_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceDownloadRequest {
    pub version: Option<String>,
    pub platform: Option<String>,
    pub arch: Option<String>,
    pub app_version: Option<String>,
    pub installation_id: Option<String>,
    pub include_prerelease: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarketplaceDownloadInfo {
    pub plugin_id: String,
    pub version: String,
    pub file_name: String,
    pub download_url: String,
    pub expires_at: Option<String>,
    #[serde(default)]
    pub size: u64,
    pub sha256: String,
    pub signature: String,
    pub signature_algorithm: String,
    #[serde(default, alias = "signingKeyId")]
    pub signing_key_id: Option<String>,
    pub manifest_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MarketplaceInstallResult {
    pub plugin_id: String,
    pub version: String,
    pub updated: bool,
    pub enabled: bool,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope<T> {
    success: bool,
    data: Option<T>,
    error: Option<ApiFailure>,
    request_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiFailure {
    code: String,
    message: String,
    #[serde(default)]
    details: serde_json::Value,
}

fn default_true() -> bool {
    true
}

fn current_platform() -> String {
    match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        "linux" => "linux",
        other => other,
    }
    .to_string()
}

fn current_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => other,
    }
    .to_string()
}

/// 官方市场地址：用户没有在环境变量或设置里指定时使用。云服务器只开放 27197 一个端口，HTTPS 与 HTTP 共用它。
pub(crate) const DEFAULT_MARKETPLACE_URL: &str = "https://www.poemai.top:27197";

/// 市场地址固定为官方地址，不允许通过环境变量或设置覆盖。
/// 设置文件里遗留的 `plugin_marketplace_url` 会被忽略。
fn marketplace_url() -> String {
    DEFAULT_MARKETPLACE_URL.to_string()
}

fn configured_base_url(_config: &super::config::AppConfig) -> Result<Url, String> {
    normalize_plugins_endpoint(&marketplace_url())
}

fn normalize_plugins_endpoint(value: &str) -> Result<Url, String> {
    let value = poem_config::settings_patch::normalize_marketplace_url(Some(value))?
        .ok_or_else(|| "plugin marketplace URL is empty".to_string())?;
    let mut url = Url::parse(&value).map_err(|error| error.to_string())?;
    validate_marketplace_transport_url(&url)?;
    let path = url.path().trim_end_matches('/').to_string();
    if !path.ends_with("/api/v1/plugins") {
        url.set_path(&format!("{}/api/v1/plugins", path));
    } else {
        url.set_path(&path);
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

fn marketplace_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("marketplace redirect limit exceeded");
            }
            if let Err(reason) = validate_marketplace_redirect(attempt.previous(), attempt.url()) {
                return attempt.error(reason);
            }
            attempt.follow()
        }))
        .user_agent(format!(
            "PoemAI/{}/plugin-marketplace",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .map_err(|error| format!("failed to build marketplace HTTP client: {error}"))
}

fn validate_marketplace_transport_url(url: &Url) -> Result<(), String> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err("marketplace URLs must not contain embedded credentials".into());
    }
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("marketplace URLs must use HTTP or HTTPS with a host".into());
    }
    if url.scheme() == "http"
        && !url
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]"))
    {
        return Err("marketplace URLs must use HTTPS except for localhost development".into());
    }
    Ok(())
}

fn validate_marketplace_redirect(previous: &[Url], next: &Url) -> Result<(), String> {
    validate_marketplace_transport_url(next)?;
    if next.scheme() == "http" && previous.iter().any(|url| url.scheme() == "https") {
        return Err("marketplace redirects cannot downgrade HTTPS to HTTP".into());
    }
    Ok(())
}

fn plugin_endpoint(base: &Url, plugin_id: &str) -> Result<Url, String> {
    let plugin_id = plugin_id.trim();
    if plugin_id.is_empty() {
        return Err("plugin id cannot be empty".to_string());
    }
    let mut url = base.clone();
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "plugin marketplace URL cannot be used as a base URL".to_string())?;
        segments.pop_if_empty().push(plugin_id);
    }
    Ok(url)
}

const MAX_MARKETPLACE_METADATA_BYTES: usize = 2 * 1024 * 1024;

async fn decode_api_response<T: DeserializeOwned>(mut response: Response) -> Result<T, String> {
    let status = response.status();
    if response
        .content_length()
        .is_some_and(|size| size > MAX_MARKETPLACE_METADATA_BYTES as u64)
    {
        return Err("marketplace metadata response exceeds 2 MiB".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("failed to read marketplace response: {error}"))?
    {
        if chunk.len() > MAX_MARKETPLACE_METADATA_BYTES.saturating_sub(bytes.len()) {
            return Err("marketplace metadata response exceeds 2 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let envelope: ApiEnvelope<T> = serde_json::from_slice(&bytes)
        .map_err(|error| format!("marketplace returned invalid JSON (HTTP {status}): {error}"))?;
    if !status.is_success() || !envelope.success {
        let request_id = envelope.request_id.unwrap_or_else(|| "unknown".to_string());
        if let Some(error) = envelope.error {
            return Err(format!(
                "{}: {} (request_id={request_id}, details={})",
                error.code, error.message, error.details
            ));
        }
        return Err(format!(
            "marketplace request failed with HTTP {status} (request_id={request_id})"
        ));
    }
    envelope
        .data
        .ok_or_else(|| "marketplace success response is missing data".to_string())
}

fn append_optional_query(url: &mut Url, key: &str, value: Option<&str>) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        url.query_pairs_mut().append_pair(key, value);
    }
}

fn apply_runtime_query_defaults(query: &mut MarketplacePluginQuery) {
    query.platform.get_or_insert_with(current_platform);
    query.arch.get_or_insert_with(current_arch);
    query
        .app_version
        .get_or_insert_with(|| poem_cli::plugin::plugin_host_version().to_string());
    query.page = Some(query.page.unwrap_or(1).max(1));
    query.page_size = Some(query.page_size.unwrap_or(20).clamp(1, 50));
}

#[tauri::command]
pub fn get_plugin_marketplace_config(
    state: State<'_, GuiState>,
) -> Result<PluginMarketplaceConfig, String> {
    let config = super::config::active_config(&state)?;
    let _ = &config;
    let base_url = Some(marketplace_url());
    // 公钥固定为内置官方公钥（以及 source policy 里已 pin 的键），不接受用户自定义。
    let effective_key = effective_public_key();
    let public_key_fingerprints = marketplace_key_fingerprints(effective_key.as_deref())?;
    let public_key_configured = !public_key_fingerprints.is_empty();
    Ok(PluginMarketplaceConfig {
        configured: base_url.is_some(),
        base_url,
        public_key_configured,
        public_key_fingerprints,
        platform: current_platform(),
        arch: current_arch(),
        app_version: poem_cli::plugin::plugin_host_version().to_string(),
    })
}

/// 比较点分版本号；忽略预发布后缀（`1.2.3-beta` 视为 `1.2.3`）。
///
/// 仅用于"是否有更新"的提示，实际安装仍由签名与精确版本校验兜底。
fn version_is_newer(candidate: &str, current: &str) -> bool {
    fn parse(value: &str) -> Vec<u64> {
        value
            .trim_start_matches(['v', 'V'])
            .split(|ch: char| !ch.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse::<u64>().ok())
            .collect()
    }
    let mut candidate = parse(candidate);
    let mut current = parse(current);
    let length = candidate.len().max(current.len());
    candidate.resize(length, 0);
    current.resize(length, 0);
    candidate > current
}

/// 用本地安装状态覆盖服务端返回的 `installed`，并计算是否有可用更新。
fn annotate_marketplace_install_state(
    list: &mut MarketplacePluginList,
    installed: &[poem_plugins::DiscoveredPlugin],
) {
    for item in &mut list.items {
        let local = installed
            .iter()
            .find(|plugin| plugin.manifest.id == item.id || plugin.manifest.id == item.slug);
        item.installed = local.is_some();
        item.installed_version = local.map(|plugin| plugin.manifest.version.clone());
        item.update_available = local
            .is_some_and(|plugin| version_is_newer(&item.latest_version, &plugin.manifest.version));
    }
}

#[tauri::command]
pub async fn list_marketplace_plugins(
    mut query: MarketplacePluginQuery,
    state: State<'_, GuiState>,
) -> Result<MarketplacePluginList, String> {
    let config = super::config::active_config(&state)?;
    apply_runtime_query_defaults(&mut query);
    let mut url = configured_base_url(&config)?;
    append_optional_query(&mut url, "query", query.query.as_deref());
    append_optional_query(&mut url, "type", query.plugin_type.as_deref());
    append_optional_query(&mut url, "tag", query.tag.as_deref());
    append_optional_query(&mut url, "sort", query.sort.as_deref());
    append_optional_query(&mut url, "locale", query.locale.as_deref());
    append_optional_query(&mut url, "platform", query.platform.as_deref());
    append_optional_query(&mut url, "arch", query.arch.as_deref());
    append_optional_query(&mut url, "app_version", query.app_version.as_deref());
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("page", &query.page.unwrap_or(1).to_string());
        pairs.append_pair("page_size", &query.page_size.unwrap_or(20).to_string());
        pairs.append_pair(
            "include_prerelease",
            if query.include_prerelease.unwrap_or(false) {
                "true"
            } else {
                "false"
            },
        );
    }
    let mut list: MarketplacePluginList = decode_api_response(
        marketplace_client()?
            .get(url)
            .send()
            .await
            .map_err(|error| format!("marketplace list request failed: {error}"))?,
    )
    .await?;
    // 本地安装状态是权威的：服务端不知道当前工作区装了什么、装的是哪个版本。
    let workspace = std::path::PathBuf::from(&config.working_directory);
    if let Ok(context) = poem_gui_core::query::load_cli_context_for_gui_workspace(&workspace)
        && let Ok(installed) = poem_cli::runtime::discover_plugins_for_runtime(&context)
    {
        annotate_marketplace_install_state(&mut list, &installed);
    }
    Ok(list)
}

#[tauri::command]
pub async fn get_marketplace_plugin(
    plugin_id: String,
    query: MarketplacePluginQuery,
    state: State<'_, GuiState>,
) -> Result<MarketplacePluginDetail, String> {
    let config = super::config::active_config(&state)?;
    get_marketplace_plugin_for_config(plugin_id, query, &config).await
}

async fn get_marketplace_plugin_for_config(
    plugin_id: String,
    mut query: MarketplacePluginQuery,
    config: &super::config::AppConfig,
) -> Result<MarketplacePluginDetail, String> {
    apply_runtime_query_defaults(&mut query);
    let mut url = plugin_endpoint(&configured_base_url(&config)?, &plugin_id)?;
    append_optional_query(&mut url, "locale", query.locale.as_deref());
    append_optional_query(&mut url, "platform", query.platform.as_deref());
    append_optional_query(&mut url, "arch", query.arch.as_deref());
    append_optional_query(&mut url, "app_version", query.app_version.as_deref());
    url.query_pairs_mut().append_pair(
        "include_prerelease",
        if query.include_prerelease.unwrap_or(false) {
            "true"
        } else {
            "false"
        },
    );
    decode_api_response(
        marketplace_client()?
            .get(url)
            .send()
            .await
            .map_err(|error| format!("marketplace detail request failed: {error}"))?,
    )
    .await
}

#[tauri::command]
pub async fn list_marketplace_plugin_versions(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<MarketplacePluginVersion>, String> {
    let config = super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let mut url = plugin_endpoint(&base, &plugin_id)?;
    url.path_segments_mut()
        .map_err(|_| "plugin marketplace URL cannot be used as a base URL".to_string())?
        .push("versions");
    decode_api_response(
        marketplace_client()?
            .get(url)
            .send()
            .await
            .map_err(|error| format!("marketplace versions request failed: {error}"))?,
    )
    .await
}

fn poemai_plugins_endpoint(base: &Url) -> Result<Url, String> {
    let mut url = base.clone();
    let path = base.path().trim_end_matches('/');
    let prefix = path.strip_suffix("/plugins").unwrap_or(path);
    url.set_path(&format!("{prefix}/poemai/plugins"));
    url.set_query(None);
    Ok(url)
}

fn poemai_comments_endpoint(base: &Url) -> Result<Url, String> {
    let mut url = base.clone();
    let path = base.path().trim_end_matches('/');
    let prefix = path.strip_suffix("/plugins").unwrap_or(path);
    url.set_path(&format!("{prefix}/poemai/comments"));
    url.set_query(None);
    Ok(url)
}

#[tauri::command]
pub async fn list_marketplace_plugin_ratings(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<MarketplaceRating>, String> {
    let config = super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let api_plugin_id = get_marketplace_plugin_for_config(
        plugin_id.clone(),
        MarketplacePluginQuery::default(),
        &config,
    )
    .await
    .ok()
    .and_then(|detail| detail.uuid.or_else(|| Some(detail.id)))
    .unwrap_or(plugin_id);
    let mut url = plugin_endpoint(&poemai_plugins_endpoint(&base)?, &api_plugin_id)?;
    url.path_segments_mut()
        .map_err(|_| "plugin marketplace URL cannot be used as a base URL".to_string())?
        .push("ratings");
    let response: MarketplaceCollection<MarketplaceRating> = decode_api_response(
        marketplace_client()?
            .get(url)
            .send()
            .await
            .map_err(|error| format!("marketplace ratings request failed: {error}"))?,
    )
    .await?;
    Ok(response.into_vec())
}

#[tauri::command]
pub async fn list_marketplace_plugin_comments(
    plugin_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<MarketplaceComment>, String> {
    let config = super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let api_plugin_id = get_marketplace_plugin_for_config(
        plugin_id.clone(),
        MarketplacePluginQuery::default(),
        &config,
    )
    .await
    .ok()
    .and_then(|detail| detail.uuid.or_else(|| Some(detail.id)))
    .unwrap_or(plugin_id);
    let mut url = poemai_comments_endpoint(&base)?;
    url.query_pairs_mut()
        .append_pair("targetType", "plugin")
        .append_pair("targetId", api_plugin_id.trim());
    let response: MarketplaceCollection<MarketplaceComment> = decode_api_response(
        marketplace_client()?
            .get(url)
            .send()
            .await
            .map_err(|error| format!("marketplace comments request failed: {error}"))?,
    )
    .await?;
    Ok(response.into_vec())
}

/// 评论/评分/点赞/举报需要中继账号的 Bearer 令牌（服务端 RelayAuthGuard）。
/// 令牌来自账号登录后保存的 `poem_android` 凭据。仅当市场与中继登录服务器同源时才附带，
/// 避免把中继令牌发给任意第三方市场；未登录或不同源时返回明确错误，不伪造令牌。
const LOGIN_REQUIRED: &str =
    "login required: sign in to your Poem account before commenting, rating, liking or reporting";

fn bearer_for_marketplace(
    credentials: Option<(String, String)>,
    base: &Url,
) -> Result<String, String> {
    let (server, token) = credentials.ok_or_else(|| LOGIN_REQUIRED.to_string())?;
    if token.trim().is_empty() {
        return Err(LOGIN_REQUIRED.to_string());
    }
    let server = Url::parse(&server).map_err(|_| {
        "login required: stored relay server URL is invalid; sign in again".to_string()
    })?;
    if server.origin() != base.origin() {
        return Err("login required: the marketplace is not served by your signed-in Poem account server, so the account token will not be sent".to_string());
    }
    Ok(token)
}

fn marketplace_bearer(base: &Url) -> Result<String, String> {
    let credentials = poem_android::credentials::Credentials::default_path()
        .and_then(|path| poem_android::credentials::Credentials::load(&path).ok())
        .map(|creds| (creds.server_url, creds.token));
    bearer_for_marketplace(credentials, base)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceRatingRequest {
    pub rating: u8,
    pub review_md: Option<String>,
    pub version: Option<String>,
}

#[tauri::command]
pub async fn submit_marketplace_rating(
    plugin_id: String,
    request: MarketplaceRatingRequest,
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    if !(1..=5).contains(&request.rating) {
        return Err("rating must be an integer from 1 to 5".to_string());
    }
    let config = super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let token = marketplace_bearer(&base)?;
    let mut url = plugin_endpoint(&poemai_plugins_endpoint(&base)?, &plugin_id)?;
    url.path_segments_mut()
        .map_err(|_| "plugin marketplace URL cannot be used as a base URL".to_string())?
        .push("ratings");
    decode_api_response(
        marketplace_client()?
            .post(url)
            .bearer_auth(token)
            .json(&request)
            .send()
            .await
            .map_err(|error| format!("marketplace rating request failed: {error}"))?,
    )
    .await
}

#[tauri::command]
pub async fn create_marketplace_comment(
    request: MarketplaceCommentRequest,
    state: State<'_, GuiState>,
) -> Result<MarketplaceComment, String> {
    let config = super::config::active_config(&state)?;
    if request.target_type.trim().is_empty()
        || request.target_id.trim().is_empty()
        || request.content.trim().is_empty()
    {
        return Err("comment target and content are required".to_string());
    }
    let base = configured_base_url(&config)?;
    let token = marketplace_bearer(&base)?;
    let response = marketplace_client()?
        .post(poemai_comments_endpoint(&base)?)
        .bearer_auth(token)
        .json(&request)
        .send()
        .await
        .map_err(|error| format!("marketplace comment request failed: {error}"))?;
    decode_api_response(response).await
}

#[tauri::command]
pub async fn like_marketplace_comment(
    comment_id: String,
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    let config = super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let token = marketplace_bearer(&base)?;
    let mut url = poemai_comments_endpoint(&base)?;
    url.path_segments_mut()
        .map_err(|_| "plugin marketplace URL cannot be used as a base URL".to_string())?
        .push(comment_id.trim())
        .push("like");
    decode_api_response(
        marketplace_client()?
            .post(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|error| format!("marketplace comment like request failed: {error}"))?,
    )
    .await
}

#[tauri::command]
pub async fn report_marketplace_comment(
    comment_id: String,
    reason: Option<String>,
    state: State<'_, GuiState>,
) -> Result<serde_json::Value, String> {
    let config = super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let token = marketplace_bearer(&base)?;
    let mut url = poemai_comments_endpoint(&base)?;
    url.path_segments_mut()
        .map_err(|_| "plugin marketplace URL cannot be used as a base URL".to_string())?
        .push(comment_id.trim())
        .push("report");
    let body = MarketplaceCommentReportRequest { reason };
    decode_api_response(
        marketplace_client()?
            .post(url)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("marketplace comment report request failed: {error}"))?,
    )
    .await
}

#[tauri::command]
pub async fn install_marketplace_plugin(
    plugin_id: String,
    mut request: MarketplaceDownloadRequest,
    allow_downgrade: Option<bool>,
    expected_workspace: Option<String>,
    expected_marketplace_url: Option<String>,
    expected_public_key_fingerprints: Option<Vec<String>>,
    state: State<'_, GuiState>,
) -> Result<MarketplaceInstallResult, String> {
    let installation_id = request
        .installation_id
        .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
        .clone();
    let lease = transfers::Lease::start(installation_id)?;
    let control = lease.control.clone();
    let result = transfers::cancellable(
        &control,
        install_marketplace_plugin_inner(
            plugin_id,
            request,
            state.clone(),
            &lease,
            allow_downgrade.unwrap_or(false),
            expected_workspace,
            expected_marketplace_url,
            expected_public_key_fingerprints,
        ),
    )
    .await;
    if result.is_ok() {
        super::plugin_catalog::notify_catalog_changed(&state).await?;
    }
    result
}

#[tauri::command]
pub fn cancel_marketplace_install(installation_id: String) -> Result<bool, String> {
    transfers::cancel(&installation_id)
}

async fn install_marketplace_plugin_inner(
    plugin_id: String,
    request: MarketplaceDownloadRequest,
    state: State<'_, GuiState>,
    lease: &transfers::Lease,
    allow_downgrade: bool,
    expected_workspace: Option<String>,
    expected_marketplace_url: Option<String>,
    expected_public_key_fingerprints: Option<Vec<String>>,
) -> Result<MarketplaceInstallResult, String> {
    // 先把服务器的吊销列表合并进本机 source policy：被吊销的密钥/包在后面的验签里会被拒绝。
    // 拉取失败（离线等）不阻止安装，已经合并过的吊销仍然生效。
    if let Ok(config) = super::config::active_config(&state) {
        if let Ok(base) = configured_base_url(&config) {
            let _ = sync_revocations_for(&base).await;
        }
    }
    dependency_plan::install(
        plugin_id,
        request,
        state,
        lease,
        allow_downgrade,
        expected_workspace,
        expected_marketplace_url,
        expected_public_key_fingerprints,
    )
    .await
}

/// 用市场 HTTP 客户端拉取并合并吊销列表。
async fn sync_revocations_for(base: &Url) -> Result<revocations::MergeOutcome, String> {
    let client = marketplace_client()?;
    revocations::sync(
        &poem_plugins::source_policy::default_path(),
        base,
        |url| async move {
            decode_api_response::<revocations::RemoteRevocations>(
                client
                    .get(url)
                    .send()
                    .await
                    .map_err(|error| format!("marketplace revocations request failed: {error}"))?,
            )
            .await
        },
    )
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct RevocationSyncResult {
    pub keys_added: usize,
    pub packages_added: usize,
    pub pinned_keys_removed: Vec<String>,
}

/// 手动同步吊销列表（界面“检查吊销”按钮、应用启动、打开市场时调用）。
#[tauri::command]
pub async fn sync_marketplace_revocations(
    state: State<'_, GuiState>,
) -> Result<RevocationSyncResult, String> {
    let config = super::config::active_config(&state)?;
    let base = configured_base_url(&config)?;
    let outcome = sync_revocations_for(&base).await?;
    Ok(RevocationSyncResult {
        keys_added: outcome.keys_added,
        packages_added: outcome.packages_added,
        pinned_keys_removed: outcome.pinned_keys_removed,
    })
}

fn resolve_download_url(base: &Url, value: &str) -> Result<Url, String> {
    let value = value.trim();
    // URL joining preserves signed query parameters and percent escaping.
    let mut directory = base.clone();
    directory.set_path(&format!("{}/", base.path().trim_end_matches('/')));
    directory.set_query(None);
    directory.set_fragment(None);
    let url = directory
        .join(value)
        .map_err(|error| format!("invalid plugin download URL: {error}"))?;
    validate_marketplace_redirect(std::slice::from_ref(base), &url)?;
    Ok(url)
}

/// 把 64 位十六进制解码为 32 字节。
fn decode_hex32(value: &str) -> Option<[u8; 32]> {
    let bytes = value.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, chunk) in bytes.chunks_exact(2).enumerate() {
        let high = (chunk[0] as char).to_digit(16)?;
        let low = (chunk[1] as char).to_digit(16)?;
        out[index] = (high * 16 + low) as u8;
    }
    Some(out)
}

/// 把用户配置的公钥规范化为 source policy 要求的 64 位小写十六进制。
///
/// 接受三种写法：64 位十六进制、`ed25519:` 前缀的十六进制、Base64（32 字节）。
fn normalize_ed25519_public_key(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    let trimmed = trimmed.strip_prefix("ed25519:").unwrap_or(trimmed);
    if decode_hex32(trimmed).is_some() {
        return Ok(trimmed.to_ascii_lowercase());
    }
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(trimmed))
        .map_err(|_| {
            "Marketplace public key must be 64 hex characters or Base64-encoded 32 bytes"
                .to_string()
        })?;
    if decoded.len() != 32 {
        return Err("Marketplace public key must decode to exactly 32 bytes".to_string());
    }
    Ok(decoded.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn key_fingerprint(key_hex: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes =
        decode_hex32(key_hex).ok_or_else(|| "Invalid Ed25519 public key hex".to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn marketplace_key_fingerprints(configured: Option<&str>) -> Result<Vec<String>, String> {
    let mut keys =
        poem_plugins::source_policy::snapshot(&poem_plugins::source_policy::default_path())?
            .policy
            .keys
            .into_keys()
            .collect::<std::collections::BTreeSet<_>>();
    if let Some(key) = configured.filter(|key| !key.trim().is_empty()) {
        keys.insert(key_fingerprint(&normalize_ed25519_public_key(key)?)?);
    }
    Ok(keys.into_iter().collect())
}

/// 官方市场签名公钥（Ed25519，64 位小写十六进制）。私钥离线保管，不在仓库里。
const OFFICIAL_MARKETPLACE_PUBLIC_KEY: &str =
    "15cb33aedc9e99c08d289a2041cf71f4304e31f9fb8f01fc2d4f1d3d9bc19eeb";

/// 始终使用内置官方公钥，不再读取设置里的自定义公钥。
///
/// 内置公钥只允许被 pin 进 source policy（见 `pin_configured_marketplace_key`），不放宽任何验签。
fn effective_public_key() -> Option<String> {
    Some(OFFICIAL_MARKETPLACE_PUBLIC_KEY.to_string())
}

/// 若用户在设置里配置的市场公钥指纹等于包声明的 `signingKeyId`，
/// 就把它 pin 进 source policy。
///
/// 这等价于用户显式信任该发布者（TOFU）：公钥由用户提供，指纹必须与包一致，
/// 不一致时不覆盖既有策略，让验签报出真实原因。
fn pin_configured_marketplace_key(
    public_key: &str,
    required_key_id: &str,
    policy_path: &Path,
) -> Result<(), String> {
    let key_hex = normalize_ed25519_public_key(public_key)?;
    let fingerprint = key_fingerprint(&key_hex)?;
    if !fingerprint.eq_ignore_ascii_case(required_key_id) {
        return Ok(());
    }
    let snapshot = poem_plugins::source_policy::snapshot(policy_path)?;
    if snapshot
        .policy
        .keys
        .get(&fingerprint)
        .is_some_and(|existing| existing.eq_ignore_ascii_case(&key_hex))
    {
        return Ok(());
    }
    let mut policy = snapshot.policy.clone();
    policy.keys.insert(fingerprint, key_hex);
    poem_plugins::source_policy::save(policy_path, &snapshot.revision, &policy)?;
    Ok(())
}

fn verify_package_integrity(
    bytes: &[u8],
    info: &MarketplaceDownloadInfo,
    plugin_id: &str,
    source_url: &str,
    policy_path: &Path,
    configured_public_key: Option<&str>,
) -> Result<poem_plugins::artifact_verification::VerifiedArtifact, String> {
    let key_id = info.signing_key_id.as_deref().ok_or_else(|| {
        format!(
            "Marketplace package for {plugin_id} is missing a signing key ID, so it cannot be verified. \
             Pin the publisher's Ed25519 public key in {} (key id = SHA-256 of the key bytes) before installing.",
            policy_path.display()
        )
    })?;
    if let Some(public_key) = configured_public_key.filter(|value| !value.trim().is_empty()) {
        pin_configured_marketplace_key(public_key, key_id, policy_path)?;
    }
    poem_plugins::artifact_verification::verify_marketplace_bytes(
        bytes,
        &poem_plugins::artifact_verification::MarketplaceArtifact {
            plugin_id,
            plugin_version: &info.version,
            sha256: info.sha256.trim(),
            signature: info.signature.trim(),
            signature_algorithm: &info.signature_algorithm,
            signing_key_id: key_id,
            source_url,
        },
        policy_path,
    )
}
#[cfg(test)]
mod tests {
    #[test]
    fn community_writes_require_login_and_same_origin_token() {
        let base = Url::parse("https://market.example.com/api/v1/plugins").unwrap();
        let err = bearer_for_marketplace(None, &base).unwrap_err();
        assert!(err.starts_with("login required"));
        assert!(
            bearer_for_marketplace(
                Some(("https://market.example.com".into(), " ".into())),
                &base
            )
            .is_err()
        );
        let err = bearer_for_marketplace(
            Some(("https://relay.other.com".into(), "s3cret-xyz".into())),
            &base,
        )
        .unwrap_err();
        assert!(err.starts_with("login required") && !err.contains("s3cret-xyz"));
        assert_eq!(
            bearer_for_marketplace(
                Some(("https://market.example.com/".into(), "tok".into())),
                &base
            )
            .unwrap(),
            "tok"
        );
    }

    #[test]
    fn compares_dotted_versions_for_update_detection() {
        assert!(version_is_newer("1.2.4", "1.2.3"));
        assert!(version_is_newer("v2.0.0", "1.9.9"));
        assert!(!version_is_newer("1.2.3", "1.2.3"));
        assert!(!version_is_newer("1.2.3", "1.2.4"));
        // 预发布后缀按同版本处理，不提示更新。
        assert!(!version_is_newer("1.2.3-beta", "1.2.3"));
    }

    #[test]
    fn normalizes_marketplace_public_keys_from_hex_and_base64() {
        let hex = "01".repeat(32);
        assert_eq!(normalize_ed25519_public_key(&hex).unwrap(), hex);
        assert_eq!(
            normalize_ed25519_public_key(&format!("ed25519:{hex}")).unwrap(),
            hex
        );
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode([1u8; 32]);
        assert_eq!(normalize_ed25519_public_key(&encoded).unwrap(), hex);
        assert!(normalize_ed25519_public_key("not-a-key").is_err());
        // SHA-256 指纹固定为 64 位十六进制。
        assert_eq!(key_fingerprint(&hex).unwrap().len(), 64);
    }

    #[test]
    fn redirect_transport_rules_cover_downgrade_credentials_and_ipv6_development() {
        let secure = Url::parse("https://market.example/plugins").unwrap();
        assert!(
            validate_marketplace_redirect(
                &[secure.clone()],
                &Url::parse("http://127.0.0.1/plugin").unwrap()
            )
            .is_err()
        );
        assert!(
            validate_marketplace_redirect(
                &[secure],
                &Url::parse("https://cdn.example/plugin?signature=abc").unwrap()
            )
            .is_ok()
        );
        assert!(
            resolve_download_url(
                &Url::parse("https://market.example").unwrap(),
                "https://user:secret@cdn.example/plugin"
            )
            .is_err()
        );
        assert!(
            resolve_download_url(
                &Url::parse("https://market.example").unwrap(),
                "http://127.0.0.1:9000/plugin"
            )
            .is_err()
        );
        assert!(normalize_plugins_endpoint("https://user:secret@market.example").is_err());
        assert!(resolve_download_url(&Url::parse("http://[::1]:3000").unwrap(), "/plugin").is_ok());
    }

    #[tokio::test]
    async fn actual_http_client_rejects_redirect_to_insecure_remote_url() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request);
            socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://market.example/plugin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let result = marketplace_client()
            .unwrap()
            .get(format!("http://{address}/redirect"))
            .send()
            .await;
        assert!(result.unwrap_err().is_redirect());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn metadata_reader_bounds_declared_and_chunked_bodies_and_accepts_valid_json() {
        async fn request(raw: Vec<u8>) -> reqwest::Response {
            use std::io::{Read, Write};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request);
                // Oversized replies may be closed by the reader before writing finishes.
                let _ = socket.write_all(&raw);
            });
            reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .unwrap()
                .get(format!("http://{address}/metadata"))
                .send()
                .await
                .unwrap()
        }
        let body = br#"{"success":true,"data":{"id":"example"}}"#;
        let mut valid = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        valid.extend_from_slice(body);
        let value: serde_json::Value = decode_api_response(request(valid).await).await.unwrap();
        assert_eq!(value["id"], "example");
        let declared = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_MARKETPLACE_METADATA_BYTES + 1
        )
        .into_bytes();
        assert!(
            decode_api_response::<serde_json::Value>(request(declared).await)
                .await
                .unwrap_err()
                .contains("exceeds 2 MiB")
        );
        let mut streamed =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        let chunk = vec![b' '; 64 * 1024];
        for _ in 0..33 {
            streamed.extend_from_slice(b"10000\r\n");
            streamed.extend_from_slice(&chunk);
            streamed.extend_from_slice(b"\r\n");
        }
        streamed.extend_from_slice(b"0\r\n\r\n");
        assert!(
            decode_api_response::<serde_json::Value>(request(streamed).await)
                .await
                .unwrap_err()
                .contains("exceeds 2 MiB")
        );
    }

    #[test]
    fn verified_marketplace_receipt_uses_the_actual_signing_key_and_rejects_revocation() {
        use ring::signature::KeyPair;
        let document =
            ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                .unwrap();
        let key = ring::signature::Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();
        let bytes = b"signed archive fixture";
        let mut info = MarketplaceDownloadInfo {
            version: "1.0.0".into(),
            sha256: poem_plugins::install_receipt::digest(bytes),
            signature: general_purpose::STANDARD.encode(key.sign(bytes).as_ref()),
            signature_algorithm: "ed25519".into(),
            signing_key_id: Some(poem_plugins::install_receipt::digest(
                key.public_key().as_ref(),
            )),
            ..Default::default()
        };
        let mut policy = poem_plugins::source_policy::Policy::default();
        policy.keys.insert(
            info.signing_key_id.clone().unwrap(),
            key.public_key()
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
        );
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("policy.json");
        std::fs::write(&path, serde_json::to_vec(&policy).unwrap()).unwrap();
        let proof = verify_package_integrity(
            bytes,
            &info,
            "fixture",
            "https://example.invalid/plugins",
            &path,
            None,
        )
        .unwrap();
        let fingerprint = poem_plugins::install_receipt::digest(key.public_key().as_ref());
        let source = proof
            .recheck(
                bytes,
                "fixture",
                "1.0.0",
                "https://example.invalid/plugins",
                &path,
            )
            .unwrap();
        assert!(
            matches!(source,poem_plugins::install_receipt::Source::VerifiedMarketplace{key_fingerprint,..} if key_fingerprint==fingerprint)
        );
        policy.revoked_keys.insert(fingerprint);
        std::fs::write(&path, serde_json::to_vec(&policy).unwrap()).unwrap();
        assert!(
            proof
                .recheck(
                    bytes,
                    "fixture",
                    "1.0.0",
                    "https://example.invalid/plugins",
                    &path
                )
                .is_err()
        );
        assert!(
            verify_package_integrity(
                bytes,
                &info,
                "fixture",
                "https://example.invalid/plugins",
                &path,
                None
            )
            .is_err()
        );
        info.signing_key_id = None;
        assert!(
            verify_package_integrity(
                bytes,
                &info,
                "fixture",
                "https://example.invalid/plugins",
                &path,
                None
            )
            .unwrap_err()
            .contains("missing a signing key ID")
        );
    }

    use super::*;

    #[test]
    fn normalizes_origin_and_full_plugin_endpoint() {
        assert_eq!(
            normalize_plugins_endpoint("https://market.example.com")
                .unwrap()
                .as_str(),
            "https://market.example.com/api/v1/plugins"
        );
        assert_eq!(
            normalize_plugins_endpoint("https://market.example.com/api/v1/plugins/")
                .unwrap()
                .as_str(),
            "https://market.example.com/api/v1/plugins"
        );
    }

    #[test]
    fn rejects_insecure_remote_marketplace() {
        assert!(normalize_plugins_endpoint("http://market.example.com").is_err());
        assert!(normalize_plugins_endpoint("http://127.0.0.1:3000").is_ok());
    }

    #[test]
    fn preserves_signed_relative_download_urls() {
        let base = normalize_plugins_endpoint("https://market.example.com").unwrap();
        for (value, expected) in [
            (
                "files/plugin%20one.zip?token=a%2Fb&expires=123",
                "https://market.example.com/api/v1/plugins/files/plugin%20one.zip?token=a%2Fb&expires=123",
            ),
            (
                "/files/plugin.zip?token=abc",
                "https://market.example.com/files/plugin.zip?token=abc",
            ),
            (
                "https://cdn.example.com/plugin.zip?token=abc",
                "https://cdn.example.com/plugin.zip?token=abc",
            ),
        ] {
            assert_eq!(
                resolve_download_url(&base, value).unwrap().as_str(),
                expected
            );
        }
        assert!(resolve_download_url(&base, "http://cdn.example.com/plugin.zip").is_err());
        assert!(resolve_download_url(&base, "file:///tmp/plugin.zip").is_err());
    }

    #[test]
    fn resolves_relative_download_path_against_plugins_endpoint() {
        let base = normalize_plugins_endpoint("https://market.example.com").unwrap();
        assert_eq!(
            resolve_download_url(&base, "files/file-uuid")
                .unwrap()
                .as_str(),
            "https://market.example.com/api/v1/plugins/files/file-uuid"
        );
    }

    #[test]
    fn official_marketplace_key_fingerprint_is_stable() {
        assert_eq!(
            key_fingerprint(OFFICIAL_MARKETPLACE_PUBLIC_KEY).unwrap(),
            "6477402e0892e6783c2687de84b223880960fb82b56021a6b1c782b91cfc05de"
        );
    }

    #[test]
    fn changelog_entry_reads_server_shape_with_breaking_and_prerelease_flags() {
        let entries: Vec<MarketplaceChangelogEntry> = serde_json::from_str(
            r#"[{"version":"0.2.0","published_at":"2026-11-20","content":"- a","breaking":true,"prerelease":false},
                {"version":"0.1.0","date":"2026-11-19","notes":"first"}]"#,
        ).unwrap();
        assert!(entries[0].breaking && !entries[0].prerelease);
        assert!(!entries[1].breaking && !entries[1].prerelease);
        assert_eq!(entries[1].published_at, "2026-11-19");
        assert_eq!(entries[1].content, "first");
    }

    #[test]
    fn marketplace_url_is_always_the_official_default() {
        assert_eq!(marketplace_url(), DEFAULT_MARKETPLACE_URL);
        let endpoint = normalize_plugins_endpoint(DEFAULT_MARKETPLACE_URL).unwrap();
        assert_eq!(
            endpoint.as_str(),
            "https://www.poemai.top:27197/api/v1/plugins"
        );
    }

    #[test]
    fn effective_public_key_is_always_the_official_key() {
        assert_eq!(
            effective_public_key(),
            Some(OFFICIAL_MARKETPLACE_PUBLIC_KEY.to_string())
        );
    }
}
