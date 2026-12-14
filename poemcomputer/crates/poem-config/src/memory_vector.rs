use serde::{Deserialize, Serialize};
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryVectorConfig {
    #[serde(default = "default_backend")]
    pub backend: String,
    #[serde(default = "default_distance")]
    pub distance: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    pub endpoint: String,
    pub collection: String,
    pub dimensions: u32,
    #[serde(default)]
    pub api_key: Option<String>,
}
fn default_backend() -> String {
    "qdrant".into()
}
fn default_distance() -> String {
    "cosine".into()
}
pub fn parse(value: &serde_json::Value) -> Result<MemoryVectorConfig, String> {
    let mut c: MemoryVectorConfig = serde_json::from_value(value.clone())
        .map_err(|_| "invalid memoryVector fields".to_string())?;
    if !matches!(c.backend.as_str(), "qdrant" | "milvus") {
        return Err("invalid memoryVector backend".into());
    }
    c.distance = match c.distance.as_str() {
        "cosine" => "cosine",
        "euclid" | "euclidean" | "l2" => "euclidean",
        "ip" | "dot" => "dot",
        _ => return Err("invalid memoryVector distance".into()),
    }
    .into();
    if c.backend == "qdrant" && (c.username.is_some() || c.password.is_some()) {
        return Err("Qdrant memoryVector uses apiKey instead of username/password".into());
    }
    if c.backend == "milvus" && c.api_key.is_some() {
        return Err("Milvus memoryVector uses username/password instead of apiKey".into());
    }
    if c.backend == "milvus"
        && (c.username.is_some() != c.password.is_some()
            || c.username.as_ref().is_some_and(|username| {
                username.contains(':') || username.chars().any(char::is_control)
            })
            || c.password
                .as_ref()
                .is_some_and(|password| password.chars().any(char::is_control))
            || c.username.as_deref().unwrap_or("").is_empty()
                != c.password.as_deref().unwrap_or("").is_empty())
    {
        return Err("invalid Milvus memoryVector authentication pair".into());
    }
    if c.backend == "milvus"
        && (c.collection.contains('-')
            || c.collection
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit()))
    {
        return Err("invalid Milvus collection name".into());
    }
    let endpoint = url::Url::parse(&c.endpoint).map_err(|_| "invalid memoryVector endpoint")?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err("memoryVector endpoint must be credential-free HTTP(S)".into());
    }
    if c.dimensions == 0
        || c.dimensions > if c.backend == "milvus" { 32768 } else { 65536 }
        || c.collection.is_empty()
        || c.collection.len() > 255
        || !c
            .collection
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("invalid memoryVector collection or dimensions".into());
    }
    Ok(c)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn distances_normalize_for_both_native_adapters_and_auth_is_never_ignored() {
        for backend in ["qdrant", "milvus"] {
            for (raw, expected) in [
                ("cosine", "cosine"),
                ("l2", "euclidean"),
                ("euclid", "euclidean"),
                ("euclidean", "euclidean"),
                ("ip", "dot"),
                ("dot", "dot"),
            ] {
                assert_eq!(parse(&json!({"backend":backend,"endpoint":"https://vector.example","collection":"memory","dimensions":2,"distance":raw})).unwrap().distance,expected)
            }
        }
        for value in [
            json!({"backend":"qdrant","username":"user","password":"private-secret"}),
            json!({"backend":"milvus","apiKey":"private-secret"}),
            json!({"backend":"milvus","username":"user"}),
            json!({"backend":"milvus","username":"","password":"private-secret"}),
            json!({"backend":"milvus","username":"user","password":"private-secret\n"}),
            json!({"backend":"milvus","dimensions":32769}),
            json!({"endpoint":"https://user:private-secret@vector.example"}),
        ] {
            let mut config =
                json!({"endpoint":"https://vector.example","collection":"memory","dimensions":2});
            config
                .as_object_mut()
                .unwrap()
                .extend(value.as_object().unwrap().clone());
            let error = parse(&config).err().unwrap();
            assert!(!error.contains("private-secret"));
        }
    }
}
