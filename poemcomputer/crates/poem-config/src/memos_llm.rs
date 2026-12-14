//! Native MemOS LLM configuration factory. Provider execution is a separate layer.
use crate::memos_rate_limit::LlmRateLimitConfig;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn temperature() -> f64 {
    0.7
}
fn top_p() -> f64 {
    0.95
}
fn max_tokens() -> i64 {
    8192
}
fn top_k() -> i64 {
    50
}
fn yes() -> bool {
    true
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaseLlmConfig {
    pub model_name_or_path: String,
    #[serde(default = "temperature")]
    pub temperature: f64,
    #[serde(default = "max_tokens")]
    pub max_tokens: i64,
    #[serde(default = "top_p")]
    pub top_p: f64,
    #[serde(default = "top_k")]
    pub top_k: i64,
    #[serde(default)]
    pub remove_think_prefix: bool,
    #[serde(default)]
    pub default_headers: Option<serde_json::Map<String, Value>>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenAiConfig {
    pub api_key: String,
    pub api_base: String,
    pub rate_limit: Value,
    #[serde(default)]
    pub extra_body: Value,
    #[serde(default)]
    pub enable_thinking: Option<bool>,
    #[serde(default)]
    pub backup_client: bool,
    #[serde(default)]
    pub backup_api_key: Option<String>,
    #[serde(default)]
    pub backup_api_base: Option<String>,
    #[serde(default)]
    pub backup_model_name_or_path: Option<String>,
    #[serde(default)]
    pub backup_headers: Option<serde_json::Map<String, Value>>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponsesConfig {
    pub api_key: String,
    pub api_base: String,
    #[serde(default)]
    pub extra_body: Value,
    #[serde(default)]
    pub enable_thinking: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AzureConfig {
    pub api_key: String,
    pub base_url: String,
    pub api_version: String,
    #[serde(default)]
    pub extra_body: Value,
    #[serde(default)]
    pub enable_thinking: Option<bool>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AzureResponsesConfig {
    pub api_key: String,
    pub base_url: String,
    pub api_version: String,
    #[serde(default)]
    pub extra_body: Value,
    #[serde(default)]
    pub enable_thinking: Option<bool>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OllamaConfig {
    pub api_base: String,
    #[serde(default)]
    pub enable_thinking: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HuggingFaceConfig {
    #[serde(default)]
    pub do_sample: bool,
    #[serde(default = "yes")]
    pub add_generation_prompt: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VllmConfig {
    #[serde(default)]
    pub api_key: String,
    pub api_base: String,
    #[serde(default)]
    pub enable_thinking: bool,
    #[serde(default)]
    pub extra_body: Value,
}
#[derive(Clone)]
pub enum ProviderConfig {
    OpenAi(OpenAiConfig),
    Responses(ResponsesConfig),
    Azure(AzureConfig),
    AzureResponses(AzureResponsesConfig),
    Ollama(OllamaConfig),
    HuggingFace(HuggingFaceConfig),
    Vllm(VllmConfig),
}
#[derive(Clone)]
pub struct LlmConfigFactory {
    pub backend: String,
    pub common: BaseLlmConfig,
    pub provider: ProviderConfig,
    /// Optional per-operation model overrides. Missing roles use the base model.
    pub roles: BTreeMap<String, String>,
    /// Set only by role resolution, so legacy base models do not override shared API selection.
    pub resolved_role_model: Option<String>,
}
const COMMON: &[&str] = &[
    "model_name_or_path",
    "temperature",
    "max_tokens",
    "top_p",
    "top_k",
    "remove_think_prefix",
    "default_headers",
];
fn schema(map: &mut serde_json::Map<String, Value>) -> Result<(), String> {
    if map
        .remove("model_schema")
        .is_some_and(|value| !value.is_string())
    {
        return Err("model_schema must be a string".into());
    }
    Ok(())
}
fn decode<T: serde::de::DeserializeOwned>(
    map: serde_json::Map<String, Value>,
) -> Result<T, String> {
    serde_json::from_value(Value::Object(map))
        .map_err(|_| "invalid LLM configuration field, type or missing required value".into())
}
impl LlmConfigFactory {
    pub fn parse(value: &Value, environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut root = value
            .as_object()
            .cloned()
            .ok_or("LLM factory must be an object")?;
        schema(&mut root)?;
        let backend = root
            .remove("backend")
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or("LLM backend must be a string")?;
        let roles: BTreeMap<String, String> = match root.remove("roles") {
            None => BTreeMap::new(),
            Some(value) => serde_json::from_value(value)
                .map_err(|_| "LLM roles must map role names to model names")?,
        };
        if roles.values().any(|model| model.trim().is_empty()) {
            return Err("LLM role model names must not be empty".into());
        }
        let mut provider = root
            .remove("config")
            .and_then(|v| v.as_object().cloned())
            .ok_or("LLM config must be an object")?;
        if !root.is_empty() {
            return Err("unknown LLM factory field".into());
        }
        schema(&mut provider)?;
        let mut common = serde_json::Map::new();
        for key in COMMON {
            if let Some(value) = provider.remove(*key) {
                common.insert((*key).into(), value);
            }
        }
        let common: BaseLlmConfig = decode(common)?;
        if !common.temperature.is_finite() || !common.top_p.is_finite() {
            return Err("nonfinite LLM sampling setting".into());
        }
        let parsed = match backend.as_str() {
            "openai" | "qwen" | "deepseek" | "minimax" => {
                let base = match backend.as_str() {
                    "qwen" => "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
                    "deepseek" => "https://api.deepseek.com",
                    "minimax" => "https://api.minimax.io/v1",
                    _ => "https://api.openai.com/v1",
                };
                provider.entry("api_base").or_insert(json!(base));
                let rate = provider.remove("rate_limit").unwrap_or(json!({}));
                let rate = LlmRateLimitConfig::load(&rate, environment)?;
                provider.insert("rate_limit".into(), rate.to_value());
                ProviderConfig::OpenAi(decode(provider)?)
            }
            "openai_new" => {
                provider
                    .entry("api_base")
                    .or_insert(json!("https://api.openai.com/v1"));
                ProviderConfig::Responses(decode(provider)?)
            }
            "azure" => {
                provider
                    .entry("base_url")
                    .or_insert(json!("https://api.openai.azure.com/"));
                provider
                    .entry("api_version")
                    .or_insert(json!("2024-03-01-preview"));
                ProviderConfig::Azure(decode(provider)?)
            }
            "azure_new" => {
                provider
                    .entry("base_url")
                    .or_insert(json!("https://api.openai.azure.com/"));
                provider
                    .entry("api_version")
                    .or_insert(json!("2024-03-01-preview"));
                ProviderConfig::AzureResponses(decode(provider)?)
            }
            "ollama" => {
                provider
                    .entry("api_base")
                    .or_insert(json!("http://localhost:11434"));
                ProviderConfig::Ollama(decode(provider)?)
            }
            "huggingface" | "huggingface_singleton" => {
                ProviderConfig::HuggingFace(decode(provider)?)
            }
            "vllm" => {
                provider
                    .entry("api_base")
                    .or_insert(json!("http://localhost:8088/v1"));
                ProviderConfig::Vllm(decode(provider)?)
            }
            _ => return Err("invalid LLM backend".into()),
        };
        Ok(Self {
            backend,
            common,
            provider: parsed,
            roles,
            resolved_role_model: None,
        })
    }
    /// Return a config using the model assigned to `role`, or the base model
    /// when that role is not configured.
    pub fn resolve(&self, role: &str) -> Self {
        let mut resolved = self.clone();
        if let Some(model) = self.roles.get(role) {
            resolved.common.model_name_or_path = model.clone();
            resolved.resolved_role_model = Some(model.clone());
        }
        resolved
    }
    /// GUI role preferences override file roles; a blank model uses file defaults.
    pub fn resolve_with_preferences(
        &self,
        role: &str,
        preferences: &Value,
    ) -> Result<Self, String> {
        let mut resolved = self.resolve(role);
        if let Some(roles) = preferences.get("memos_llm_roles") {
            crate::runtime_preferences::validate_memos_roles(roles)?;
            if let Some(model) = roles
                .get(role)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
            {
                resolved.common.model_name_or_path = model.to_owned();
                resolved.resolved_role_model = Some(model.to_owned());
            }
        }
        Ok(resolved)
    }

    pub fn to_value(&self) -> Value {
        let mut config = serde_json::to_value(&self.common).unwrap();
        let provider = match &self.provider {
            ProviderConfig::OpenAi(v) => serde_json::to_value(v),
            ProviderConfig::Responses(v) => serde_json::to_value(v),
            ProviderConfig::Azure(v) => serde_json::to_value(v),
            ProviderConfig::AzureResponses(v) => serde_json::to_value(v),
            ProviderConfig::Ollama(v) => serde_json::to_value(v),
            ProviderConfig::HuggingFace(v) => serde_json::to_value(v),
            ProviderConfig::Vllm(v) => serde_json::to_value(v),
        }
        .unwrap();
        config
            .as_object_mut()
            .unwrap()
            .extend(provider.as_object().unwrap().clone());
        let mut value = json!({"backend":self.backend,"config":config});
        if !self.roles.is_empty() {
            value["roles"] = serde_json::to_value(&self.roles).unwrap();
        }
        value
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backend_factory_preserves_defaults_and_rejects_cross_backend_fields() {
        let env = BTreeMap::new();
        for backend in [
            "openai",
            "qwen",
            "deepseek",
            "minimax",
            "openai_new",
            "azure",
            "azure_new",
            "ollama",
            "huggingface",
            "huggingface_singleton",
            "vllm",
        ] {
            let mut config = json!({"model_name_or_path":"model"});
            if matches!(
                backend,
                "openai" | "qwen" | "deepseek" | "minimax" | "openai_new" | "azure" | "azure_new"
            ) {
                config["api_key"] = json!("test-secret");
            }
            let parsed =
                LlmConfigFactory::parse(&json!({"backend":backend,"config":config}), &env).unwrap();
            let normalized = parsed.to_value();
            assert_eq!(normalized["config"]["max_tokens"], 8192);
            assert_eq!(normalized["config"]["temperature"], 0.7);
            assert_eq!(
                LlmConfigFactory::parse(&normalized, &env)
                    .unwrap()
                    .to_value(),
                normalized
            );
            if backend == "qwen" {
                assert_eq!(
                    normalized["config"]["api_base"],
                    "https://dashscope-intl.aliyuncs.com/compatible-mode/v1"
                );
            }
            if backend == "huggingface" {
                assert_eq!(normalized["config"]["add_generation_prompt"], true);
            }
        }
        for bad in [
            json!({"backend":"unknown","config":{"model_name_or_path":"x"}}),
            json!({"backend":"openai","config":{"model_name_or_path":"x"}}),
            json!({"backend":"ollama","config":{"model_name_or_path":"x","api_key":"secret"}}),
            json!({"backend":"vllm","config":{"model_name_or_path":"x","temperature":"0.7"}}),
            json!({"backend":"openai_new","config":{"model_name_or_path":"x","api_key":"secret","enable_thinking":null}}),
            json!({"backend":"huggingface","config":{"model_name_or_path":"x","do_sample":1}}),
        ] {
            let error = LlmConfigFactory::parse(&bad, &env).err().unwrap();
            assert!(!error.contains("secret"));
        }
        let parsed=LlmConfigFactory::parse(&json!({"backend":"openai","config":{"model_name_or_path":"x","api_key":"key","backup_client":true,"backup_api_key":"backup","enable_thinking":null,"rate_limit":{"enabled":true,"rules":{"x":{"qps":2}}}}}),&env).unwrap();
        assert_eq!(
            parsed.to_value()["config"]["rate_limit"]["rules"]["x"]["qps"],
            2
        );
    }

    #[test]
    fn roles_override_model_without_changing_legacy_fallback() {
        let config = LlmConfigFactory::parse(
            &json!({
                "backend": "openai",
                "roles": {"dream": "large", "parse": "small"},
                "config": {"model_name_or_path": "default", "api_key": "key"}
            }),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(config.resolve("dream").common.model_name_or_path, "large");
        assert_eq!(
            config.resolve("missing").common.model_name_or_path,
            "default"
        );
        assert_eq!(config.to_value()["roles"]["parse"], "small");
    }
}
