use serde::{Deserialize, Serialize};
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryEmbeddingConfig {
    #[serde(default = "default_provider")]
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub dimensions: Option<u32>,
    #[serde(default, alias = "base_url")]
    pub base_url: Option<String>,
    #[serde(default, alias = "api_key")]
    pub api_key: Option<String>,
    #[serde(default)]
    pub headers: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default = "default_chunk", alias = "chunk_size")]
    pub chunk_size: usize,
    #[serde(default, alias = "multi_modal")]
    pub multi_modal: bool,
}
fn default_chunk() -> usize {
    1
}
fn default_provider() -> String {
    "openai".into()
}
pub fn parse(value: &serde_json::Value) -> Result<MemoryEmbeddingConfig, String> {
    let mut config: MemoryEmbeddingConfig = serde_json::from_value(value.clone())
        .map_err(|_| "invalid memoryEmbedding fields".to_string())?;
    if !matches!(
        config.provider.as_str(),
        "openai" | "azure" | "ollama" | "ark"
    ) {
        return Err("invalid memoryEmbedding provider".into());
    }
    if config.chunk_size == 0 || config.chunk_size > 65536 {
        return Err("invalid memoryEmbedding chunkSize".into());
    }
    if config.provider != "ark" && (config.multi_modal || config.chunk_size != 1) {
        return Err("memoryEmbedding chunkSize/multiModal require Ark".into());
    }
    if config.provider == "ark" {
        config.dimensions = None;
        if config.model.is_empty() {
            config.model = "doubao-embedding-vision-250615".into();
        }
    }
    if config.provider == "ollama" {
        config.dimensions = None;
        if config.model.is_empty() {
            config.model = "nomic-embed-text:latest".into();
        }
    }
    if config.model.trim().is_empty() || config.dimensions.is_some_and(|d| d == 0 || d > 65536) {
        return Err("memoryEmbedding needs model and dimensions within 1..65536".into());
    }
    if config
        .base_url
        .as_ref()
        .is_some_and(|url| !url.starts_with("https://") && !url.starts_with("http://"))
    {
        return Err("memoryEmbedding baseUrl must be HTTP(S)".into());
    }
    if let Some(headers) = &config.headers {
        for (name, value) in headers {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
                || matches!(
                    name.to_ascii_lowercase().as_str(),
                    "host" | "content-length" | "transfer-encoding" | "connection"
                )
                || !value.as_str().is_some_and(|value| {
                    value
                        .bytes()
                        .all(|byte| byte == b'\t' || byte >= 32 && byte != 127)
                })
            {
                return Err("invalid memoryEmbedding header".into());
            }
        }
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_and_dimensions_are_validated() {
        assert!(parse(&serde_json::json!({"model":"embed","dimensions":2})).is_ok());
        assert!(parse(&serde_json::json!({"model":"embed","dimensions":0})).is_err());
        assert!(parse(&serde_json::json!({"model":""})).is_err());
        assert!(parse(&serde_json::json!({"model":"embed","unknown":true})).is_err());
    }
    #[test]
    fn ark_normalizes_model_dimensions_and_rejects_invalid_batch_configuration() {
        let config=parse(&serde_json::json!({"provider":"ark","model":"","dimensions":123,"chunkSize":2,"multiModal":true})).unwrap();
        assert_eq!(config.model, "doubao-embedding-vision-250615");
        assert_eq!(config.dimensions, None);
        assert_eq!(config.chunk_size, 2);
        assert!(config.multi_modal);
        for value in [
            serde_json::json!({"provider":"ark","model":"embed","chunkSize":0}),
            serde_json::json!({"provider":"ark","model":"embed","chunkSize":-1}),
            serde_json::json!({"model":"embed","multiModal":true}),
            serde_json::json!({"model":"embed","chunkSize":2}),
        ] {
            assert!(parse(&value).is_err());
        }
    }

    #[test]
    fn accepts_legacy_python_snake_case_embedding_fields() {
        let parsed = parse(&serde_json::json!({
            "provider": "openai",
            "model": "embed",
            "base_url": "https://embedding.example/v1",
            "api_key": "legacy-key",
            "chunk_size": 1,
            "multi_modal": false
        }))
        .unwrap();
        assert_eq!(
            parsed.base_url.as_deref(),
            Some("https://embedding.example/v1")
        );
        assert_eq!(parsed.api_key.as_deref(), Some("legacy-key"));
        let serialized = serde_json::to_value(parsed).unwrap();
        assert_eq!(serialized["baseUrl"], "https://embedding.example/v1");
        assert_eq!(serialized["apiKey"], "legacy-key");
    }
}
