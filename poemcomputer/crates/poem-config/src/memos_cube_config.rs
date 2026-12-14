//! Native cube contracts; unsupported memory configs fail explicitly.
use crate::memos_llm::LlmConfigFactory;
use crate::{
    memos_graph_config::GraphDBConfigFactory,
    memos_internet_config::InternetRetrieverConfigFactory,
    memos_reranker_config::RerankerConfigFactory,
};
use crate::{
    memos_reader_config::EmbedderConfigFactory, memos_vector_config::VectorDBConfigFactory,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn fields(value: &Value) -> Result<serde_json::Map<String, Value>, String> {
    let mut fields = value
        .as_object()
        .cloned()
        .ok_or("memory configuration must be an object")?;
    if fields
        .remove("model_schema")
        .is_some_and(|v| !v.is_string())
    {
        return Err("memory model_schema must be a string".into());
    }
    Ok(fields)
}
#[derive(Clone)]
pub struct MemoryConfigFactory {
    pub backend: String,
    pub cube_id: Option<String>,
    pub memory_filename: Option<String>,
    pub extractor_llm: Option<LlmConfigFactory>,
    pub vector_db: Option<VectorDBConfigFactory>,
    pub embedder: Option<EmbedderConfigFactory>,
    // Backend-specific settings can contain several model configurations. Keep
    // absent backends pointer-sized: cubes carry four memory slots and their
    // configuration is moved through snapshot loading and default merging.
    pub tree: Option<Box<TreeMemoryConfig>>,
    pub feedback: Option<Box<FeedbackMemoryConfig>>,
    pub preference: Option<Box<PreferenceMemoryConfig>>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TreeSettings {
    pub reorganize: Option<bool>,
    pub memory_size: Option<serde_json::Map<String, Value>>,
    pub search_strategy: Option<serde_json::Map<String, Value>>,
    pub mode: Option<String>,
    pub include_embedding: Option<bool>,
}
impl Default for TreeSettings {
    fn default() -> Self {
        Self {
            reorganize: Some(false),
            memory_size: None,
            search_strategy: None,
            mode: Some("sync".into()),
            include_embedding: Some(false),
        }
    }
}
#[derive(Clone)]
pub struct TreeMemoryConfig {
    pub dispatcher_llm: LlmConfigFactory,
    pub graph_db: GraphDBConfigFactory,
    pub reranker: Option<RerankerConfigFactory>,
    pub internet_retriever: Option<InternetRetrieverConfigFactory>,
    pub settings: TreeSettings,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FeedbackSettings {
    pub reorganize: Option<bool>,
    pub memory_size: Option<serde_json::Map<String, Value>>,
}
impl Default for FeedbackSettings {
    fn default() -> Self {
        Self {
            reorganize: Some(false),
            memory_size: None,
        }
    }
}
#[derive(Clone)]
pub struct FeedbackMemoryConfig {
    pub graph_db: GraphDBConfigFactory,
    pub reranker: Option<RerankerConfigFactory>,
    pub mem_reader: crate::memos_reader_config::MemReaderConfigFactory,
    pub settings: FeedbackSettings,
}
#[derive(Clone)]
pub struct PreferenceMemoryConfig {
    pub extractor: crate::memos_preference_config::ExtractorConfigFactory,
    pub adder: crate::memos_preference_config::AdderConfigFactory,
    pub retriever: crate::memos_preference_config::RetrieverConfigFactory,
    pub reranker: Option<RerankerConfigFactory>,
}
impl Default for MemoryConfigFactory {
    fn default() -> Self {
        Self {
            backend: "uninitialized".into(),
            cube_id: None,
            memory_filename: None,
            extractor_llm: None,
            vector_db: None,
            embedder: None,
            tree: None,
            feedback: None,
            preference: None,
        }
    }
}
impl MemoryConfigFactory {
    pub fn parse(value: &Value, environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let directory = environment
            .get("MEMOS_DIR")
            .map(String::as_str)
            .unwrap_or(".");
        Self::parse_with_directory(value, environment, std::path::Path::new(directory))
    }
    pub fn parse_with_directory(
        value: &Value,
        environment: &BTreeMap<String, String>,
        directory: &std::path::Path,
    ) -> Result<Self, String> {
        let mut root = fields(value)?;
        let backend = root
            .remove("backend")
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or("memory backend must be a string")
            })
            .transpose()?
            .unwrap_or("uninitialized".into());
        let raw = root.remove("config").unwrap_or(json!({}));
        if !root.is_empty() {
            return Err("unknown memory factory field".into());
        }
        if !matches!(
            backend.as_str(),
            "uninitialized"
                | "local_activation"
                | "naive_text"
                | "general_text"
                | "tree_text"
                | "simple_tree_text"
                | "pref_text"
                | "simple_pref_text"
                | "mem_feedback"
                | "kv_cache"
                | "vllm_kv_cache"
                | "lora"
        ) {
            return Err("invalid memory configuration backend".into());
        }
        let mut config = fields(&raw)?;
        let cube_id = config
            .remove("cube_id")
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or("cube_id must be a string")
            })
            .transpose()?;
        let (memory_filename, extractor_llm) =
            if matches!(backend.as_str(), "uninitialized" | "local_activation") {
                (None, None)
            } else {
                let default = match backend.as_str() {
                    "naive_text" | "general_text" | "tree_text" | "simple_tree_text"
                    | "pref_text" | "simple_pref_text" => "textual_memory.json",
                    "lora" => "parametric_memory.adapter",
                    _ => "activation_memory.pickle",
                };
                let filename = if backend == "mem_feedback" {
                    None
                } else {
                    Some(
                        config
                            .remove("memory_filename")
                            .map(|v| {
                                v.as_str()
                                    .map(str::to_owned)
                                    .ok_or("memory_filename must be a string")
                            })
                            .transpose()?
                            .unwrap_or(default.into()),
                    )
                };
                let model = LlmConfigFactory::parse(
                    &config
                        .remove("extractor_llm")
                        .ok_or("missing memory extractor_llm")?,
                    environment,
                )?;
                if backend == "lora"
                    && !matches!(
                        model.backend.as_str(),
                        "huggingface" | "huggingface_singleton"
                    )
                {
                    return Err("LoRA requires a HuggingFace extractor".into());
                }
                if matches!(backend.as_str(), "kv_cache" | "vllm_kv_cache")
                    && !matches!(
                        model.backend.as_str(),
                        "huggingface" | "huggingface_singleton" | "vllm"
                    )
                {
                    return Err("KV cache requires HuggingFace or vLLM extractor".into());
                }
                (filename, Some(model))
            };
        let (vector_db, embedder) = if matches!(
            backend.as_str(),
            "general_text" | "pref_text" | "simple_pref_text"
        ) {
            let vector = VectorDBConfigFactory::parse(
                &config
                    .remove("vector_db")
                    .ok_or("missing general memory vector_db")?,
                directory,
            )?;
            let embedder = EmbedderConfigFactory::parse(
                &config
                    .remove("embedder")
                    .ok_or("missing general memory embedder")?,
            )?;
            (Some(vector), Some(embedder))
        } else {
            (None, None)
        };
        let mut embedder = embedder;
        let tree = if matches!(backend.as_str(), "tree_text" | "simple_tree_text") {
            let dispatcher_llm = LlmConfigFactory::parse(
                &config
                    .remove("dispatcher_llm")
                    .ok_or("missing tree dispatcher_llm")?,
                environment,
            )?;
            embedder = Some(EmbedderConfigFactory::parse(
                &config.remove("embedder").ok_or("missing tree embedder")?,
            )?);
            let graph_db = GraphDBConfigFactory::parse(
                &config.remove("graph_db").ok_or("missing tree graph_db")?,
                directory,
            )?;
            let reranker = config
                .remove("reranker")
                .filter(|v| !v.is_null())
                .map(|v| RerankerConfigFactory::parse(&v))
                .transpose()?;
            let internet_retriever = config
                .remove("internet_retriever")
                .filter(|v| !v.is_null())
                .map(|v| InternetRetrieverConfigFactory::parse(&v, environment))
                .transpose()?;
            let settings = serde_json::from_value(Value::Object(std::mem::take(&mut config)))
                .map_err(|_| "invalid tree memory setting or unknown field")?;
            Some(Box::new(TreeMemoryConfig {
                dispatcher_llm,
                graph_db,
                reranker,
                internet_retriever,
                settings,
            }))
        } else {
            None
        };
        let feedback = if backend == "mem_feedback" {
            embedder = Some(EmbedderConfigFactory::parse(
                &config
                    .remove("embedder")
                    .ok_or("missing feedback embedder")?,
            )?);
            let graph_db = GraphDBConfigFactory::parse(
                &config
                    .remove("graph_db")
                    .ok_or("missing feedback graph_db")?,
                directory,
            )?;
            let reranker = config
                .remove("reranker")
                .filter(|v| !v.is_null())
                .map(|v| RerankerConfigFactory::parse(&v))
                .transpose()?;
            let mem_reader = crate::memos_reader_config::MemReaderConfigFactory::parse(
                &config
                    .remove("mem_reader")
                    .ok_or("missing feedback mem_reader")?,
                environment,
            )?;
            let settings = serde_json::from_value(Value::Object(std::mem::take(&mut config)))
                .map_err(|_| "invalid feedback memory setting or unknown field")?;
            Some(Box::new(FeedbackMemoryConfig {
                graph_db,
                reranker,
                mem_reader,
                settings,
            }))
        } else {
            None
        };
        // simple_pref_text is an explicit native config extension: upstream only
        // registers its dependency-injected class, not a config-factory entry.
        let preference = if matches!(backend.as_str(), "pref_text" | "simple_pref_text") {
            use crate::memos_preference_config::*;
            let extractor = ExtractorConfigFactory::parse(
                &config
                    .remove("extractor")
                    .ok_or("missing preference extractor")?,
            )?;
            let adder = AdderConfigFactory::parse(
                &config.remove("adder").ok_or("missing preference adder")?,
            )?;
            let retriever = RetrieverConfigFactory::parse(
                &config
                    .remove("retriever")
                    .ok_or("missing preference retriever")?,
            )?;
            let reranker = config
                .remove("reranker")
                .filter(|v| !v.is_null())
                .map(|v| RerankerConfigFactory::parse(&v))
                .transpose()?;
            Some(Box::new(PreferenceMemoryConfig {
                extractor,
                adder,
                retriever,
                reranker,
            }))
        } else {
            None
        };
        if !config.is_empty() {
            return Err("unknown memory config field".into());
        }
        Ok(Self {
            backend,
            cube_id,
            memory_filename,
            extractor_llm,
            vector_db,
            embedder,
            tree,
            feedback,
            preference,
        })
    }
    pub fn to_value(&self) -> Value {
        let mut config = json!({"cube_id":self.cube_id});
        if let Some(filename) = &self.memory_filename {
            config["memory_filename"] = json!(filename);
        }
        if let Some(model) = &self.extractor_llm {
            config["extractor_llm"] = model.to_value();
        }
        if let Some(vector) = &self.vector_db {
            config["vector_db"] = vector.to_value();
        }
        if let Some(embedder) = &self.embedder {
            config["embedder"] = embedder.to_value();
        }
        if let Some(tree) = &self.tree {
            config.as_object_mut().unwrap().extend(
                serde_json::to_value(&tree.settings)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            config["dispatcher_llm"] = tree.dispatcher_llm.to_value();
            config["graph_db"] = tree.graph_db.to_value();
            config["reranker"] = tree
                .reranker
                .as_ref()
                .map(|v| v.to_value())
                .unwrap_or(Value::Null);
            config["internet_retriever"] = tree
                .internet_retriever
                .as_ref()
                .map(|v| v.to_value())
                .unwrap_or(Value::Null);
        }
        if let Some(feedback) = &self.feedback {
            config.as_object_mut().unwrap().extend(
                serde_json::to_value(&feedback.settings)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            config["graph_db"] = feedback.graph_db.to_value();
            config["mem_reader"] = feedback.mem_reader.to_value();
            config["reranker"] = feedback
                .reranker
                .as_ref()
                .map(|v| v.to_value())
                .unwrap_or(Value::Null);
        }
        if let Some(preference) = &self.preference {
            config["extractor"] = preference.extractor.to_value();
            config["adder"] = preference.adder.to_value();
            config["retriever"] = preference.retriever.to_value();
            config["reranker"] = preference
                .reranker
                .as_ref()
                .map(|v| v.to_value())
                .unwrap_or(Value::Null);
        }
        json!({"backend":self.backend,"config":config})
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CubeSettings {
    pub config_filename: String,
    pub user_id: String,
    pub cube_id: String,
}
impl Default for CubeSettings {
    fn default() -> Self {
        Self {
            config_filename: "config.json".into(),
            user_id: "default_user".into(),
            cube_id: {
                static DEFAULT_CUBE_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
                DEFAULT_CUBE_ID
                    .get_or_init(|| uuid::Uuid::new_v4().to_string())
                    .clone()
            },
        }
    }
}
#[derive(Clone)]
pub struct GeneralMemCubeConfig {
    pub settings: CubeSettings,
    pub text_mem: MemoryConfigFactory,
    pub act_mem: MemoryConfigFactory,
    pub para_mem: MemoryConfigFactory,
    pub pref_mem: MemoryConfigFactory,
}
impl GeneralMemCubeConfig {
    pub const MODEL_SCHEMA: &'static str = "memos.configs.mem_cube.GeneralMemCubeConfig";
    pub fn from_json_file(
        path: &std::path::Path,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let input: Value =
            serde_json::from_slice(&std::fs::read(path).map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())?;
        Self::parse_with_directory(
            &input,
            environment,
            path.parent().unwrap_or(std::path::Path::new(".")),
        )
    }
    /// Upstream default merge retains cube ownership and user-specific graph tenancy.
    pub fn merge_with_default(
        &self,
        default: &Self,
        environment: &BTreeMap<String, String>,
        directory: &std::path::Path,
    ) -> Result<Self, String> {
        let existing = self.to_value();
        let mut merged = default.to_value();
        let old = &existing["text_mem"]["config"]["graph_db"];
        let new = &merged["text_mem"]["config"]["graph_db"];
        let graph = if old.is_object() && new.is_object() {
            let mut config = if old["backend"] != new["backend"] {
                new["config"].clone()
            } else {
                old["config"].clone()
            };
            let config_object = config
                .as_object_mut()
                .ok_or("graph config must be an object")?;
            for (key, value) in new["config"]
                .as_object()
                .ok_or("graph config must be an object")?
            {
                if !matches!(key.as_str(), "auto_create" | "user_name" | "use_multi_db") {
                    config_object.insert(key.clone(), value.clone());
                }
            }
            for key in ["auto_create", "user_name", "use_multi_db"] {
                if let Some(value) = old["config"].get(key) {
                    config_object.insert(key.into(), value.clone());
                }
            }
            if old["backend"] == new["backend"]
                && new["config"]["use_multi_db"] == json!(false)
                && config_object
                    .get("use_multi_db")
                    .is_none_or(|value| value == &json!(true))
            {
                config_object.insert("use_multi_db".into(), json!(false));
                if new["backend"]
                    .as_str()
                    .is_some_and(|backend| backend.contains("neo4j"))
                    && config_object.contains_key("db_name")
                {
                    config_object.insert("user_name".into(), config_object["db_name"].clone());
                    config_object.insert("db_name".into(), new["config"]["db_name"].clone());
                }
            }
            Some(json!({"backend":new["backend"],"config":config}))
        } else {
            None
        };
        for key in ["user_id", "cube_id", "config_filename", "model_schema"] {
            merged[key] = existing[key].clone();
        }
        if let Some(graph) = graph {
            merged["text_mem"]["config"]["graph_db"] = graph;
        }
        Self::parse_with_directory(&merged, environment, directory)
    }
    pub fn parse(value: &Value, environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let directory = environment
            .get("MEMOS_DIR")
            .map(String::as_str)
            .unwrap_or(".");
        Self::parse_with_directory(value, environment, std::path::Path::new(directory))
    }
    pub fn parse_with_directory(
        value: &Value,
        environment: &BTreeMap<String, String>,
        directory: &std::path::Path,
    ) -> Result<Self, String> {
        let mut root = fields(value)?;
        let mut memory = |name: &str, allowed: &[&str]| -> Result<MemoryConfigFactory, String> {
            let parsed = root
                .remove(name)
                .map(|value| {
                    MemoryConfigFactory::parse_with_directory(&value, environment, directory)
                })
                .transpose()?
                .unwrap_or_default();
            if !allowed.contains(&parsed.backend.as_str()) {
                return Err(format!("invalid memory backend for {name}"));
            }
            Ok(parsed)
        };
        let text_mem = memory(
            "text_mem",
            &["naive_text", "general_text", "tree_text", "uninitialized"],
        )?;
        let act_mem = memory("act_mem", &["kv_cache", "vllm_kv_cache", "uninitialized"])?;
        let para_mem = memory("para_mem", &["lora", "uninitialized"])?;
        let pref_mem = memory(
            "pref_mem",
            &["pref_text", "simple_pref_text", "uninitialized"],
        )?;
        let settings = serde_json::from_value(Value::Object(root))
            .map_err(|_| "invalid cube setting or unknown field")?;
        Ok(Self {
            settings,
            text_mem,
            act_mem,
            para_mem,
            pref_mem,
        })
    }
    pub fn to_value(&self) -> Value {
        let mut value = serde_json::to_value(&self.settings).unwrap();
        value["model_schema"] = json!("memos.configs.mem_cube.GeneralMemCubeConfig");
        for (name, config) in [
            ("text_mem", &self.text_mem),
            ("act_mem", &self.act_mem),
            ("para_mem", &self.para_mem),
            ("pref_mem", &self.pref_mem),
        ] {
            value[name] = config.to_value();
        }
        value
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_preference_memory_nested_config_and_cube_roundtrip() {
        let env = BTreeMap::new();
        let component = json!({"backend":"naive","config":{}});
        let config = json!({"backend":"pref_text","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"model"}},"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},"vector_db":{"backend":"qdrant","config":{"collection_name":"preferences","url":"https://example.com"}},"extractor":component,"adder":component,"retriever":component,"reranker":{"backend":"cosine"}}});
        let parsed = MemoryConfigFactory::parse(&config, &env).unwrap();
        assert!(parsed.preference.is_some());
        assert_eq!(
            MemoryConfigFactory::parse(&parsed.to_value(), &env)
                .unwrap()
                .to_value(),
            parsed.to_value()
        );
        let cube = GeneralMemCubeConfig::parse(&json!({"pref_mem":config}), &env).unwrap();
        assert_eq!(
            GeneralMemCubeConfig::parse(&cube.to_value(), &env)
                .unwrap()
                .to_value(),
            cube.to_value()
        );
        for key in ["extractor", "adder", "retriever"] {
            let mut invalid = config.clone();
            invalid["config"].as_object_mut().unwrap().remove(key);
            assert!(MemoryConfigFactory::parse(&invalid, &env).is_err());
        }
        let mut invalid = config.clone();
        invalid["config"]["adder"]["config"]["extra"] = json!(true);
        assert!(MemoryConfigFactory::parse(&invalid, &env).is_err());
    }
    #[test]
    fn memos_simple_preference_config_extension_retains_backend_and_required_components() {
        let env = BTreeMap::new();
        let component = json!({"backend":"naive","config":{}});
        let config = json!({"backend":"simple_pref_text","config":{
            "extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"model"}},
            "embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},
            "vector_db":{"backend":"qdrant","config":{"collection_name":"preferences","url":"https://example.com"}},
            "extractor":component,"adder":component,"retriever":component}});
        let cube = GeneralMemCubeConfig::parse(&json!({"pref_mem":config}), &env).unwrap();
        let restored = GeneralMemCubeConfig::parse(&cube.to_value(), &env).unwrap();
        assert_eq!(restored.pref_mem.backend, "simple_pref_text");
        assert_eq!(restored.to_value(), cube.to_value());
        for key in [
            "extractor",
            "adder",
            "retriever",
            "embedder",
            "vector_db",
            "extractor_llm",
        ] {
            let mut incomplete = config.clone();
            incomplete["config"].as_object_mut().unwrap().remove(key);
            assert!(
                MemoryConfigFactory::parse(&incomplete, &env).is_err(),
                "{key}"
            );
        }
    }
    #[test]
    fn memos_feedback_configuration_required_reader_and_field_separation() {
        let env = BTreeMap::new();
        let model = json!({"backend":"ollama","config":{"model_name_or_path":"model"}});
        let embedder = json!({"backend":"ollama","config":{"model_name_or_path":"embed"}});
        let config = json!({"backend":"mem_feedback","config":{"extractor_llm":model,"embedder":embedder,"graph_db":{"backend":"neo4j","config":{"uri":"bolt://localhost","user":"u","password":"secret","db_name":"memos"}},"mem_reader":{"backend":"simple_struct","config":{"llm":model,"embedder":embedder,"chunker":{"backend":"markdown","config":{}},"created_at":"2026-10-12"}},"reorganize":null,"memory_size":{"WorkingMemory":20}}});
        let parsed = MemoryConfigFactory::parse(&config, &env).unwrap();
        assert!(parsed.memory_filename.is_none());
        assert!(
            parsed
                .feedback
                .as_ref()
                .unwrap()
                .settings
                .reorganize
                .is_none()
        );
        assert_eq!(
            MemoryConfigFactory::parse(&parsed.to_value(), &env)
                .unwrap()
                .to_value(),
            parsed.to_value()
        );
        for field in ["mem_reader", "embedder", "graph_db", "extractor_llm"] {
            let mut invalid = config.clone();
            invalid["config"].as_object_mut().unwrap().remove(field);
            assert!(MemoryConfigFactory::parse(&invalid, &env).is_err());
        }
        for field in [
            "memory_filename",
            "dispatcher_llm",
            "search_strategy",
            "mode",
        ] {
            let mut invalid = config.clone();
            invalid["config"][field] = json!("unexpected");
            assert!(MemoryConfigFactory::parse(&invalid, &env).is_err());
        }
    }
    #[test]
    fn memos_tree_memory_config_nested_roundtrip_and_optional_settings() {
        let env = BTreeMap::new();
        let directory = std::path::Path::new("D:/memos");
        for backend in ["tree_text", "simple_tree_text"] {
            let config = json!({"backend":backend,"config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"extract"}},"dispatcher_llm":{"backend":"ollama","config":{"model_name_or_path":"dispatch"}},"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},"graph_db":{"backend":"neo4j","config":{"uri":"bolt://localhost","user":"u","password":"secret","db_name":"memos"}},"reranker":{"backend":"cosine_local"},"internet_retriever":{"backend":"tavily","config":{"api_key":"secret"}},"memory_size":{"WorkingMemory":20},"search_strategy":{"bm25":true},"mode":null,"include_embedding":true}});
            let parsed =
                MemoryConfigFactory::parse_with_directory(&config, &env, directory).unwrap();
            assert!(parsed.tree.as_ref().unwrap().settings.mode.is_none());
            assert_eq!(
                MemoryConfigFactory::parse(&parsed.to_value(), &env)
                    .unwrap()
                    .to_value(),
                parsed.to_value()
            );
            for required in ["dispatcher_llm", "embedder", "graph_db"] {
                let mut invalid = config.clone();
                invalid["config"].as_object_mut().unwrap().remove(required);
                assert!(
                    MemoryConfigFactory::parse_with_directory(&invalid, &env, directory).is_err()
                );
            }
            let mut invalid = config.clone();
            invalid["config"]["memory_size"] = json!([]);
            assert!(MemoryConfigFactory::parse_with_directory(&invalid, &env, directory).is_err());
        }
    }
    #[test]
    fn memos_general_text_config_composes_models_vectors_and_cube() {
        let env = BTreeMap::new();
        let directory = std::path::Path::new("D:/memos");
        let config = json!({"backend":"general_text","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"reader"}},"vector_db":{"backend":"qdrant","config":{"collection_name":"memories"}},"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}}}});
        let parsed = MemoryConfigFactory::parse_with_directory(&config, &env, directory).unwrap();
        assert_eq!(
            parsed.memory_filename.as_deref(),
            Some("textual_memory.json")
        );
        assert!(
            parsed.vector_db.as_ref().unwrap().to_value()["config"]["path"]
                .as_str()
                .unwrap()
                .starts_with("D:")
        );
        assert_eq!(
            MemoryConfigFactory::parse(&parsed.to_value(), &env)
                .unwrap()
                .to_value(),
            parsed.to_value()
        );
        let cube = GeneralMemCubeConfig::parse_with_directory(
            &json!({"text_mem":config}),
            &env,
            directory,
        )
        .unwrap();
        assert_eq!(cube.text_mem.backend, "general_text");
        assert_eq!(
            GeneralMemCubeConfig::parse(&cube.to_value(), &env)
                .unwrap()
                .to_value(),
            cube.to_value()
        );
        for field in ["extractor_llm", "vector_db", "embedder"] {
            let mut missing = config.clone();
            missing["config"].as_object_mut().unwrap().remove(field);
            assert!(MemoryConfigFactory::parse_with_directory(&missing, &env, directory).is_err());
        }
        let mut invalid = config.clone();
        invalid["config"]["embedder"]["backend"] = json!("unknown");
        assert!(MemoryConfigFactory::parse_with_directory(&invalid, &env, directory).is_err());
    }
    #[test]
    fn memos_cube_config_defaults_backend_validation_and_roundtrip() {
        let env = BTreeMap::new();
        let first = GeneralMemCubeConfig::parse(&json!({}), &env).unwrap();
        let second = GeneralMemCubeConfig::parse(&json!({}), &env).unwrap();
        assert_eq!(first.settings.cube_id, second.settings.cube_id);
        assert_eq!(
            GeneralMemCubeConfig::parse(&first.to_value(), &env)
                .unwrap()
                .to_value(),
            first.to_value()
        );
        for backend in ["naive_text", "kv_cache", "vllm_kv_cache", "lora"] {
            let config = json!({"backend":backend,"config":{"extractor_llm":{"backend":"huggingface","config":{"model_name_or_path":"model"}}}});
            let parsed = MemoryConfigFactory::parse(&config, &env).unwrap();
            assert_eq!(
                MemoryConfigFactory::parse(&parsed.to_value(), &env)
                    .unwrap()
                    .to_value(),
                parsed.to_value()
            );
        }
        assert!(GeneralMemCubeConfig::parse(&json!({"text_mem":{"backend":"lora","config":{"extractor_llm":{"backend":"huggingface","config":{"model_name_or_path":"model"}}}}}),&env).is_err());
        assert!(MemoryConfigFactory::parse(&json!({"backend":"lora","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"model"}}}}),&env).is_err());
        assert!(
            MemoryConfigFactory::parse(&json!({"backend":"general_text","config":{}}), &env)
                .is_err()
        );
    }
}
