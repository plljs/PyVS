//! New API account synchronization. Credentials, refresh cookies and access tokens stay in memory.
use reqwest::{Client, Method, cookie::Jar};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(super) const ORIGIN: &str = "https://ai.apiclub.top";
const PAGE_SIZE: usize = 20;

pub(super) struct AccountSession {
    client: Client,
    origin: String,
    access_token: String,
    pub user_id: u64,
    pub username: String,
    user_group: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct AccountToken {
    pub id: u64,
    pub user_id: u64,
    pub name: String,
    pub status: i64,
    #[serde(default)]
    pub expired_time: i64,
    pub remain_quota: i64,
    pub used_quota: i64,
    pub unlimited_quota: bool,
    pub group: String,
    pub model_limits_enabled: bool,
    pub model_limits: String,
    #[serde(default)]
    pub auto_groups: Option<Vec<String>>,
}

impl AccountToken {
    pub fn unavailable_reason(&self, now: i64) -> Option<&'static str> {
        if self.status != 1 {
            Some("disabled")
        } else if self.expired_time > 0 && self.expired_time <= now {
            Some("expired")
        } else if !self.unlimited_quota && self.remain_quota <= 0 {
            Some("quota")
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
pub(super) struct TokenPage {
    pub page: u32,
    pub page_size: usize,
    pub total: usize,
    pub items: Vec<AccountToken>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelRoute {
    pub base_url: String,
    pub provider: String,
    pub endpoint_type: String,
}

/// Preserve the server's billing expression and ratios; never execute expressions or invent token prices.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelPricing {
    pub quota_type: u32,
    pub billing_mode: String,
    pub model_ratio: Option<f64>,
    pub completion_ratio: Option<f64>,
    pub model_price: Option<f64>,
    pub billing_expr: Option<String>,
    pub group_ratio: Option<f64>,
    pub price_per_request: Option<f64>,
    pub eligible_groups: Vec<String>,
    pub group_ratios: BTreeMap<String, f64>,
    pub pricing_version: Option<String>,
}

#[derive(Deserialize)]
struct PricingModel {
    model_name: String,
    quota_type: u32,
    #[serde(default)]
    model_ratio: Option<f64>,
    #[serde(default)]
    completion_ratio: Option<f64>,
    #[serde(default)]
    model_price: Option<f64>,
    #[serde(default)]
    billing_mode: Option<String>,
    #[serde(default)]
    billing_expr: Option<String>,
    #[serde(default)]
    pricing_version: Option<String>,
    enable_groups: Vec<String>,
    supported_endpoint_types: Vec<String>,
}

#[derive(Deserialize)]
struct Endpoint {
    path: String,
    method: String,
}

#[derive(Deserialize)]
pub(super) struct PricingCatalog {
    data: Vec<PricingModel>,
    group_ratio: BTreeMap<String, f64>,
    usable_group: BTreeMap<String, String>,
    #[serde(default)]
    auto_groups: Vec<String>,
    supported_endpoint: BTreeMap<String, Endpoint>,
    #[serde(default)]
    pricing_version: Option<String>,
}

pub(super) struct AvailableModel {
    pub name: String,
    pub kind: String,
    pub route: ModelRoute,
    pub pricing: ModelPricing,
}

impl PricingCatalog {
    pub fn description(&self, group: &str) -> Option<String> {
        self.usable_group
            .get(group)
            .filter(|value| !value.is_empty())
            .cloned()
    }

    pub fn models_for(&self, token: &AccountToken) -> Result<Vec<AvailableModel>, String> {
        let groups: BTreeSet<&str> = if token.group == "auto" {
            token
                .auto_groups
                .as_ref()
                .unwrap_or(&self.auto_groups)
                .iter()
                .map(String::as_str)
                .collect()
        } else {
            [token.group.as_str()].into_iter().collect()
        };
        let limits: BTreeSet<_> = token
            .model_limits
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect();
        let mut result = BTreeMap::new();
        for model in &self.data {
            let name = model.model_name.trim();
            if name.is_empty() || (token.model_limits_enabled && !limits.contains(name)) {
                continue;
            }
            let eligible: Vec<_> = model
                .enable_groups
                .iter()
                .filter(|group| {
                    groups.contains(group.as_str())
                        && self.usable_group.contains_key(group.as_str())
                })
                .cloned()
                .collect();
            if eligible.is_empty() {
                continue;
            }
            let Some(route) = self.route_for(model)? else {
                continue;
            };
            let ratios: BTreeMap<_, _> = eligible
                .iter()
                .filter_map(|group| {
                    self.group_ratio
                        .get(group)
                        .map(|ratio| (group.clone(), *ratio))
                })
                .collect();
            let group_ratio = if token.group != "auto" {
                self.group_ratio.get(&token.group).copied()
            } else {
                None
            };
            let mode = model.billing_mode.clone().unwrap_or_else(|| {
                if model.quota_type == 1 {
                    "per_request".into()
                } else {
                    "ratio".into()
                }
            });
            let price_per_request = if model.quota_type == 1 && mode != "tiered_expr" {
                model
                    .model_price
                    .zip(group_ratio)
                    .map(|(price, ratio)| price * ratio)
            } else {
                None
            };
            for number in ratios.values().copied().chain(
                [
                    model.model_ratio,
                    model.completion_ratio,
                    model.model_price,
                    group_ratio,
                    price_per_request,
                ]
                .into_iter()
                .flatten(),
            ) {
                if !number.is_finite() || number < 0.0 {
                    return Err(error("pricingInvalid"));
                }
            }
            let lower = name.to_ascii_lowercase();
            let kind = if model
                .supported_endpoint_types
                .iter()
                .any(|value| value == "image-generation")
                || lower.contains("image")
                || lower.contains("dall-e")
            {
                "image"
            } else if lower.contains("video") || lower.contains("sora") {
                "video"
            } else if lower.contains("whisper") || lower.contains("tts") || lower.contains("speech")
            {
                "audio"
            } else if lower.contains("embedding") || lower.contains("rerank") {
                "database"
            } else {
                "text"
            };
            result.insert(
                name.to_string(),
                AvailableModel {
                    name: name.into(),
                    kind: kind.into(),
                    route,
                    pricing: ModelPricing {
                        quota_type: model.quota_type,
                        billing_mode: mode,
                        model_ratio: model.model_ratio,
                        completion_ratio: model.completion_ratio,
                        model_price: model.model_price,
                        billing_expr: model.billing_expr.clone(),
                        group_ratio,
                        price_per_request,
                        eligible_groups: eligible,
                        group_ratios: ratios,
                        pricing_version: model
                            .pricing_version
                            .clone()
                            .or_else(|| self.pricing_version.clone()),
                    },
                },
            );
        }
        Ok(result.into_values().collect())
    }

    fn route_for(&self, model: &PricingModel) -> Result<Option<ModelRoute>, String> {
        // Prefer the existing OpenAI-compatible transport when the server offers it.
        for (protocol, provider) in [
            ("openai", "openai"),
            ("openai-response", "openai"),
            ("anthropic", "anthropic"),
            ("image-generation", "openai"),
        ] {
            if !model
                .supported_endpoint_types
                .iter()
                .any(|value| value == protocol)
            {
                continue;
            }
            let endpoint = self
                .supported_endpoint
                .get(protocol)
                .ok_or_else(|| error("pricingInvalid"))?;
            let suffix = match protocol {
                "openai" => "/chat/completions",
                "openai-response" => "/responses",
                "image-generation" => "/images/generations",
                _ => "/messages",
            };
            if endpoint.method != "POST"
                || !endpoint.path.starts_with('/')
                || endpoint.path.starts_with("//")
                || endpoint.path.contains(['?', '#', '\\', '%'])
                || endpoint
                    .path
                    .split('/')
                    .any(|part| part == ".." || part == ".")
                || !endpoint.path.ends_with(suffix)
            {
                return Err(error("pricingInvalid"));
            }
            let base_path = if protocol == "openai-response" {
                endpoint.path.as_str()
            } else {
                endpoint
                    .path
                    .strip_suffix(suffix)
                    .ok_or_else(|| error("pricingInvalid"))?
            };
            return Ok(Some(ModelRoute {
                base_url: format!("{ORIGIN}{base_path}"),
                provider: provider.into(),
                endpoint_type: protocol.into(),
            }));
        }
        Ok(None)
    }
}

pub(super) fn preferred_model<'a>(
    models: &'a [AvailableModel],
    previous: Option<&str>,
) -> Option<&'a AvailableModel> {
    previous
        .and_then(|name| models.iter().find(|model| model.name == name))
        .or_else(|| models.iter().find(|model| model.kind == "text"))
        .or_else(|| models.first())
}

fn error(key: &str) -> String {
    poem_i18n::t(&format!("apiClub.{key}"))
}

async fn read_json(response: reqwest::Response, action: &str) -> Result<Value, String> {
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(error("sessionExpired"));
    }
    if !response.status().is_success() {
        return Err(format!("{} (HTTP {})", error(action), response.status()));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|_| error("invalidResponse"))?;
    // New API's success=false must never be accepted as a successful HTTP 200.
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if ["turnstile", "captcha", "验证码", "人机"]
            .iter()
            .any(|word| message.contains(word))
        {
            return Err(error("verificationRequired"));
        }
        return Err(error(action));
    }
    Ok(body)
}

impl AccountSession {
    pub async fn login(
        username: &str,
        password: &str,
        turnstile: Option<&str>,
    ) -> Result<Self, String> {
        Self::login_at(ORIGIN, username, password, turnstile).await
    }

    async fn login_at(
        origin: &str,
        username: &str,
        password: &str,
        turnstile: Option<&str>,
    ) -> Result<Self, String> {
        let client = Client::builder()
            .cookie_provider(Arc::new(Jar::default()))
            .user_agent("Mozilla/5.0 PoemAI/1.0")
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| error("loginFailed"))?;
        let response = client
            .post(format!("{origin}/api/user/login"))
            .query(&[("turnstile", turnstile.unwrap_or(""))])
            .header("Origin", origin)
            .header("Referer", format!("{origin}/sign-in"))
            .header("Accept", "application/json")
            .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
            .header("Cache-Control", "no-cache, no-store")
            .json(&json!({"username":username.trim(), "password":password}))
            .send()
            .await
            .map_err(|_| error("network"))?;
        let body = read_json(response, "loginFailed").await?;
        let access_token = body
            .pointer("/data/access_token")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| error("verificationRequired"))?
            .to_string();
        let user_id = body
            .pointer("/data/user/id")
            .and_then(Value::as_u64)
            .ok_or_else(|| error("invalidResponse"))?;
        let username = body
            .pointer("/data/user/username")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| error("invalidResponse"))?
            .to_string();
        let user_group = body
            .pointer("/data/user/group")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string();
        Ok(Self {
            client,
            origin: origin.into(),
            access_token,
            user_id,
            username,
            user_group,
        })
    }

    fn request(&self, method: Method, path: &str, referer: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.origin))
            .bearer_auth(&self.access_token)
            .header("Accept", "application/json")
            .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
            .header("Cache-Control", "no-cache, no-store")
            .header("Origin", &self.origin)
            .header("Referer", format!("{}{referer}", self.origin))
    }

    pub async fn pricing(&self) -> Result<PricingCatalog, String> {
        let response = self
            .request(Method::GET, "/api/pricing", "/pricing")
            .send()
            .await
            .map_err(|_| error("network"))?;
        let body = read_json(response, "pricingFailed").await?;
        serde_json::from_value(body).map_err(|_| error("pricingInvalid"))
    }

    pub async fn token_page(&self, page: u32) -> Result<TokenPage, String> {
        let response = self
            .request(Method::GET, "/api/token/", "/keys")
            .query(&[("p", page.to_string()), ("size", PAGE_SIZE.to_string())])
            .send()
            .await
            .map_err(|_| error("network"))?;
        let body = read_json(response, "tokensFailed").await?;
        let mut page_data: TokenPage = serde_json::from_value(
            body.get("data")
                .cloned()
                .ok_or_else(|| error("invalidResponse"))?,
        )
        .map_err(|_| error("invalidResponse"))?;
        if page_data.page != page
            || page_data.page_size == 0
            || page_data.items.len() > page_data.page_size
        {
            return Err(error("paginationInvalid"));
        }
        if page_data
            .items
            .iter()
            .any(|token| token.user_id != self.user_id || token.id == 0)
        {
            return Err(error("invalidResponse"));
        }
        for token in &mut page_data.items {
            if token.group.is_empty() {
                token.group = self.user_group.clone();
            }
        }
        Ok(page_data)
    }

    pub async fn token_key(&self, id: u64) -> Result<String, String> {
        let response = self
            .request(Method::POST, &format!("/api/token/{id}/key"), "/keys")
            .send()
            .await
            .map_err(|_| error("network"))?;
        let body = read_json(response, "keyFailed").await?;
        normalize_key(
            body.pointer("/data/key")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalidResponse"))?,
        )
    }
}

fn normalize_key(raw: &str) -> Result<String, String> {
    let key = raw.trim();
    if key.is_empty()
        || key.contains(['*', '…'])
        || key.contains("...")
        || key.chars().any(char::is_whitespace)
    {
        return Err(error("keyMasked"));
    }
    Ok(if key.starts_with("sk-") {
        key.into()
    } else {
        format!("sk-{key}")
    })
}

#[cfg(test)]
#[path = "apiclub_tests.rs"]
mod tests;
