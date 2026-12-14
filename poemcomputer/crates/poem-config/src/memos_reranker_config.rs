//! Upstream reranker config is intentionally an open backend-option map.
use serde_json::{Value, json};
use std::collections::HashMap;
#[derive(Clone)]
pub struct RerankerConfigFactory {
    pub backend: String,
    pub config: serde_json::Map<String, Value>,
}
#[derive(Clone)]
pub struct CosineOptions {
    pub level_weights: HashMap<String, f64>,
    pub level_field: String,
}
impl RerankerConfigFactory {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let root = value
            .as_object()
            .ok_or("reranker factory must be an object")?;
        // Accept the legacy flat endpoint shape used by older MemOS configs.
        // The runtime still applies its normal backend dispatch and network
        // policy after this normalization.
        let legacy_endpoint = root.get("endpoint").and_then(Value::as_str);
        let backend = root
            .get("backend")
            .and_then(Value::as_str)
            .or_else(|| legacy_endpoint.map(|_| "http_bge"))
            .ok_or("missing reranker backend")?
            .to_owned();
        let mut config = root
            .get("config")
            .map(|value| {
                value
                    .as_object()
                    .cloned()
                    .ok_or("reranker config must be an object")
            })
            .transpose()?
            .unwrap_or_default();
        if let Some(endpoint) = legacy_endpoint {
            config
                .entry("reranker_url")
                .or_insert_with(|| Value::String(endpoint.into()));
            if let Some(api_key) = root.get("apiKey").and_then(Value::as_str) {
                config
                    .entry("headers_extra")
                    .or_insert_with(|| json!({"authorization": format!("Bearer {api_key}")}));
            }
        }
        // Upstream BaseModel ignores root extras and accepts unregistered IDs;
        // actual runtime factory performs backend dispatch separately.
        Ok(Self { backend, config })
    }
    pub fn to_value(&self) -> Value {
        json!({"backend":self.backend,"config":self.config})
    }
    pub fn cosine_options(&self) -> Result<CosineOptions, String> {
        if !matches!(
            self.backend.to_lowercase().as_str(),
            "cosine_local" | "cosine"
        ) {
            return Err("cosine settings require a cosine backend".into());
        }
        let weights = self
            .config
            .get("level_weights")
            .filter(|value| !value.is_null())
            .map(|value| {
                serde_json::from_value::<HashMap<String, f64>>(value.clone())
                    .map_err(|_| "invalid reranker level weights")
            })
            .transpose()?
            .unwrap_or_default();
        let weights = if weights.is_empty() {
            HashMap::from([
                ("topic".into(), 1.0),
                ("concept".into(), 1.0),
                ("fact".into(), 1.0),
            ])
        } else {
            weights
        };
        if weights.values().any(|value| !value.is_finite()) {
            return Err("reranker weights must be finite".into());
        }
        let field = self
            .config
            .get("level_field")
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or("reranker level field must be a string")
            })
            .transpose()?
            .unwrap_or("background".into());
        Ok(CosineOptions {
            level_weights: weights,
            level_field: field,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_reranker_open_config_and_local_options() {
        let parsed=RerankerConfigFactory::parse(&json!({"backend":"Cosine","config":{"level_weights":{"fact":2.0},"level_field":"kind","extra":1},"ignored":true})).unwrap();
        assert_eq!(parsed.cosine_options().unwrap().level_weights["fact"], 2.0);
        assert_eq!(parsed.cosine_options().unwrap().level_field, "kind");
        assert_eq!(
            RerankerConfigFactory::parse(&parsed.to_value())
                .unwrap()
                .to_value(),
            parsed.to_value()
        );
        assert_eq!(
            RerankerConfigFactory::parse(&json!({"backend":"cosine_local"}))
                .unwrap()
                .cosine_options()
                .unwrap()
                .level_field,
            "background"
        );
        assert!(
            RerankerConfigFactory::parse(
                &json!({"backend":"http_bge","config":{"headers_extra":"secret"}})
            )
            .is_ok()
        );
        assert!(
            RerankerConfigFactory::parse(
                &json!({"backend":"cosine","config":{"level_weights":{"a":"secret"}}})
            )
            .unwrap()
            .cosine_options()
            .is_err()
        );
    }

    #[test]
    fn legacy_flat_endpoint_is_normalized_for_runtime() {
        let parsed = RerankerConfigFactory::parse(&json!({
            "endpoint": "http://127.0.0.1:8080/rerank",
            "apiKey": "secret"
        }))
        .unwrap();
        assert_eq!(parsed.backend, "http_bge");
        assert_eq!(
            parsed.config["reranker_url"],
            "http://127.0.0.1:8080/rerank"
        );
        assert_eq!(
            parsed.config["headers_extra"]["authorization"],
            "Bearer secret"
        );
    }
}
