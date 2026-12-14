//! Shared automatic MemOS query scheduling settings.
use serde::{Deserialize, Serialize};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySchedulerSettings {
    /// Optional upstream scheduler factory selecting the durable queue transport.
    pub transport: Option<serde_json::Value>,
    pub enabled: bool,
    pub top_k: usize,
    pub capacity: usize,
    pub retention: usize,
    pub retrieval_interval: f64,
    pub activation_interval: f64,
    pub activation_capacity: usize,
    pub activation: Option<serde_json::Value>,
    pub graph_resolution: bool,
    pub graph_optimization: bool,
    pub graph_optimization_interval: u64,
    /// Select the canonical SQLite graph or explicitly configured remote tree.
    pub graph_optimization_target: String,
}
impl Default for MemorySchedulerSettings {
    fn default() -> Self {
        Self {
            transport: None,
            enabled: false,
            top_k: 5,
            capacity: 30,
            retention: 5,
            retrieval_interval: 300.0,
            activation_interval: 300.0,
            activation_capacity: 20,
            activation: None,
            graph_resolution: false,
            graph_optimization: true,
            graph_optimization_interval: 100,
            graph_optimization_target: "canonical".into(),
        }
    }
}
impl MemorySchedulerSettings {
    pub fn parse(value: &serde_json::Value) -> Result<Self, String> {
        let result: Self = serde_json::from_value(value.clone())
            .map_err(|_| "invalid memory scheduler settings")?;
        if result.graph_optimization_interval == 0
            || !matches!(
                result.graph_optimization_target.as_str(),
                "canonical" | "neo4j" | "postgres" | "polardb"
            )
            || result.graph_optimization_interval > 86400
            || result.top_k == 0
            || result.capacity == 0
            || result.activation_capacity == 0
            || !result.retrieval_interval.is_finite()
            || result.retrieval_interval < 0.0
            || !result.activation_interval.is_finite()
            || result.activation_interval < 0.0
        {
            return Err("invalid memory scheduler capacity or interval".into());
        }
        result.activation_config()?;
        if let Some(transport) = &result.transport {
            crate::memos_scheduler_config::SchedulerConfigFactory::parse(
                transport,
                std::path::Path::new("."),
                &std::collections::BTreeMap::new(),
            )?;
        }
        Ok(result)
    }
    pub fn activation_config(
        &self,
    ) -> Result<Option<crate::memos_cube_config::MemoryConfigFactory>, String> {
        let Some(value) = &self.activation else {
            return Ok(None);
        };
        let config = crate::memos_cube_config::MemoryConfigFactory::parse(
            value,
            &std::collections::BTreeMap::new(),
        )?;
        if config.backend == "local_activation" {
            return Ok(Some(config));
        }
        let llm = config
            .extractor_llm
            .as_ref()
            .ok_or("automatic activation requires an extractor model")?;
        if llm.common.model_name_or_path.trim().is_empty() {
            return Err("activation requires a model".into());
        }
        match (&*config.backend, &llm.provider) {
            ("kv_cache", crate::memos_llm::ProviderConfig::HuggingFace(_)) => {}
            ("vllm_kv_cache", crate::memos_llm::ProviderConfig::Vllm(provider)) => {
                let endpoint = url::Url::parse(&provider.api_base)
                    .map_err(|_| "invalid activation endpoint")?;
                if !matches!(endpoint.scheme(), "http" | "https")
                    || endpoint.host_str().is_none()
                    || !endpoint.username().is_empty()
                    || endpoint.password().is_some()
                    || endpoint.query().is_some()
                    || endpoint.fragment().is_some()
                {
                    return Err("activation requires an HTTP(S) endpoint without credentials, query or fragment".into());
                }
                if let Some(headers) = &llm.common.default_headers {
                    for (name, value) in headers {
                        let name = http::header::HeaderName::from_bytes(name.as_bytes())
                            .map_err(|_| "invalid activation header name")?;
                        if matches!(
                            name.as_str(),
                            "host" | "content-length" | "transfer-encoding" | "connection"
                        ) {
                            return Err("activation transport header cannot be overridden".into());
                        }
                        http::header::HeaderValue::from_str(
                            value.as_str().ok_or("activation header must be a string")?,
                        )
                        .map_err(|_| "invalid activation header value")?;
                    }
                }
            }
            _ => {
                return Err("automatic activation requires kv_cache with a HuggingFace extractor or vllm_kv_cache with a vLLM extractor".into());
            }
        }
        Ok(Some(config))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_activation_requires_no_model_or_network_configuration() {
        let value = serde_json::json!({"enabled":true,"activation":{"backend":"local_activation","config":{}}});
        let settings = MemorySchedulerSettings::parse(&value).unwrap();
        let config = settings.activation_config().unwrap().unwrap();
        assert_eq!(config.backend, "local_activation");
        assert!(config.extractor_llm.is_none());
        assert!(MemorySchedulerSettings::parse(&serde_json::json!({"activation":{"backend":"local_activation","config":{"api_base":"http://localhost:8088"}}})).is_err());
        assert!(MemorySchedulerSettings::parse(&serde_json::json!({"activation_capacity":0,"activation":{"backend":"local_activation","config":{}}})).is_err());
    }
    #[test]
    fn settings_roundtrip_and_constraints() {
        let path = std::env::temp_dir().join(format!(
            "poem-memory-scheduler-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        crate::commands::config_set(&path, "memoryScheduler", r#"{"enabled":true,"top_k":7}"#)
            .unwrap();
        let project = crate::read_project_config_file(&path).unwrap();
        assert_eq!(project.legacy_extra["memoryScheduler"]["top_k"], 7);
        assert!(
            crate::commands::config_set(&path, "memoryScheduler", r#"{"capacity":0}"#).is_err()
        );
        assert_eq!(
            crate::read_project_config_file(&path).unwrap().legacy_extra["memoryScheduler"]["enabled"],
            true
        );
        crate::commands::config_reset(&path, "memoryScheduler").unwrap();
        assert!(
            !crate::read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("memoryScheduler")
        );
        std::fs::remove_file(path).unwrap();
        assert!(MemorySchedulerSettings::parse(&serde_json::json!({"enabled":"yes"})).is_err());
        assert!(MemorySchedulerSettings::parse(&serde_json::json!({"unknown":true})).is_err());
        let valid = serde_json::json!({"activation":{"backend":"vllm_kv_cache","config":{"extractor_llm":{"backend":"vllm","config":{"model_name_or_path":"model"}}}}});
        let parsed = MemorySchedulerSettings::parse(&valid).unwrap();
        assert!(parsed.activation_config().unwrap().is_some());
        let native = serde_json::json!({"activation":{"backend":"kv_cache","config":{"extractor_llm":{"backend":"huggingface","config":{"model_name_or_path":"local/model"}}}}});
        let native_parsed = MemorySchedulerSettings::parse(&native).unwrap();
        assert_eq!(
            native_parsed.activation_config().unwrap().unwrap().backend,
            "kv_cache"
        );
        let mut invalid = valid.clone();
        invalid["activation"]["backend"] = serde_json::json!("kv_cache");
        assert!(MemorySchedulerSettings::parse(&invalid).is_err());
        for headers in [
            serde_json::json!({"Host":"example.org"}),
            serde_json::json!({"x-test":4}),
            serde_json::json!({"x-test":"line\nbreak"}),
        ] {
            let mut invalid = valid.clone();
            invalid["activation"]["config"]["extractor_llm"]["config"]["default_headers"] = headers;
            assert!(MemorySchedulerSettings::parse(&invalid).is_err());
        }
        let mut invalid = valid;
        invalid["activation"]["config"]["extractor_llm"]["config"]["api_base"] =
            serde_json::json!("https://user:password@example.org/v1");
        assert!(MemorySchedulerSettings::parse(&invalid).is_err());
        assert!(
            MemorySchedulerSettings::parse(&serde_json::json!({"activation_interval":-1})).is_err()
        );
        assert!(
            MemorySchedulerSettings::parse(&serde_json::json!({"activation_capacity":0})).is_err()
        );
        assert!(
            MemorySchedulerSettings::parse(&serde_json::json!({"graph_optimization_interval":0}))
                .is_err()
        );
        assert!(
            MemorySchedulerSettings::parse(
                &serde_json::json!({"graph_optimization_interval":86401})
            )
            .is_err()
        );
        let graph=MemorySchedulerSettings::parse(&serde_json::json!({"enabled":true,"graph_optimization":false,"graph_optimization_interval":20})).unwrap();
        assert!(!graph.graph_optimization);
        assert_eq!(graph.graph_optimization_interval, 20);
    }
}
