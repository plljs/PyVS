//! 配置工具函数。
//!
//! 本模块对齐 TS `utils/config.ts`，提供配置操作工具。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// 配置值。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConfigValue {
    /// 字符串值。
    String(String),
    /// 数字值。
    Number(f64),
    /// 布尔值。
    Bool(bool),
    /// 数组值。
    Array(Vec<ConfigValue>),
    /// 对象值。
    Object(HashMap<String, ConfigValue>),
}

/// 配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// 配置项。
    values: HashMap<String, ConfigValue>,
    /// 配置文件路径。
    path: Option<PathBuf>,
}

impl Config {
    /// 创建空配置。
    pub fn new() -> Self {
        Self {
            values: HashMap::new(),
            path: None,
        }
    }

    /// 从文件加载配置。
    pub fn from_file(path: &PathBuf) -> Result<Self, String> {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let values: HashMap<String, ConfigValue> =
            serde_json::from_str(&content).map_err(|e| e.to_string())?;
        Ok(Self {
            values,
            path: Some(path.clone()),
        })
    }

    /// 获取配置值。
    pub fn get(&self, key: &str) -> Option<&ConfigValue> {
        self.values.get(key)
    }

    /// 获取字符串值。
    pub fn get_string(&self, key: &str) -> Option<&str> {
        match self.values.get(key)? {
            ConfigValue::String(s) => Some(s),
            _ => None,
        }
    }

    /// 获取数字值。
    pub fn get_number(&self, key: &str) -> Option<f64> {
        match self.values.get(key)? {
            ConfigValue::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// 获取布尔值。
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.values.get(key)? {
            ConfigValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// 设置配置值。
    pub fn set(&mut self, key: String, value: ConfigValue) {
        self.values.insert(key, value);
    }

    /// 删除配置值。
    pub fn remove(&mut self, key: &str) -> Option<ConfigValue> {
        self.values.remove(key)
    }

    /// 保存配置到文件。
    pub fn save(&self) -> Result<(), String> {
        if let Some(path) = &self.path {
            let content = serde_json::to_string_pretty(&self.values).map_err(|e| e.to_string())?;
            std::fs::write(path, content).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// 获取所有键。
    pub fn keys(&self) -> Vec<&String> {
        self.values.keys().collect()
    }

    /// 获取所有值。
    pub fn values(&self) -> Vec<&ConfigValue> {
        self.values.values().collect()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config() {
        let mut config = Config::new();
        config.set("key".to_string(), ConfigValue::String("value".to_string()));
        assert_eq!(config.get_string("key"), Some("value"));
    }

    #[test]
    fn test_config_types() {
        let mut config = Config::new();
        config.set("str".to_string(), ConfigValue::String("hello".to_string()));
        config.set("num".to_string(), ConfigValue::Number(42.0));
        config.set("bool".to_string(), ConfigValue::Bool(true));
        assert_eq!(config.get_string("str"), Some("hello"));
        assert_eq!(config.get_number("num"), Some(42.0));
        assert_eq!(config.get_bool("bool"), Some(true));
    }
}
