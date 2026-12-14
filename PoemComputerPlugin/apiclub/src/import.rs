//! Talks to ai.apiclub.top with the session captured by the login window and maps the answer to
//! Poem API profiles. Pure functions are separated from the network calls so they can be tested.

use crate::login::Session;
use crate::profiles::NewProfile;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, AUTHORIZATION, COOKIE, REFERER, USER_AGENT};
use serde_json::{Map, Value, json};
use std::time::Duration;

const TIMEZONE: &str = "Asia%2FShanghai";
const DEFAULT_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36 Edg/157.0.0.0";

fn get(client: &Client, session: &Session, path_and_query: &str, referer: &str) -> Result<Value, String> {
    let ua = if session.user_agent.is_empty() { DEFAULT_UA } else { session.user_agent.as_str() };
    let response = client
        .get(format!("{}{}", crate::SITE, path_and_query))
        .header(USER_AGENT, ua)
        .header(ACCEPT, "application/json, text/plain, */*")
        .header(ACCEPT_LANGUAGE, "zh")
        .header(AUTHORIZATION, format!("Bearer {}", session.token))
        .header(COOKIE, &session.cookie_header)
        .header(REFERER, format!("{}{}", crate::SITE, referer))
        .header("x-user-ui-request", "1")
        .send()
        .map_err(|e| format!("请求失败：{e}"))?;
    let status = response.status();
    let body: Value = response.json().map_err(|e| format!("响应不是有效 JSON（HTTP {status}）：{e}"))?;
    if !status.is_success() || body.get("code").and_then(Value::as_i64).unwrap_or(0) != 0 {
        let message = body.get("message").and_then(Value::as_str).unwrap_or("未知错误");
        return Err(format!("服务端返回错误（HTTP {status}）：{message}"));
    }
    Ok(body.get("data").cloned().unwrap_or(Value::Null))
}

pub fn fetch_keys(client: &Client, session: &Session) -> Result<Vec<Value>, String> {
    let query = format!(
        "/api/v1/keys?page=1&page_size=50&sort_by=created_at&sort_order=desc&timezone={TIMEZONE}"
    );
    let data = get(client, session, &query, "/keys")?;
    Ok(data.get("items").and_then(Value::as_array).cloned().unwrap_or_default())
}

pub fn fetch_plaza(client: &Client, session: &Session) -> Result<Vec<Value>, String> {
    let query = format!("/api/v1/model-plaza?timezone={TIMEZONE}");
    let data = get(client, session, &query, "/model-plaza?embedded=1")?;
    Ok(data.get("groups").and_then(Value::as_array).cloned().unwrap_or_default())
}

pub fn client() -> Result<Client, String> {
    Client::builder().timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())
}

/// Fetches keys and groups, then builds one profile per active key.
pub fn import(session: &Session) -> Result<Vec<NewProfile>, String> {
    let client = client()?;
    let keys = fetch_keys(&client, session)?;
    let groups = fetch_plaza(&client, session)?;
    Ok(build_profiles(&keys, &groups))
}

fn per_million(price: Option<f64>, multiplier: f64) -> Option<f64> {
    price.map(|p| round6(p * 1_000_000.0 * multiplier))
}

fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// Largest finite context bound across the price tiers (`max_tokens: null` means unbounded and
/// is ignored). `None` when the model has no tiers.
fn context_window(pricing: &Value) -> Option<u32> {
    pricing
        .get("intervals")?
        .as_array()?
        .iter()
        .filter_map(|tier| tier.get("max_tokens").and_then(Value::as_u64))
        .max()
        .and_then(|n| u32::try_from(n).ok())
}

fn as_id(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string).or_else(|| value.as_i64().map(|n| n.to_string()))
}

fn model_list<'a>(value: &'a Value) -> Option<&'a Vec<Value>> {
    ["models", "model_list", "available_models"]
        .iter()
        .find_map(|field| value.get(*field).and_then(Value::as_array))
}

fn model_name(model: &Value) -> Option<&str> {
    model.as_str().or_else(|| {
        ["name", "model_name", "model", "id"]
            .iter()
            .find_map(|field| model.get(*field).and_then(Value::as_str))
    })
}

/// One profile per active key. Only token-billed models are imported; their prices are the
/// plaza's per-token prices times the group's rate multiplier (what the account is charged),
/// expressed per million tokens.
pub fn build_profiles(keys: &[Value], groups: &[Value]) -> Vec<NewProfile> {
    let mut out = Vec::new();
    let mut ids = Vec::new();
    for key in keys {
        if key.get("status").and_then(Value::as_str) != Some("active") {
            continue;
        }
        let Some(secret) = key.get("key").and_then(Value::as_str).filter(|k| !k.is_empty()) else { continue };
        let group_id = key.get("group_id").and_then(as_id)
            .or_else(|| key.pointer("/group/id").and_then(as_id));
        let plaza_group = group_id.as_deref().and_then(|id| groups.iter().find(|g| {
            g.get("id").and_then(as_id).as_deref() == Some(id)
        }));
        let attached_group = key.get("group").filter(|group| group.is_object());
        let multiplier = plaza_group
            .and_then(|g| g.get("rate_multiplier"))
            .or_else(|| key.pointer("/group/rate_multiplier"))
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        let key_name = key.get("name").and_then(Value::as_str).unwrap_or("");
        let id = key.get("id").and_then(Value::as_i64).unwrap_or(0);

        let mut models = Vec::new();
        let mut settings = Map::new();
        let listed_models = plaza_group.and_then(model_list)
            .or_else(|| attached_group.and_then(model_list))
            .or_else(|| model_list(key));
        for model in listed_models.into_iter().flatten() {
            let Some(name) = model_name(model).filter(|name| !name.trim().is_empty()) else { continue };
            let pricing = model.get("pricing").unwrap_or(model);
            if pricing.get("billing_mode").and_then(Value::as_str)
                .or_else(|| pricing.get("billing_type").and_then(Value::as_str))
                .is_some_and(|mode| mode != "token" && mode != "tokens") {
                continue;
            }
            let mut entry = Map::new();
            if let Some(v) = per_million(pricing.get("input_price").and_then(Value::as_f64), multiplier) {
                entry.insert("input_price_per_million".into(), json!(v));
            }
            if let Some(v) = per_million(pricing.get("output_price").and_then(Value::as_f64), multiplier) {
                entry.insert("output_price_per_million".into(), json!(v));
            }
            if let Some(v) = context_window(pricing) {
                entry.insert("context_window".into(), json!(v));
            }
            models.push(name.to_string());
            settings.insert(name.to_string(), Value::Object(entry));
        }
        // One key = one provider, named after the key. Keys sharing a name get their id appended.
        let label = if key_name.is_empty() { format!("#{id}") } else { key_name.to_string() };
        ids.push(id);
        out.push(NewProfile {
            name: format!("Helunox {label}"),
            api_key: secret.to_string(),
            models,
            model_settings: settings,
        });
    }
    let mut counts = std::collections::HashMap::new();
    for profile in &out {
        *counts.entry(profile.name.clone()).or_insert(0usize) += 1;
    }
    for (profile, id) in out.iter_mut().zip(ids) {
        if counts[&profile.name] > 1 {
            profile.name = format!("{} #{id}", profile.name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Vec<Value>, Vec<Value>) {
        let keys = vec![
            json!({"id":1,"name":"a","key":"sk-1","group_id":15,"status":"active"}),
            json!({"id":2,"name":"b","key":"sk-2","group_id":15,"status":"disabled"}),
            json!({"id":3,"name":"c","key":"sk-3","group_id":99,"status":"active","group":{"name":"X","rate_multiplier":1}}),
        ];
        let groups = vec![json!({"id":15,"name":"国模","rate_multiplier":0.5,"models":[
            {"name":"m1","pricing":{"billing_mode":"token","input_price":0.000002,"output_price":0.00001,
              "intervals":[{"max_tokens":32000},{"max_tokens":128000},{"max_tokens":null}]}},
            {"name":"m2","pricing":{"billing_mode":"token","input_price":0.000001,"output_price":0.000004,"intervals":[]}},
            {"name":"ocr","pricing":{"billing_mode":"per_request","input_price":1.0,"output_price":1.0}}
        ]})];
        (keys, groups)
    }

    #[test]
    fn imports_only_active_keys_and_token_models() {
        let (keys, groups) = sample();
        let profiles = build_profiles(&keys, &groups);
        assert_eq!(profiles.len(), 2);
        let first = &profiles[0];
        assert_eq!(first.api_key, "sk-1");
        assert_eq!(first.models, vec!["m1", "m2"]);
        // 0.000002 * 1e6 * 0.5 = 1.0 ; 0.00001 * 1e6 * 0.5 = 5.0
        assert_eq!(first.model_settings["m1"]["input_price_per_million"], json!(1.0));
        assert_eq!(first.model_settings["m1"]["output_price_per_million"], json!(5.0));
        assert_eq!(first.model_settings["m1"]["context_window"], json!(128000));
        assert!(first.model_settings["m2"].get("context_window").is_none());
    }

    #[test]
    fn provider_is_named_after_the_key_and_duplicates_get_the_id() {
        let (mut keys, groups) = sample();
        assert_eq!(build_profiles(&keys, &groups)[0].name, "Helunox a");
        keys[2]["name"] = json!("a");
        let names: Vec<_> = build_profiles(&keys, &groups).into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["Helunox a #1", "Helunox a #3"]);
    }

    #[test]
    fn key_whose_group_is_missing_from_the_plaza_still_imports_without_models() {
        let (keys, groups) = sample();
        let profiles = build_profiles(&keys, &groups);
        assert_eq!(profiles[1].api_key, "sk-3");
        assert!(profiles[1].models.is_empty());
        assert_eq!(profiles[1].name, "Helunox c");
    }

    #[test]
    fn imports_models_when_group_ids_are_strings_and_model_names_use_alias_fields() {
        let keys = vec![json!({
            "id": 4, "name": "alias", "key": "sk-4", "group_id": "15", "status": "active"
        })];
        let groups = vec![json!({
            "id": 15, "model_list": ["plain-model", {"model_name": "named-model"},
                {"id": "priced-model", "pricing": {"input_price": 0.000003, "output_price": 0.000006}}]
        })];
        let profiles = build_profiles(&keys, &groups);
        assert_eq!(profiles[0].models, vec!["plain-model", "named-model", "priced-model"]);
        assert_eq!(profiles[0].model_settings["priced-model"]["input_price_per_million"], json!(3.0));
    }

    #[test]
    fn imports_models_embedded_on_the_key_group_when_plaza_group_is_unavailable() {
        let keys = vec![json!({
            "id": 5, "name": "inline", "key": "sk-5", "status": "active",
            "group": {"id": 99, "models": [{"id": "inline-model"}]}
        })];
        let profiles = build_profiles(&keys, &[]);
        assert_eq!(profiles[0].models, vec!["inline-model"]);
    }
}
