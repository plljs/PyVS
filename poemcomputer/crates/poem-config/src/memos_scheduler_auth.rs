//! Native scheduler auth contracts. Secrets are never included in diagnostics.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RabbitMQConfig {
    pub host_name: String,
    pub user_name: String,
    pub password: String,
    pub virtual_host: String,
    pub erase_on_connect: bool,
    pub port: i64,
    pub exchange_name: String,
    pub exchange_type: String,
}
impl Default for RabbitMQConfig {
    fn default() -> Self {
        Self {
            host_name: String::new(),
            user_name: String::new(),
            password: String::new(),
            virtual_host: String::new(),
            erase_on_connect: true,
            port: 5672,
            exchange_name: "memos-fanout".into(),
            exchange_type: "fanout".into(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GraphDBAuthConfig {
    pub uri: String,
    pub user: String,
    pub password: String,
    pub db_name: String,
    pub auto_create: bool,
}
impl Default for GraphDBAuthConfig {
    fn default() -> Self {
        Self {
            uri: "bolt://localhost:7687".into(),
            user: "neo4j".into(),
            password: String::new(),
            db_name: "neo4j".into(),
            auto_create: true,
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpenAIConfig {
    pub api_key: String,
    pub base_url: String,
    pub default_model: String,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthConfig {
    pub rabbitmq: Option<RabbitMQConfig>,
    pub openai: Option<OpenAIConfig>,
    pub graph_db: Option<GraphDBAuthConfig>,
}
fn object(value: &Value) -> Result<serde_json::Map<String, Value>, String> {
    let mut fields = value
        .as_object()
        .cloned()
        .ok_or("auth config must be an object")?;
    if fields
        .remove("model_schema")
        .is_some_and(|value| !value.is_string())
    {
        return Err("auth model_schema must be a string".into());
    }
    Ok(fields)
}
impl RabbitMQConfig {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let parsed: Self = serde_json::from_value(Value::Object(object(value)?))
            .map_err(|_| "invalid RabbitMQ config field or type")?;
        if !(1..=65535).contains(&parsed.port) {
            return Err("RabbitMQ port out of range".into());
        }
        Ok(parsed)
    }
    pub fn from_environment(env: &BTreeMap<String, String>) -> Result<Self, String> {
        Self::parse(&environment_fields(
            "MEMSCHEDULER_RABBITMQ_",
            serde_json::to_value(Self::default()).unwrap(),
            env,
        )?)
    }
}
impl GraphDBAuthConfig {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let fields = object(value)?;
        let explicit_password = fields.contains_key("password");
        let parsed: Self = serde_json::from_value(Value::Object(fields))
            .map_err(|_| "invalid GraphDB config field or type")?;
        // Pydantic does not validate its invalid empty default, but it does
        // validate explicit values, including defaults passed by from_env.
        if explicit_password && parsed.password.chars().count() < 8 {
            return Err("GraphDB password must contain at least eight characters".into());
        }
        Ok(parsed)
    }
    pub fn from_environment(env: &BTreeMap<String, String>) -> Result<Self, String> {
        Self::parse(&environment_fields(
            "MEMSCHEDULER_GRAPHDBAUTH_",
            serde_json::to_value(Self::default()).unwrap(),
            env,
        )?)
    }
}
fn environment_fields(
    prefix: &str,
    mut defaults: Value,
    env: &BTreeMap<String, String>,
) -> Result<Value, String> {
    for (field, value) in defaults.as_object_mut().unwrap() {
        if let Some(raw) = env.get(&format!("{prefix}{}", field.to_uppercase())) {
            *value = if value.is_boolean() {
                json!(matches!(
                    raw.to_lowercase().as_str(),
                    "true" | "1" | "t" | "y" | "yes"
                ))
            } else if value.is_number() {
                json!(
                    raw.trim()
                        .parse::<i64>()
                        .map_err(|_| "invalid auth environment integer")?
                )
            } else {
                json!(raw)
            };
        }
    }
    Ok(defaults)
}
impl OpenAIConfig {
    pub fn parse(value: &Value) -> Result<Self, String> {
        serde_json::from_value(Value::Object(object(value)?))
            .map_err(|_| "invalid model auth field or type".into())
    }
    pub fn from_environment(env: &BTreeMap<String, String>) -> Self {
        let model = env
            .get("MEMSCHEDULER_MODEL")
            .filter(|value| !value.is_empty())
            .or_else(|| env.get("MEMREADER_GENERAL_MODEL"))
            .cloned()
            .unwrap_or_default();
        let normalized = model.trim().to_lowercase();
        let qwen = normalized.starts_with("qwen") || normalized.contains("/qwen");
        let (key, base, default) = if qwen {
            (
                "QWEN_API_KEY",
                "QWEN_API_BASE",
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
            )
        } else {
            (
                "OPENAI_API_KEY",
                "OPENAI_API_BASE",
                "https://api.openai.com/v1",
            )
        };
        Self {
            api_key: env.get(key).cloned().unwrap_or_default(),
            base_url: env.get(base).cloned().unwrap_or_else(|| default.into()),
            default_model: model,
        }
    }
}
impl AuthConfig {
    pub fn parse(value: &Value) -> Result<Self, String> {
        let mut fields = object(value)?;
        let rabbitmq = fields
            .remove("rabbitmq")
            .filter(|v| !v.is_null())
            .map(|v| RabbitMQConfig::parse(&v))
            .transpose()?;
        let openai = fields
            .remove("openai")
            .filter(|v| !v.is_null())
            .map(|v| OpenAIConfig::parse(&v))
            .transpose()?;
        let graph_db = fields
            .remove("graph_db")
            .filter(|v| !v.is_null())
            .map(|v| GraphDBAuthConfig::parse(&v))
            .transpose()?;
        if !fields.is_empty() {
            return Err("unknown scheduler auth field".into());
        }
        Ok(Self {
            rabbitmq,
            openai,
            graph_db,
        })
    }
    /// Partial success matches upstream; diagnostics identify only components.
    pub fn from_environment(env: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        let mut config = Self::default();
        let mut diagnostics = Vec::new();
        if env
            .keys()
            .any(|key| key.starts_with("MEMSCHEDULER_RABBITMQ_"))
        {
            match RabbitMQConfig::from_environment(env) {
                Ok(value) => config.rabbitmq = Some(value),
                Err(_) => diagnostics.push("RabbitMQ environment configuration rejected".into()),
            }
        }
        if [
            "OPENAI_API_KEY",
            "OPENAI_API_BASE",
            "QWEN_API_KEY",
            "QWEN_API_BASE",
            "MEMSCHEDULER_MODEL",
        ]
        .iter()
        .any(|key| env.contains_key(*key))
        {
            config.openai = Some(OpenAIConfig::from_environment(env));
        }
        if env
            .keys()
            .any(|key| key.starts_with("MEMSCHEDULER_GRAPHDBAUTH_"))
        {
            match GraphDBAuthConfig::from_environment(env) {
                Ok(value) => config.graph_db = Some(value),
                Err(_) => diagnostics.push("GraphDB environment configuration rejected".into()),
            }
        }
        (config, diagnostics)
    }
    pub fn model_environment(&self) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        if let Some(model) = &self.openai {
            for (name, value) in [
                ("OPENAI_API_KEY", &model.api_key),
                ("OPENAI_API_BASE", &model.base_url),
                ("MODEL", &model.default_model),
                ("MEMSCHEDULER_MODEL", &model.default_model),
            ] {
                env.insert(name.into(), value.clone());
            }
        }
        env
    }
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_scheduler_auth_partial_environment_and_secret_validation() {
        assert!(AuthConfig::parse(&json!({})).unwrap().openai.is_none());
        assert!(RabbitMQConfig::parse(&json!({"port":0})).is_err());
        assert!(GraphDBAuthConfig::parse(&json!({})).is_ok());
        assert!(GraphDBAuthConfig::parse(&json!({"password":"short"})).is_err());
        let original=AuthConfig::parse(&json!({"rabbitmq":{"port":65535},"graph_db":{"password":"password"},"openai":{"api_key":"secret"}})).unwrap();
        assert_eq!(
            AuthConfig::parse(&original.to_value()).unwrap().to_value(),
            original.to_value()
        );
        let mut env = BTreeMap::from([
            ("MEMSCHEDULER_MODEL".into(), "org/Qwen-model".into()),
            ("QWEN_API_KEY".into(), "secret".into()),
            ("MEMSCHEDULER_RABBITMQ_PORT".into(), "wrong".into()),
            (
                "MEMSCHEDULER_GRAPHDBAUTH_URI".into(),
                "bolt://example".into(),
            ),
        ]);
        let (config, errors) = AuthConfig::from_environment(&env);
        assert_eq!(errors.len(), 2);
        assert!(errors.iter().all(|error| !error.contains("secret")));
        assert_eq!(config.openai.as_ref().unwrap().api_key, "secret");
        assert!(
            config
                .openai
                .as_ref()
                .unwrap()
                .base_url
                .contains("dashscope")
        );
        assert_eq!(config.model_environment()["MODEL"], "org/Qwen-model");
        env.insert("MEMSCHEDULER_RABBITMQ_PORT".into(), "5672".into());
        env.insert(
            "MEMSCHEDULER_GRAPHDBAUTH_PASSWORD".into(),
            "longpassword".into(),
        );
        let (config, errors) = AuthConfig::from_environment(&env);
        assert!(errors.is_empty());
        assert!(config.rabbitmq.is_some());
        assert!(config.graph_db.is_some());
    }
}
