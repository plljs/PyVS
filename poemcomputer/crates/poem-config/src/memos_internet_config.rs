//! MemOS internet retrieval configuration; does not perform network requests.
use crate::memos_reader_config::MemReaderConfigFactory;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn twenty() -> i64 {
    20
}
fn ten() -> i64 {
    10
}
fn bing() -> String {
    "https://api.bing.microsoft.com/v7.0/search".into()
}
fn basic() -> String {
    "basic".into()
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Google {
    api_key: String,
    search_engine_id: String,
    #[serde(default = "twenty")]
    max_results: i64,
    #[serde(default = "ten")]
    num_per_request: i64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bing {
    api_key: String,
    #[serde(default)]
    search_engine_id: Option<String>,
    #[serde(default = "bing")]
    endpoint: String,
    #[serde(default = "twenty")]
    max_results: i64,
    #[serde(default = "ten")]
    num_per_request: i64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Paged {
    api_key: String,
    #[serde(default)]
    search_engine_id: Option<String>,
    #[serde(default = "twenty")]
    max_results: i64,
    #[serde(default = "ten")]
    num_per_request: i64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tavily {
    api_key: String,
    #[serde(default)]
    search_engine_id: Option<String>,
    #[serde(default = "ten")]
    max_results: i64,
    #[serde(default = "basic")]
    search_depth: String,
    #[serde(default)]
    include_answer: bool,
}
#[derive(Clone)]
pub struct InternetRetrieverConfigFactory {
    pub backend: Option<String>,
    pub config: Option<Value>,
    pub reader: Option<MemReaderConfigFactory>,
}
fn fields(value: &Value) -> Result<serde_json::Map<String, Value>, String> {
    let mut fields = value
        .as_object()
        .cloned()
        .ok_or("internet configuration must be an object")?;
    if fields
        .remove("model_schema")
        .is_some_and(|v| !v.is_string())
    {
        return Err("internet model_schema must be a string".into());
    }
    Ok(fields)
}
fn decode<T: serde::de::DeserializeOwned + Serialize>(
    fields: serde_json::Map<String, Value>,
) -> Result<Value, String> {
    let config: T = serde_json::from_value(Value::Object(fields))
        .map_err(|_| "invalid internet backend field, type or required value")?;
    serde_json::to_value(config).map_err(|_| "cannot serialize internet backend config".into())
}
impl InternetRetrieverConfigFactory {
    pub fn parse(value: &Value, environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut root = fields(value)?;
        let backend = root
            .remove("backend")
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or("internet backend must be a string")
            })
            .transpose()?;
        let config = root.remove("config").filter(|v| !v.is_null());
        if !root.is_empty() {
            return Err("unknown internet factory field".into());
        }
        let Some(name) = &backend else {
            if config.as_ref().is_some_and(|v| !v.is_object()) {
                return Err("disabled internet config must be an object".into());
            }
            return Ok(Self {
                backend,
                config,
                reader: None,
            });
        };
        let mut map = fields(&config.ok_or("missing internet backend config")?)?;
        let reader = if matches!(name.as_str(), "xinyu" | "bocha") {
            Some(MemReaderConfigFactory::parse(
                &map.remove("reader")
                    .ok_or("missing internet reader config")?,
                environment,
            )?)
        } else {
            None
        };
        let config = match name.as_str() {
            "google" => decode::<Google>(map)?,
            "bing" => decode::<Bing>(map)?,
            "xinyu" | "bocha" => decode::<Paged>(map)?,
            "tavily" => decode::<Tavily>(map)?,
            _ => return Err("invalid internet backend".into()),
        };
        Ok(Self {
            backend,
            config: Some(config),
            reader,
        })
    }
    pub fn to_value(&self) -> Value {
        let mut config = self.config.clone();
        if let Some(reader) = &self.reader {
            config.as_mut().unwrap()["reader"] = reader.to_value();
        }
        json!({"backend":self.backend,"config":config})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_internet_factory_defaults_disabled_and_nested_reader() {
        let env = BTreeMap::new();
        assert_eq!(
            InternetRetrieverConfigFactory::parse(&json!({}), &env)
                .unwrap()
                .to_value(),
            json!({"backend":null,"config":null})
        );
        let reader = json!({"backend":"simple_struct","config":{"llm":{"backend":"ollama","config":{"model_name_or_path":"main"}},"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},"chunker":{"backend":"markdown","config":{}},"created_at":"2026-10-12"}});
        for backend in ["google", "bing", "xinyu", "bocha", "tavily"] {
            let mut config = json!({"api_key":"secret"});
            if backend == "google" {
                config["search_engine_id"] = json!("cx");
            }
            if matches!(backend, "xinyu" | "bocha") {
                config["reader"] = reader.clone();
            }
            let parsed = InternetRetrieverConfigFactory::parse(
                &json!({"backend":backend,"config":config}),
                &env,
            )
            .unwrap();
            assert_eq!(
                InternetRetrieverConfigFactory::parse(&parsed.to_value(), &env)
                    .unwrap()
                    .to_value(),
                parsed.to_value()
            );
            assert_eq!(
                parsed.to_value()["config"]["max_results"],
                if backend == "tavily" { 10 } else { 20 }
            );
        }
        for invalid in [
            json!({"backend":"google","config":{"api_key":"secret"}}),
            json!({"backend":"bocha","config":{"api_key":"secret"}}),
            json!({"backend":"bing","config":{"api_key":"secret","unexpected":1}}),
        ] {
            let error = InternetRetrieverConfigFactory::parse(&invalid, &env)
                .err()
                .unwrap();
            assert!(!error.contains("secret"));
        }
    }
}
