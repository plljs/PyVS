//! MemOS vector backend configuration contracts, distinct from execution.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DistanceMetric {
    Cosine,
    Euclidean,
    Dot,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QdrantConfig {
    pub collection_name: String,
    #[serde(default)]
    pub vector_dimension: Option<i64>,
    #[serde(default)]
    pub distance_metric: Option<DistanceMetric>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<i64>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}
fn max_length() -> i64 {
    65535
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MilvusConfig {
    pub uri: String,
    pub collection_name: Vec<String>,
    #[serde(default)]
    pub vector_dimension: Option<i64>,
    #[serde(default)]
    pub distance_metric: Option<DistanceMetric>,
    #[serde(default = "max_length")]
    pub max_length: i64,
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub password: String,
}
impl MilvusConfig {
    /// Runtime checks are stricter than the upstream data-only configuration parser.
    pub fn validate_runtime(&self, dimension_override: Option<usize>) -> Result<usize, String> {
        let url = url::Url::parse(&self.uri).map_err(|_| "invalid Milvus REST URI")?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "Milvus runtime requires an HTTP(S) REST URI; gRPC and Lite are unsupported".into(),
            );
        }
        if self.collection_name.is_empty()
            || self.collection_name.len() > 128
            || self.collection_name.iter().any(|name| {
                name.is_empty()
                    || name.len() > 255
                    || (!name.as_bytes()[0].is_ascii_alphabetic() && name.as_bytes()[0] != b'_')
                    || !name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            })
        {
            return Err("invalid Milvus runtime collection list".into());
        }
        let mut names = std::collections::HashSet::new();
        if self.collection_name.iter().any(|name| !names.insert(name)) {
            return Err("duplicate Milvus runtime collection names".into());
        }
        let configured = self
            .vector_dimension
            .map(|dimension| {
                usize::try_from(dimension).map_err(|_| "invalid Milvus vector dimension")
            })
            .transpose()?;
        if configured.is_some() && dimension_override.is_some() && configured != dimension_override
        {
            return Err("Milvus configured and runtime vector dimensions differ".into());
        }
        let dimension = configured
            .or(dimension_override)
            .ok_or("Milvus runtime requires a vector dimension")?;
        if !(1..=32768).contains(&dimension) || !(1..=65535).contains(&self.max_length) {
            return Err("invalid Milvus dimension or VARCHAR length".into());
        }
        if self.max_length != 65535 {
            return Err("upstream Milvus schema fixes VARCHAR max_length at 65535".into());
        }
        if self.user_name.contains(':')
            || self.user_name.is_empty() != self.password.is_empty()
            || self.user_name.contains(['\r', '\n'])
            || self.password.contains(['\r', '\n'])
        {
            return Err("invalid Milvus runtime authentication pair".into());
        }
        Ok(dimension)
    }
    pub fn runtime_distance(&self) -> &'static str {
        match self.distance_metric {
            Some(DistanceMetric::Cosine) => "cosine",
            Some(DistanceMetric::Dot) => "dot",
            _ => "euclidean",
        }
    }
}
#[derive(Clone)]
pub enum VectorDBConfigFactory {
    Qdrant(QdrantConfig),
    Milvus(MilvusConfig),
}
fn fields(value: &Value) -> Result<serde_json::Map<String, Value>, String> {
    let mut fields = value
        .as_object()
        .cloned()
        .ok_or("vector config must be an object")?;
    if fields
        .remove("model_schema")
        .is_some_and(|v| !v.is_string())
    {
        return Err("vector model_schema must be a string".into());
    }
    Ok(fields)
}
impl VectorDBConfigFactory {
    pub fn parse(value: &Value, memos_directory: &Path) -> Result<Self, String> {
        let mut root = fields(value)?;
        let backend = root
            .remove("backend")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or("missing vector backend")?;
        let config = root
            .remove("config")
            .ok_or("missing vector backend config")?;
        if !root.is_empty() {
            return Err("unknown vector factory field".into());
        }
        let config = Value::Object(fields(&config)?);
        match backend.as_str() {
            "qdrant" => {
                let mut parsed: QdrantConfig = serde_json::from_value(config)
                    .map_err(|_| "invalid Qdrant field, type or required value")?;
                if parsed.host.is_none()
                    && parsed.port.is_none()
                    && parsed.path.is_none()
                    && parsed.url.is_none()
                {
                    parsed.path = Some(
                        memos_directory
                            .join("qdrant")
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
                Ok(Self::Qdrant(parsed))
            }
            "milvus" => serde_json::from_value(config)
                .map(Self::Milvus)
                .map_err(|_| "invalid Milvus field, type or required value".into()),
            _ => Err("invalid vector backend".into()),
        }
    }
    pub fn to_value(&self) -> Value {
        match self {
            Self::Qdrant(config) => json!({"backend":"qdrant","config":config}),
            Self::Milvus(config) => json!({"backend":"milvus","config":config}),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_vector_configs_defaults_remote_and_collection_types() {
        let base = Path::new("D:/memos");
        let local = VectorDBConfigFactory::parse(
            &json!({"backend":"qdrant","config":{"collection_name":"memories"}}),
            base,
        )
        .unwrap();
        assert!(
            local.to_value()["config"]["path"]
                .as_str()
                .unwrap()
                .ends_with("qdrant")
        );
        for config in [
            json!({"collection_name":"memories","url":"https://example.com","api_key":"secret"}),
            json!({"collection_name":"memories","host":"localhost","port":6333}),
            json!({"collection_name":"memories","path":""}),
        ] {
            let remote =
                VectorDBConfigFactory::parse(&json!({"backend":"qdrant","config":config}), base)
                    .unwrap();
            assert_eq!(
                VectorDBConfigFactory::parse(&remote.to_value(), base)
                    .unwrap()
                    .to_value(),
                remote.to_value()
            );
        }
        let milvus=VectorDBConfigFactory::parse(&json!({"backend":"milvus","config":{"collection_name":["a","b"],"uri":"http://localhost:19530","distance_metric":"dot"}}),base).unwrap();
        assert_eq!(milvus.to_value()["config"]["max_length"], 65535);
        for invalid in [
            json!({"backend":"milvus","config":{"collection_name":"a","uri":"x"}}),
            json!({"backend":"qdrant","config":{"collection_name":"a","distance_metric":"bad"}}),
            json!({"backend":"qdrant","config":{"api_key":"secret"}}),
        ] {
            let error = VectorDBConfigFactory::parse(&invalid, base).err().unwrap();
            assert!(!error.contains("secret"));
        }
    }
    #[test]
    fn milvus_runtime_dimensions_collections_and_secrets_are_checked_before_execution() {
        let base = Path::new("D:/memos");
        let parse = |config: Value| match VectorDBConfigFactory::parse(
            &json!({"backend":"milvus","config":config}),
            base,
        )
        .unwrap()
        {
            VectorDBConfigFactory::Milvus(config) => config,
            _ => unreachable!(),
        };
        let config = parse(
            json!({"collection_name":["a","b"],"uri":"https://milvus.example","distance_metric":"dot"}),
        );
        assert_eq!(config.validate_runtime(Some(3)).unwrap(), 3);
        assert_eq!(config.runtime_distance(), "dot");
        assert!(config.validate_runtime(None).is_err());
        for config in [
            json!({"collection_name":["a","a"],"uri":"https://milvus.example"}),
            json!({"collection_name":["a"],"uri":"local.db"}),
            json!({"collection_name":["a"],"uri":"grpc://milvus.example"}),
            json!({"collection_name":["a"],"uri":"https://user:private-secret@milvus.example"}),
            json!({"collection_name":["a"],"uri":"https://milvus.example","user_name":"","password":"private-secret"}),
            json!({"collection_name":["a"],"uri":"https://milvus.example","vector_dimension":2}),
        ] {
            let error = parse(config).validate_runtime(Some(3)).unwrap_err();
            assert!(!error.contains("private-secret"));
        }
    }
}
