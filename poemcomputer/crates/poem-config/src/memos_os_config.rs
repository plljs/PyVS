//! Composed native MemOS MOSConfig and MemOSConfigFactory contracts.
use crate::{
    memos_llm::LlmConfigFactory, memos_reader_config::MemReaderConfigFactory,
    memos_scheduler_config::SchedulerConfigFactory, memos_user_config::UserManagerConfigFactory,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MosSettings {
    pub user_id: String,
    pub session_id: String,
    pub max_turns_window: i64,
    pub top_k: i64,
    pub enable_textual_memory: bool,
    pub enable_activation_memory: bool,
    pub enable_parametric_memory: bool,
    pub enable_preference_memory: bool,
    pub enable_mem_scheduler: bool,
    #[serde(rename = "PRO_MODE")]
    pub pro_mode: bool,
}
impl Default for MosSettings {
    fn default() -> Self {
        Self {
            user_id: "root".into(),
            session_id: uuid::Uuid::new_v4().to_string(),
            max_turns_window: 15,
            top_k: 5,
            enable_textual_memory: true,
            enable_activation_memory: false,
            enable_parametric_memory: false,
            enable_preference_memory: false,
            enable_mem_scheduler: false,
            pro_mode: false,
        }
    }
}
#[derive(Clone)]
pub struct MosConfig {
    pub settings: MosSettings,
    pub chat_model: LlmConfigFactory,
    pub mem_reader: MemReaderConfigFactory,
    pub mem_scheduler: Option<SchedulerConfigFactory>,
    pub user_manager: UserManagerConfigFactory,
}
fn fields(value: &Value) -> Result<serde_json::Map<String, Value>, String> {
    let mut fields = value
        .as_object()
        .cloned()
        .ok_or("MOS configuration must be an object")?;
    if fields
        .remove("model_schema")
        .is_some_and(|value| !value.is_string())
    {
        return Err("MOS model_schema must be a string".into());
    }
    Ok(fields)
}
impl MosConfig {
    pub fn parse(
        value: &Value,
        base: &Path,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let mut config = fields(value)?;
        // Upstream's empty default factories cannot construct their required
        // backend fields; report required components directly rather than panic.
        let chat_model = LlmConfigFactory::parse(
            &config
                .remove("chat_model")
                .ok_or("missing MOS chat_model")?,
            environment,
        )?;
        let mem_reader = MemReaderConfigFactory::parse(
            &config
                .remove("mem_reader")
                .ok_or("missing MOS mem_reader")?,
            environment,
        )?;
        let mem_scheduler = config
            .remove("mem_scheduler")
            .filter(|value| !value.is_null())
            .map(|value| SchedulerConfigFactory::parse(&value, base, environment))
            .transpose()?;
        let user_manager = config
            .remove("user_manager")
            .map(|value| UserManagerConfigFactory::parse(&value))
            .transpose()?
            .unwrap_or_default();
        let settings = serde_json::from_value(Value::Object(config))
            .map_err(|_| "invalid MOS setting or unknown field")?;
        Ok(Self {
            settings,
            chat_model,
            mem_reader,
            mem_scheduler,
            user_manager,
        })
    }
    pub fn to_value(&self) -> Value {
        let mut value = serde_json::to_value(&self.settings).unwrap();
        value["chat_model"] = self.chat_model.to_value();
        value["mem_reader"] = self.mem_reader.to_value();
        value["mem_scheduler"] = self
            .mem_scheduler
            .as_ref()
            .map(|config| config.to_value())
            .unwrap_or(Value::Null);
        value["user_manager"] = self.user_manager.to_value();
        value
    }
}
#[derive(Clone)]
pub struct MemOSConfigFactory {
    pub config: MosConfig,
}
impl MemOSConfigFactory {
    pub fn parse(
        value: &Value,
        base: &Path,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let mut root = fields(value)?;
        let config = root
            .remove("config")
            .ok_or("missing MemOS factory config")?;
        if !root.is_empty() {
            return Err("unknown MemOS factory field".into());
        }
        Ok(Self {
            config: MosConfig::parse(&config, base, environment)?,
        })
    }
    pub fn to_value(&self) -> Value {
        json!({"config":self.config.to_value()})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn valid() -> Value {
        json!({"chat_model":{"backend":"ollama","config":{"model_name_or_path":"chat"}},"mem_reader":{"backend":"simple_struct","config":{"llm":{"backend":"ollama","config":{"model_name_or_path":"reader"}},"embedder":{"backend":"ollama","config":{"model_name_or_path":"embed"}},"chunker":{"backend":"markdown","config":{}},"created_at":"2026-10-12"}}})
    }
    #[test]
    fn memos_composed_config_roundtrip_unique_session_and_nested_validation() {
        let env = BTreeMap::new();
        let base = Path::new("D:/memos");
        let first = MosConfig::parse(&valid(), base, &env).unwrap();
        let second = MosConfig::parse(&valid(), base, &env).unwrap();
        assert_ne!(first.settings.session_id, second.settings.session_id);
        assert_eq!(first.settings.user_id, "root");
        assert!(first.settings.enable_textual_memory);
        assert!(!first.settings.pro_mode);
        assert_eq!(
            MosConfig::parse(&first.to_value(), base, &env)
                .unwrap()
                .to_value(),
            first.to_value()
        );
        let mut value = valid();
        value["mem_scheduler"] =
            json!({"backend":"optimized_scheduler","config":{"consume_batch":7}});
        value["PRO_MODE"] = json!(true);
        let wrapper = MemOSConfigFactory::parse(&json!({"config":value}), base, &env).unwrap();
        assert!(wrapper.config.settings.pro_mode);
        assert_eq!(
            wrapper
                .config
                .mem_scheduler
                .as_ref()
                .unwrap()
                .config
                .consume_batch,
            7
        );
        assert_eq!(
            MemOSConfigFactory::parse(&wrapper.to_value(), base, &env)
                .unwrap()
                .to_value(),
            wrapper.to_value()
        );
        for key in ["chat_model", "mem_reader"] {
            let mut value = valid();
            value.as_object_mut().unwrap().remove(key);
            assert!(MosConfig::parse(&value, base, &env).is_err());
        }
        let mut value = valid();
        value["enable_mem_scheduler"] = json!("true");
        assert!(MosConfig::parse(&value, base, &env).is_err());
        let mut value = valid();
        value["unexpected"] = json!("secret");
        let error = MosConfig::parse(&value, base, &env).err().unwrap();
        assert!(!error.contains("secret"));
    }
}
