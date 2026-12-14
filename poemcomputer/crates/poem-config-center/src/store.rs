//! 支持层级结构的配置存储。

use crate::error::{ConfigError, ConfigResult};
use crate::primitives::*;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast};

/// 配置存储。
#[derive(Debug)]
pub struct ConfigStore {
    /// 配置值。
    values: Arc<RwLock<HashMap<ConfigKey, ConfigValue>>>,
    /// 配置 schemas。
    schemas: Arc<RwLock<Vec<ConfigSchema>>>,
    /// 变更通知发送者。
    change_tx: broadcast::Sender<ConfigChangeEvent>,
}

impl ConfigStore {
    /// 创建一个新的配置存储。
    pub fn new() -> Self {
        let (change_tx, _) = broadcast::channel(256);
        Self {
            values: Arc::new(RwLock::new(HashMap::new())),
            schemas: Arc::new(RwLock::new(Vec::new())),
            change_tx,
        }
    }

    /// 获取配置值。
    pub async fn get(&self, key: &ConfigKey) -> Option<ConfigValue> {
        let values = self.values.read().await;
        values.get(key).cloned()
    }

    /// 获取配置值，若不存在则返回默认值。
    pub async fn get_or_default(&self, key: &ConfigKey, default: serde_json::Value) -> ConfigValue {
        self.get(key)
            .await
            .unwrap_or_else(|| ConfigValue::default(default))
    }

    /// 设置配置值。
    pub async fn set(&self, key: ConfigKey, value: ConfigValue) -> ConfigResult<()> {
        // Validate against schema if exists
        self.validate_against_schema(&key, &value.value).await?;

        let mut values = self.values.write().await;
        let old_value = values.insert(key.clone(), value.clone());

        // Notify listeners
        let event = ConfigChangeEvent::new(key, old_value, value);
        let _ = self.change_tx.send(event);

        Ok(())
    }

    /// 移除配置值。
    pub async fn remove(&self, key: &ConfigKey) -> Option<ConfigValue> {
        let mut values = self.values.write().await;
        values.remove(key)
    }

    /// 检查键是否存在。
    pub async fn contains(&self, key: &ConfigKey) -> bool {
        let values = self.values.read().await;
        values.contains_key(key)
    }

    /// 获取所有键。
    pub async fn keys(&self) -> Vec<ConfigKey> {
        let values = self.values.read().await;
        values.keys().cloned().collect()
    }

    /// 获取指定前缀的所有值。
    pub async fn get_by_prefix(&self, prefix: &str) -> HashMap<ConfigKey, ConfigValue> {
        let values = self.values.read().await;
        values
            .iter()
            .filter(|(k, _)| k.as_str().starts_with(prefix))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// 清空所有值。
    pub async fn clear(&self) {
        let mut values = self.values.write().await;
        values.clear();
    }

    /// 注册配置 schema。
    pub async fn register_schema(&self, schema: ConfigSchema) {
        let mut schemas = self.schemas.write().await;
        schemas.push(schema);
    }

    /// 根据已注册的 schemas 验证值。
    async fn validate_against_schema(
        &self,
        key: &ConfigKey,
        value: &serde_json::Value,
    ) -> ConfigResult<()> {
        let schemas = self.schemas.read().await;

        for schema in schemas.iter() {
            if self.key_matches_pattern(key, &schema.key_pattern) {
                schema.validate(value)?;
            }
        }

        Ok(())
    }

    /// 检查键是否匹配某个模式。
    fn key_matches_pattern(&self, key: &ConfigKey, pattern: &str) -> bool {
        // Simple glob matching
        if pattern == "*" {
            return true;
        }

        if pattern.ends_with(".*") {
            let prefix = &pattern[..pattern.len() - 2];
            return key.as_str().starts_with(prefix);
        }

        key.as_str() == pattern
    }

    /// 订阅配置变更。
    pub fn subscribe(&self) -> broadcast::Receiver<ConfigChangeEvent> {
        self.change_tx.subscribe()
    }

    /// 从 JSON 文件加载配置。
    pub async fn load_from_json(&self, path: &str) -> ConfigResult<()> {
        let content = tokio::fs::read_to_string(path)
            .await
            .map_err(|e| ConfigError::FileRead(path.to_string(), e.to_string()))?;

        let json: serde_json::Value = serde_json::from_str(&content)
            .map_err(|e| ConfigError::Parse(path.to_string(), e.to_string()))?;

        self.load_from_value(json, ConfigSource::File(path.to_string()))
            .await
    }

    /// 从 TOML 文件加载配置。
    pub async fn load_from_toml(&self, path: &str) -> ConfigResult<()> {
        let content = tokio::fs::read_to_string(path)
            .await
            .map_err(|e| ConfigError::FileRead(path.to_string(), e.to_string()))?;

        let value: serde_json::Value = toml::from_str(&content)
            .map_err(|e| ConfigError::Parse(path.to_string(), e.to_string()))?;

        self.load_from_value(value, ConfigSource::File(path.to_string()))
            .await
    }

    /// 从 JSON 值加载配置。
    pub async fn load_from_value(
        &self,
        value: serde_json::Value,
        source: ConfigSource,
    ) -> ConfigResult<()> {
        if let serde_json::Value::Object(map) = value {
            self.flatten_and_load(map, "", source).await;
        }
        Ok(())
    }

    /// 展平嵌套 JSON 对象并加载。
    async fn flatten_and_load(
        &self,
        map: serde_json::Map<String, serde_json::Value>,
        prefix: &str,
        source: ConfigSource,
    ) {
        for (key, value) in map {
            let full_key = if prefix.is_empty() {
                ConfigKey::new(key)
            } else {
                ConfigKey::new(format!("{}.{}", prefix, key))
            };

            match value {
                serde_json::Value::Object(nested) => {
                    Box::pin(self.flatten_and_load(nested, full_key.as_str(), source.clone()))
                        .await;
                }
                _ => {
                    // 单个键被 schema 拒绝时只记录日志，不中断其余键的加载。
                    let key_name = full_key.as_str().to_string();
                    if let Err(error) = self
                        .set(full_key, ConfigValue::new(value, source.clone()))
                        .await
                    {
                        tracing::warn!(key = %key_name, %error, "skipping config value during load");
                    }
                }
            }
        }
    }

    /// 从环境变量加载配置（带前缀）。
    pub async fn load_from_env(&self, prefix: &str) -> ConfigResult<()> {
        for (key, value) in std::env::vars() {
            if key.starts_with(prefix) {
                // Convert ENV_VAR_NAME to env.var.name
                let config_key = key[prefix.len()..]
                    .trim_start_matches('_')
                    .to_lowercase()
                    .replace('_', ".");

                let config_value =
                    ConfigValue::from_env(serde_json::Value::String(value.clone()), key.clone());

                let key_name = config_key.clone();
                if let Err(error) = self.set(ConfigKey::new(config_key), config_value).await {
                    tracing::warn!(key = %key_name, %error, "skipping environment config value");
                }
            }
        }
        Ok(())
    }

    /// 将配置导出为 JSON。
    pub async fn to_json(&self) -> serde_json::Value {
        let values = self.values.read().await;

        let mut result = serde_json::Map::new();

        for (key, value) in values.iter() {
            self.insert_nested(&mut result, key.as_str(), value.value.clone());
        }

        serde_json::Value::Object(result)
    }

    /// 将值插入嵌套结构。
    fn insert_nested(
        &self,
        map: &mut serde_json::Map<String, serde_json::Value>,
        key: &str,
        value: serde_json::Value,
    ) {
        let parts: Vec<&str> = key.split('.').collect();

        if parts.len() == 1 {
            map.insert(parts[0].to_string(), value);
        } else {
            let nested = map
                .entry(parts[0].to_string())
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));

            if let serde_json::Value::Object(nested_map) = nested {
                self.insert_nested(nested_map, &parts[1..].join("."), value);
            }
        }
    }

    /// 获取统计信息。
    pub async fn stats(&self) -> StoreStats {
        let values = self.values.read().await;
        let schemas = self.schemas.read().await;

        StoreStats {
            total_keys: values.len(),
            total_schemas: schemas.len(),
        }
    }
}

impl Default for ConfigStore {
    fn default() -> Self {
        Self::new()
    }
}

/// 存储统计信息。
#[derive(Debug, Clone)]
pub struct StoreStats {
    pub total_keys: usize,
    pub total_schemas: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_set_and_get() {
        let store = ConfigStore::new();

        let key = ConfigKey::new("server.port");
        let value = ConfigValue::new(serde_json::json!(8080), ConfigSource::Default);

        store.set(key.clone(), value.clone()).await.unwrap();

        let retrieved = store.get(&key).await.unwrap();
        assert_eq!(retrieved.value, serde_json::json!(8080));
    }

    #[tokio::test]
    async fn test_nested_keys() {
        let store = ConfigStore::new();

        let value = serde_json::json!({
            "server": {
                "host": "localhost",
                "port": 8080
            }
        });

        store
            .load_from_value(value, ConfigSource::Default)
            .await
            .unwrap();

        let host = store.get(&ConfigKey::new("server.host")).await.unwrap();
        assert_eq!(
            host.value,
            serde_json::Value::String("localhost".to_string())
        );

        let port = store.get(&ConfigKey::new("server.port")).await.unwrap();
        assert_eq!(port.value, serde_json::json!(8080));
    }

    #[tokio::test]
    async fn load_continues_past_schema_rejected_value() {
        let store = ConfigStore::new();
        store
            .register_schema(
                ConfigSchema::new("server.port", ConfigType::Integer).with_description("port"),
            )
            .await;
        let value = serde_json::json!({
            "server": { "port": "not-a-number", "host": "localhost" }
        });
        // Load must not fail, and the valid sibling key must still be stored.
        store
            .load_from_value(value, ConfigSource::Default)
            .await
            .unwrap();
        assert!(store.get(&ConfigKey::new("server.port")).await.is_none());
        assert!(store.get(&ConfigKey::new("server.host")).await.is_some());
    }

    #[tokio::test]
    async fn test_change_notification() {
        let store = ConfigStore::new();
        let mut rx = store.subscribe();

        let key = ConfigKey::new("test.key");
        let value = ConfigValue::new(serde_json::json!(42), ConfigSource::Default);

        store.set(key.clone(), value).await.unwrap();

        let event = rx.recv().await.unwrap();
        assert_eq!(event.key.as_str(), "test.key");
    }
}
