//! Native reader, embedder and chunker configuration contracts from MemOS.
use crate::memos_llm::LlmConfigFactory;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn factory(value: &Value) -> Result<(String, serde_json::Map<String, Value>), String> {
    let mut root = value
        .as_object()
        .cloned()
        .ok_or("component factory must be an object")?;
    schema(&mut root)?;
    let backend = root
        .remove("backend")
        .and_then(|v| v.as_str().map(str::to_string))
        .ok_or("missing component backend")?;
    let mut config = root
        .remove("config")
        .and_then(|v| v.as_object().cloned())
        .ok_or("component config must be an object")?;
    if !root.is_empty() {
        return Err("unknown component factory field".into());
    }
    schema(&mut config)?;
    Ok((backend, config))
}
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
        .map_err(|_| "invalid component field, type or required value".into())
}
fn yes() -> bool {
    true
}
fn embed_tokens() -> Option<i64> {
    Some(8192)
}
fn one() -> i64 {
    1
}
/// Upstream's parser factory currently registers only MarkItDown, whose
/// configuration has no fields beyond the excluded BaseConfig model_schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParserConfigFactory {
    pub backend: String,
}
impl ParserConfigFactory {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let (backend, config) = factory(value)?;
        if backend != "markitdown" {
            return Err("invalid parser backend".into());
        }
        if !config.is_empty() {
            return Err("unknown parser config field".into());
        }
        Ok(Self { backend })
    }
    pub fn to_value(&self) -> Value {
        json!({"backend":self.backend,"config":{}})
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbedderSettings {
    pub model_name_or_path: String,
    #[serde(default)]
    pub embedding_dims: Option<i64>,
    #[serde(default = "embed_tokens")]
    pub max_tokens: Option<i64>,
    #[serde(default)]
    pub headers_extra: Option<serde_json::Map<String, Value>>,
}
#[derive(Clone)]
pub struct EmbedderConfigFactory {
    pub backend: String,
    pub common: EmbedderSettings,
    pub provider: Value,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ollama {
    api_base: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ark {
    api_key: String,
    api_base: String,
    #[serde(default = "one")]
    chunk_size: i64,
    #[serde(default)]
    multi_modal: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SentenceTransformer {
    #[serde(default = "yes")]
    trust_remote_code: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Universal {
    provider: String,
    api_key: String,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    backup_client: bool,
    #[serde(default)]
    backup_base_url: Option<String>,
    #[serde(default)]
    backup_api_key: Option<String>,
    #[serde(default)]
    backup_headers_extra: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    backup_model_name_or_path: Option<String>,
}
impl EmbedderConfigFactory {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let (backend, mut config) = factory(value)?;
        let mut common = serde_json::Map::new();
        for key in [
            "model_name_or_path",
            "embedding_dims",
            "max_tokens",
            "headers_extra",
        ] {
            if let Some(value) = config.remove(key) {
                common.insert(key.into(), value);
            }
        }
        let common = decode(common)?;
        let provider = match backend.as_str() {
            "ollama" => {
                config
                    .entry("api_base")
                    .or_insert(json!("http://localhost:11434"));
                serde_json::to_value(decode::<Ollama>(config)?).unwrap()
            }
            "ark" => {
                config
                    .entry("api_base")
                    .or_insert(json!("https://ark.cn-beijing.volces.com/api/v3/"));
                serde_json::to_value(decode::<Ark>(config)?).unwrap()
            }
            "sentence_transformer" => {
                serde_json::to_value(decode::<SentenceTransformer>(config)?).unwrap()
            }
            "universal_api" => serde_json::to_value(decode::<Universal>(config)?).unwrap(),
            _ => return Err("invalid embedder backend".into()),
        };
        Ok(Self {
            backend,
            common,
            provider,
        })
    }
    pub fn to_value(&self) -> Value {
        let mut config = serde_json::to_value(&self.common).unwrap();
        config
            .as_object_mut()
            .unwrap()
            .extend(self.provider.as_object().unwrap().clone());
        json!({"backend":self.backend,"config":config})
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChunkerSettings {
    pub tokenizer_or_token_counter: String,
    pub chunk_size: i64,
    pub chunk_overlap: i64,
    pub min_sentences_per_chunk: i64,
    pub save_rawfile: bool,
}
impl Default for ChunkerSettings {
    fn default() -> Self {
        Self {
            tokenizer_or_token_counter: "gpt2".into(),
            chunk_size: 512,
            chunk_overlap: 128,
            min_sentences_per_chunk: 1,
            save_rawfile: true,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MarkdownSettings {
    pub headers_to_split_on: Vec<(String, String)>,
    pub strip_headers: bool,
    pub recursive: bool,
}
impl Default for MarkdownSettings {
    fn default() -> Self {
        Self {
            headers_to_split_on: vec![
                ("#".into(), "Header 1".into()),
                ("##".into(), "Header 2".into()),
                ("###".into(), "Header 3".into()),
            ],
            strip_headers: true,
            recursive: false,
        }
    }
}
#[derive(Clone)]
pub struct ChunkerConfigFactory {
    pub backend: String,
    pub common: ChunkerSettings,
    pub markdown: Option<MarkdownSettings>,
}
impl ChunkerConfigFactory {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let (backend, mut config) = factory(value)?;
        let mut common = serde_json::Map::new();
        for key in [
            "tokenizer_or_token_counter",
            "chunk_size",
            "chunk_overlap",
            "min_sentences_per_chunk",
            "save_rawfile",
        ] {
            if let Some(value) = config.remove(key) {
                common.insert(key.into(), value);
            }
        }
        let common = decode(common)?;
        let markdown = match backend.as_str() {
            "sentence" if config.is_empty() => None,
            "markdown" => Some(decode(config)?),
            "sentence" => return Err("unknown sentence chunker field".into()),
            _ => return Err("invalid chunker backend".into()),
        };
        Ok(Self {
            backend,
            common,
            markdown,
        })
    }
    pub fn to_value(&self) -> Value {
        let mut config = serde_json::to_value(&self.common).unwrap();
        if let Some(markdown) = &self.markdown {
            config.as_object_mut().unwrap().extend(
                serde_json::to_value(markdown)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        }
        json!({"backend":self.backend,"config":config})
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct ReaderOptions {
    created_at: String,
    remove_prompt_example: bool,
    chat_chunker: Option<serde_json::Map<String, Value>>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}
impl Default for ReaderOptions {
    fn default() -> Self {
        Self {
            created_at: chrono::Local::now()
                .naive_local()
                .format("%Y-%m-%dT%H:%M:%S%.6f")
                .to_string(),
            remove_prompt_example: false,
            chat_chunker: None,
            extra: Default::default(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct MultimodalOptions {
    direct_markdown_hostnames: Option<Vec<String>>,
    oss_config: Option<serde_json::Map<String, Value>>,
    skills_dir_config: Option<serde_json::Map<String, Value>>,
    memory_version_switch: String,
}
impl Default for MultimodalOptions {
    fn default() -> Self {
        Self {
            direct_markdown_hostnames: None,
            oss_config: None,
            skills_dir_config: None,
            memory_version_switch: "off".into(),
        }
    }
}
#[derive(Clone)]
pub struct MemReaderConfigFactory {
    pub backend: String,
    pub llm: LlmConfigFactory,
    pub general_llm: Option<LlmConfigFactory>,
    pub image_parser_llm: Option<LlmConfigFactory>,
    pub document_parser_llm: Option<LlmConfigFactory>,
    pub preference_extractor_llm: Option<LlmConfigFactory>,
    pub embedder: EmbedderConfigFactory,
    pub chunker: ChunkerConfigFactory,
    options: ReaderOptions,
    multimodal: Option<MultimodalOptions>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StrategyChatChunker {
    ContentLength { maximum: i64 },
    Session { size: usize, overlap: usize },
}
impl MemReaderConfigFactory {
    /// StrategyStruct consumes the inner config, not chat_chunker's backend.
    pub fn strategy_chat_chunker(&self) -> Result<StrategyChatChunker, String> {
        let outer = self
            .chat_chunker()
            .ok_or("strategy reader requires chat_chunker")?;
        let config = outer
            .get("config")
            .and_then(Value::as_object)
            .ok_or("strategy chat_chunker.config must be an object")?;
        let kind = config
            .get("chunk_type")
            .and_then(Value::as_str)
            .ok_or("strategy chat chunk_type must be a string")?;
        if kind == "content_length" {
            let maximum = config
                .get("chunk_length")
                .and_then(Value::as_i64)
                .ok_or("strategy chunk_length must be an integer")?;
            Ok(StrategyChatChunker::ContentLength { maximum })
        } else {
            let size = config
                .get("chunk_session")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .ok_or("strategy chunk_session must be a nonnegative integer")?;
            let overlap = config
                .get("chunk_overlap")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .ok_or("strategy chunk_overlap must be a nonnegative integer")?;
            if size == 0 || overlap >= size {
                return Err(
                    "strategy chunk_session must be positive and exceed chunk_overlap".into(),
                );
            }
            Ok(StrategyChatChunker::Session { size, overlap })
        }
    }
    pub fn remove_prompt_example(&self) -> bool {
        self.options.remove_prompt_example
    }
    pub fn memory_version_enabled(&self) -> bool {
        self.multimodal
            .as_ref()
            .is_some_and(|options| options.memory_version_switch == "on")
    }
    pub fn has_custom_chat_chunker(&self) -> bool {
        self.options.chat_chunker.is_some()
    }
    /// SimpleStruct accepts chat_chunker but never consumes it; StrategyStruct does.
    pub fn chat_chunker(&self) -> Option<&serde_json::Map<String, Value>> {
        self.options.chat_chunker.as_ref()
    }
    /// This is the only extra setting used by SimpleStruct's chat window iterator.
    pub fn chat_window_max_tokens(&self) -> Result<i64, String> {
        match self.options.extra.get("chat_window_max_tokens") {
            None => Ok(1024),
            Some(value) => value
                .as_i64()
                .ok_or_else(|| "simple reader chat_window_max_tokens must be an integer".into()),
        }
    }
    pub fn extra_options(&self) -> &serde_json::Map<String, Value> {
        &self.options.extra
    }
    pub fn parse(value: &Value, environment: &BTreeMap<String, String>) -> Result<Self, String> {
        let (backend, mut config) = factory(value)?;
        if !matches!(
            backend.as_str(),
            "simple_struct" | "strategy_struct" | "multimodal_struct"
        ) {
            return Err("invalid memory reader backend".into());
        }
        let llm = LlmConfigFactory::parse(
            &config.remove("llm").ok_or("missing reader llm")?,
            environment,
        )?;
        let mut optional = |key: &str| {
            config
                .remove(key)
                .filter(|value| !value.is_null())
                .map(|value| LlmConfigFactory::parse(&value, environment))
                .transpose()
        };
        let general_llm = optional("general_llm")?;
        let image_parser_llm = optional("image_parser_llm")?;
        let document_parser_llm = optional("document_parser_llm")?;
        let preference_extractor_llm = optional("preference_extractor_llm")?;
        let embedder = EmbedderConfigFactory::parse(
            &config.remove("embedder").ok_or("missing reader embedder")?,
        )?;
        let chunker = ChunkerConfigFactory::parse(
            &config.remove("chunker").ok_or("missing reader chunker")?,
        )?;
        let multimodal = if backend == "multimodal_struct" {
            let mut map = serde_json::Map::new();
            for key in [
                "direct_markdown_hostnames",
                "oss_config",
                "skills_dir_config",
                "memory_version_switch",
            ] {
                if let Some(value) = config.remove(key) {
                    map.insert(key.into(), value);
                }
            }
            let parsed: MultimodalOptions = decode(map)?;
            if !matches!(parsed.memory_version_switch.as_str(), "on" | "off") {
                return Err("memory_version_switch must be on or off".into());
            }
            Some(parsed)
        } else {
            None
        };
        let options: ReaderOptions = decode(config)?;
        let normalized = options.created_at.replacen(' ', "T", 1);
        if chrono::DateTime::parse_from_rfc3339(&normalized).is_err()
            && chrono::NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%dT%H:%M:%S%.f").is_err()
            && chrono::NaiveDate::parse_from_str(&normalized, "%Y-%m-%d").is_err()
        {
            return Err("invalid reader creation timestamp".into());
        }
        Ok(Self {
            backend,
            llm,
            general_llm,
            image_parser_llm,
            document_parser_llm,
            preference_extractor_llm,
            embedder,
            chunker,
            options,
            multimodal,
        })
    }
    pub fn general_model(&self) -> &LlmConfigFactory {
        self.general_llm.as_ref().unwrap_or(&self.llm)
    }
    pub fn vision_model(&self) -> &LlmConfigFactory {
        self.image_parser_llm
            .as_ref()
            .unwrap_or_else(|| self.general_model())
    }
    pub fn preference_model(&self) -> &LlmConfigFactory {
        self.preference_extractor_llm
            .as_ref()
            .unwrap_or_else(|| self.general_model())
    }
    pub fn to_value(&self) -> Value {
        let mut config = serde_json::to_value(&self.options).unwrap();
        for (key, model) in [
            ("general_llm", &self.general_llm),
            ("image_parser_llm", &self.image_parser_llm),
            ("document_parser_llm", &self.document_parser_llm),
            ("preference_extractor_llm", &self.preference_extractor_llm),
        ] {
            config[key] = model
                .as_ref()
                .map(|model| model.to_value())
                .unwrap_or(Value::Null);
        }
        config["llm"] = self.llm.to_value();
        config["embedder"] = self.embedder.to_value();
        config["chunker"] = self.chunker.to_value();
        if let Some(multimodal) = &self.multimodal {
            config.as_object_mut().unwrap().extend(
                serde_json::to_value(multimodal)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        }
        json!({"backend":self.backend,"config":config})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_factory_validates_upstream_empty_backend_config() {
        let value = json!({"backend":"markitdown","config":{}});
        assert_eq!(
            ParserConfigFactory::parse(&value).unwrap().to_value(),
            value
        );
        let annotated = json!({"backend":"markitdown","config":{"model_schema":"memos.configs.parser.MarkItDownParserConfig"},"model_schema":"memos.configs.parser.ParserConfigFactory"});
        assert_eq!(
            ParserConfigFactory::parse(&annotated).unwrap().to_value(),
            value
        );
        for invalid in [
            json!({}),
            json!({"backend":"markitdown"}),
            json!({"backend":"unknown","config":{}}),
            json!({"backend":"markitdown","config":null}),
            json!({"backend":"markitdown","config":{"api_key":"secret"}}),
            json!({"backend":"markitdown","config":{},"extra":true}),
            json!({"backend":"markitdown","config":{"model_schema":3}}),
        ] {
            let error = ParserConfigFactory::parse(&invalid).unwrap_err();
            assert!(!error.contains("secret"));
        }
    }
    #[test]
    fn reader_factories_normalize_nested_settings_and_model_fallbacks() {
        let env = BTreeMap::new();
        let llm = json!({"backend":"ollama","config":{"model_name_or_path":"main"}});
        for backend in ["simple_struct", "strategy_struct", "multimodal_struct"] {
            let value = json!({"backend":backend,"config":{"llm":llm,"embedder":{"backend":"sentence_transformer","config":{"model_name_or_path":"embed"}},"chunker":{"backend":"markdown","config":{}},"created_at":"2024-01-01T00:00:00Z","custom_option":{"x":1}}});
            let reader = MemReaderConfigFactory::parse(&value, &env).unwrap();
            assert_eq!(reader.vision_model().common.model_name_or_path, "main");
            let normalized = reader.to_value();
            assert_eq!(normalized["config"]["custom_option"]["x"], 1);
            assert_eq!(normalized["config"]["chunker"]["config"]["chunk_size"], 512);
            assert_eq!(
                MemReaderConfigFactory::parse(&normalized, &env)
                    .unwrap()
                    .to_value(),
                normalized
            );
        }
        for backend in ["ollama", "ark", "sentence_transformer", "universal_api"] {
            let mut config = json!({"model_name_or_path":"embed","max_tokens":null});
            if backend == "ark" || backend == "universal_api" {
                config["api_key"] = json!("secret");
            }
            if backend == "universal_api" {
                config["provider"] = json!("openai");
            }
            let parsed =
                EmbedderConfigFactory::parse(&json!({"backend":backend,"config":config})).unwrap();
            assert!(parsed.to_value()["config"]["max_tokens"].is_null());
            assert_eq!(
                EmbedderConfigFactory::parse(&parsed.to_value())
                    .unwrap()
                    .to_value(),
                parsed.to_value()
            );
        }
        assert!(
            ChunkerConfigFactory::parse(
                &json!({"backend":"sentence","config":{"headers_to_split_on":[]}})
            )
            .is_err()
        );
        assert!(EmbedderConfigFactory::parse(&json!({"backend":"ark","config":{"model_name_or_path":"x","api_key":"secret","multi_modal":"true"}})).is_err());
        let mut value = json!({"backend":"multimodal_struct","config":{"llm":llm,"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},"chunker":{"backend":"sentence","config":{}},"general_llm":{"backend":"ollama","config":{"model_name_or_path":"general"}},"memory_version_switch":"on"}});
        let reader = MemReaderConfigFactory::parse(&value, &env).unwrap();
        assert_eq!(
            reader.preference_model().common.model_name_or_path,
            "general"
        );
        value["config"]["memory_version_switch"] = json!("invalid");
        assert!(MemReaderConfigFactory::parse(&value, &env).is_err());
        value["config"]["memory_version_switch"] = json!("off");
        value["config"]["created_at"] = json!("bad date");
        assert!(MemReaderConfigFactory::parse(&value, &env).is_err());
    }
}
