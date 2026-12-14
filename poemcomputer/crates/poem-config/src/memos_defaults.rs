//! MemOS 2.0.33 mem_os/utils/default_config.py convenience configuration.
use crate::{memos_cube_config::GeneralMemCubeConfig, memos_os_config::MosConfig};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, path::Path};

/// Deliberately no Debug/Serialize implementation: this request owns a secret.
pub struct DefaultConfigRequest {
    pub api_key: String,
    pub api_base: String,
    pub text_mem_type: String,
    pub user_id: String,
    pub overrides: Map<String, Value>,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_helpers_match_unchanged_upstream_function_bodies() {
        let reference: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-default-configs.json"))
                .unwrap();
        for case in reference["cases"].as_array().unwrap() {
            let input = &case["request"];
            let request = DefaultConfigRequest {
                api_key: input["api_key"].as_str().unwrap().into(),
                api_base: input["api_base"].as_str().unwrap().into(),
                text_mem_type: input["text_mem_type"].as_str().unwrap().into(),
                user_id: input["user_id"].as_str().unwrap().into(),
                overrides: input["overrides"].as_object().unwrap().clone(),
            };
            assert_eq!(
                request.mos_value().unwrap(),
                case["mos"],
                "{} MOS",
                case["name"]
            );
            assert_eq!(
                request.cube_value().unwrap(),
                case["cube"],
                "{} Cube",
                case["name"]
            );
            let mos = request
                .mos_config(Path::new("."), &BTreeMap::new())
                .unwrap();
            assert_eq!(
                mos.settings.max_turns_window,
                request.get("max_turns_window", json!(20)).as_i64().unwrap()
            );
            let cube = request.cube_config(&BTreeMap::new()).unwrap();
            assert_eq!(cube.settings.user_id, request.user_id);
            assert_eq!(cube.text_mem.backend, request.text_mem_type);
        }
    }
    #[test]
    fn environment_defaults_and_invalid_nested_settings_remain_explicit() {
        assert!(DefaultConfigRequest::from_environment(&BTreeMap::new()).is_err());
        let environment = BTreeMap::from([("OPENAI_API_KEY".into(), "fixture".into())]);
        let mut request = DefaultConfigRequest::from_environment(&environment).unwrap();
        assert_eq!(request.user_id, "default_user");
        let cube = request.cube_value().unwrap();
        // Preserve upstream's distinct convenience IDs at the config boundary;
        // runtime bootstrap must explicitly resolve this inconsistency.
        assert_eq!(cube["cube_id"], "default_user_default_cube");
        assert_eq!(cube["text_mem"]["config"]["cube_id"], "default_user_cube");
        let (_, runtime_cube) = request
            .runtime_configs(Path::new("."), &environment)
            .unwrap();
        assert_eq!(
            runtime_cube.text_mem.cube_id.as_deref(),
            Some(runtime_cube.settings.cube_id.as_str())
        );
        // Normalization must not alter the raw upstream-compatible generator.
        assert_eq!(request.cube_value().unwrap(), cube);
        request.overrides.insert("chunk_size".into(), json!("bad"));
        assert!(request.mos_config(Path::new("."), &environment).is_err());
        request.overrides.clear();
        request
            .overrides
            .insert("cube_id".into(), json!("consistent"));
        let cube = request.cube_config(&environment).unwrap();
        assert_eq!(cube.settings.cube_id, cube.text_mem.cube_id.unwrap());
        request.text_mem_type = "naive_text".into();
        assert!(request.cube_value().is_err());
        let invalid = BTreeMap::from([
            ("OPENAI_API_KEY".into(), "fixture".into()),
            ("MOS_TEXT_MEM_TYPE".into(), "invalid".into()),
        ]);
        assert!(DefaultConfigRequest::from_environment(&invalid).is_err());
    }
    #[test]
    fn tree_runtime_pair_preserves_graph_scope_and_environment() {
        let environment = BTreeMap::from([
            ("OPENAI_API_KEY".into(), "fixture".into()),
            (
                "OPENAI_API_BASE".into(),
                "https://models.example.test/v1".into(),
            ),
            ("MOS_TEXT_MEM_TYPE".into(), "tree_text".into()),
        ]);
        let mut request = DefaultConfigRequest::from_environment(&environment).unwrap();
        request.user_id = "alice-bob".into();
        let raw = request.cube_value().unwrap();
        assert_eq!(
            raw["text_mem"]["config"]["graph_db"]["config"]["user_name"],
            "memosalicebob"
        );
        assert_eq!(
            request.mos_value().unwrap()["chat_model"]["config"]["api_base"],
            "https://models.example.test/v1"
        );
        let (_, runtime_cube) = request
            .runtime_configs(Path::new("."), &environment)
            .unwrap();
        assert_eq!(runtime_cube.text_mem.backend, "tree_text");
        assert!(runtime_cube.text_mem.cube_id.is_none());
        assert_eq!(request.cube_value().unwrap(), raw);
    }
}
impl DefaultConfigRequest {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            api_base: "https://api.openai.com/v1".into(),
            text_mem_type: "general_text".into(),
            user_id: "default_user".into(),
            overrides: Map::new(),
        }
    }
    pub fn from_environment(environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let key = environment
            .get("OPENAI_API_KEY")
            .filter(|key| !key.is_empty())
            .ok_or("OPENAI_API_KEY environment variable is required")?;
        let mut request = Self::new(key);
        if let Some(base) = environment.get("OPENAI_API_BASE") {
            request.api_base = base.clone();
        }
        if let Some(kind) = environment.get("MOS_TEXT_MEM_TYPE") {
            request.text_mem_type = kind.clone();
        }
        request.validate()?;
        Ok(request)
    }
    fn validate(&self) -> Result<(), String> {
        if !matches!(self.text_mem_type.as_str(), "general_text" | "tree_text") {
            return Err("default text memory must be general_text or tree_text".into());
        }
        Ok(())
    }
    fn get(&self, key: &str, fallback: Value) -> Value {
        self.overrides.get(key).cloned().unwrap_or(fallback)
    }
    fn enabled(&self, key: &str) -> bool {
        // Python truthiness for kwargs.get conditions (configuration parsing
        // subsequently validates the actual value when it is a model field).
        match self.overrides.get(key) {
            None | Some(Value::Null) => false,
            Some(Value::Bool(v)) => *v,
            Some(Value::Number(v)) => v.as_f64() != Some(0.0),
            Some(Value::String(v)) => !v.is_empty(),
            Some(Value::Array(v)) => !v.is_empty(),
            Some(Value::Object(v)) => !v.is_empty(),
        }
    }
    fn model(&self) -> Value {
        json!({"backend":"openai","config":{
            "model_name_or_path":self.get("model_name",json!("gpt-4o-mini")),
            "temperature":self.get("temperature",json!(0.8)),"max_tokens":self.get("max_tokens",json!(1024)),
            "top_p":self.get("top_p",json!(0.9)),"top_k":self.get("top_k",json!(50)),
            "remove_think_prefix":true,"api_key":self.api_key,"api_base":self.api_base
        }})
    }
    fn embedder(&self) -> Value {
        json!({"backend":"universal_api","config":{"provider":"openai","api_key":self.api_key,
            "model_name_or_path":self.get("embedder_model",json!("text-embedding-3-large")),"base_url":self.api_base}})
    }
    /// Raw convenience output before Pydantic/native model defaults are added.
    pub fn mos_value(&self) -> Result<Value, String> {
        self.validate()?;
        let mut value = json!({"user_id":self.user_id,"chat_model":self.model(),"mem_reader":{"backend":"simple_struct","config":{
            "llm":self.model(),"embedder":self.embedder(),"chunker":{"backend":"sentence","config":{
                "tokenizer_or_token_counter":"gpt2","chunk_size":self.get("chunk_size",json!(512)),"chunk_overlap":self.get("chunk_overlap",json!(128)),"min_sentences_per_chunk":1
            }}
        }},"enable_textual_memory":true,"enable_activation_memory":self.get("enable_activation_memory",json!(false)),
            "top_k":self.get("top_k",json!(5)),"max_turns_window":self.get("max_turns_window",json!(20)),"enable_mem_scheduler":self.get("enable_mem_scheduler",json!(false))});
        if self.enabled("enable_mem_scheduler") {
            value["mem_scheduler"] = json!({"backend":"general_scheduler","config":{
                "top_k":self.get("scheduler_top_k",json!(10)),"top_n":self.get("scheduler_top_n",json!(5)),
                "act_mem_update_interval":self.get("scheduler_act_mem_update_interval",json!(300)),
                "context_window_size":self.get("scheduler_context_window_size",json!(5)),
                "thread_pool_max_workers":self.get("scheduler_thread_pool_max_workers",json!(10)),
                "consume_interval_seconds":self.get("scheduler_consume_interval_seconds",json!(0.01)),
                "enable_parallel_dispatch":self.get("scheduler_enable_parallel_dispatch",json!(true)),"enable_activation_memory":true
            }});
        }
        Ok(value)
    }
    pub fn cube_value(&self) -> Result<Value, String> {
        self.validate()?;
        let text = if self.text_mem_type == "tree_text" {
            let tenant = format!("memos{}", self.user_id.replace(['-', '_'], ""));
            let multi = self.enabled("use_multi_db");
            let db = if multi {
                json!(tenant)
            } else {
                self.get("neo4j_db_name", json!("neo4j"))
            };
            let mut graph = json!({"uri":self.get("neo4j_uri",json!("bolt://localhost:7687")),"user":self.get("neo4j_user",json!("neo4j")),
                "db_name":db,"password":self.get("neo4j_password",json!("12345678")),"auto_create":self.get("neo4j_auto_create",json!(true)),
                "use_multi_db":self.get("use_multi_db",json!(false)),"embedding_dimension":self.get("embedding_dimension",json!(3072))});
            if !multi {
                graph["user_name"] = json!(tenant);
            }
            json!({"backend":"tree_text","config":{"extractor_llm":self.model(),"dispatcher_llm":self.model(),"graph_db":{"backend":"neo4j","config":graph},
                "embedder":self.embedder(),"reorganize":self.get("enable_reorganize",json!(false))}})
        } else {
            json!({"backend":"general_text","config":{"cube_id":self.get("cube_id",json!(format!("{}_cube",self.user_id))),
                "memory_filename":self.get("memory_filename",json!("textual_memory.json")),"extractor_llm":self.model(),
                "vector_db":{"backend":"qdrant","config":{"collection_name":self.get("collection_name",json!(format!("{}_collection",self.user_id))),
                    "vector_dimension":self.get("vector_dimension",json!(3072)),"distance_metric":"cosine"}},"embedder":self.embedder()}})
        };
        let mut activation = json!({});
        if self.enabled("enable_activation_memory") {
            if let Some(backend) = self
                .overrides
                .get("activation_memory_backend")
                .and_then(Value::as_str)
                .filter(|b| matches!(*b, "huggingface" | "huggingface_singleton" | "vllm"))
            {
                activation = json!({"backend":"kv_cache","config":{"memory_filename":self.get("activation_memory_filename",json!("activation_memory.pickle")),
                    "extractor_llm":{"backend":backend,"config":self.get("activation_memory_llm_config",json!({}))}}});
            }
        }
        Ok(
            json!({"user_id":self.user_id,"cube_id":self.get("cube_id",json!(format!("{}_default_cube",self.user_id))),"text_mem":text,"act_mem":activation,"para_mem":{}}),
        )
    }
    pub fn mos_config(
        &self,
        base: &Path,
        environment: &BTreeMap<String, String>,
    ) -> Result<MosConfig, String> {
        MosConfig::parse(&self.mos_value()?, base, environment)
    }
    pub fn cube_config(
        &self,
        environment: &BTreeMap<String, String>,
    ) -> Result<GeneralMemCubeConfig, String> {
        GeneralMemCubeConfig::parse(&self.cube_value()?, environment)
    }
    /// Configuration pair for a runtime that requires one canonical Cube ID.
    /// Keep cube_value/cube_config faithful to upstream; normalize only here.
    /// This builds configurations, not clients, storage, or a running MOS.
    pub fn runtime_configs(
        &self,
        base: &Path,
        environment: &BTreeMap<String, String>,
    ) -> Result<(MosConfig, GeneralMemCubeConfig), String> {
        let mos = self.mos_config(base, environment)?;
        let mut value = self.cube_value()?;
        if self.text_mem_type == "general_text" {
            value["text_mem"]["config"]["cube_id"] = value["cube_id"].clone();
        }
        let cube = GeneralMemCubeConfig::parse(&value, environment)?;
        Ok((mos, cube))
    }
}
