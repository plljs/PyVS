//! 设置工具函数。
//!
//! 本模块对齐 TS `utils/settings.ts`，提供设置操作工具。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// 设置值。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    /// 字符串值。
    String(String),
    /// 数字值。
    Number(f64),
    /// 布尔值。
    Bool(bool),
    /// 数组值。
    Array(Vec<SettingValue>),
}

/// 设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// 设置项。
    values: HashMap<String, SettingValue>,
    /// 设置文件路径。
    path: Option<PathBuf>,
}

impl Settings {
    /// 创建空设置。
    pub fn new() -> Self {
        Self {
            values: HashMap::new(),
            path: None,
        }
    }

    /// 从文件加载设置。
    pub fn from_file(path: &PathBuf) -> Result<Self, String> {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let values: HashMap<String, SettingValue> =
            serde_json::from_str(&content).map_err(|e| e.to_string())?;
        Ok(Self {
            values,
            path: Some(path.clone()),
        })
    }

    /// 获取设置值。
    pub fn get(&self, key: &str) -> Option<&SettingValue> {
        self.values.get(key)
    }

    /// 获取字符串值。
    pub fn get_string(&self, key: &str) -> Option<&str> {
        match self.values.get(key)? {
            SettingValue::String(s) => Some(s),
            _ => None,
        }
    }

    /// 获取布尔值。
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.values.get(key)? {
            SettingValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// 设置值。
    pub fn set(&mut self, key: String, value: SettingValue) {
        self.values.insert(key, value);
    }

    /// 删除值。
    pub fn remove(&mut self, key: &str) -> Option<SettingValue> {
        self.values.remove(key)
    }

    /// 保存设置到文件。
    pub fn save(&self) -> Result<(), String> {
        if let Some(path) = &self.path {
            let content = serde_json::to_string_pretty(&self.values).map_err(|e| e.to_string())?;
            std::fs::write(path, content).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}

/// 获取全局设置路径。
pub fn global_settings_path() -> PathBuf {
    poem_config::cache_migration::credentials_directory().join("settings.json")
}

/// 获取项目设置路径。
pub fn project_settings_path() -> PathBuf {
    PathBuf::from(".poemai").join("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings() {
        let mut settings = Settings::new();
        settings.set(
            "theme".to_string(),
            SettingValue::String("dark".to_string()),
        );
        assert_eq!(settings.get_string("theme"), Some("dark"));
    }

    #[test]
    fn test_settings_paths() {
        let global = global_settings_path();
        let project = project_settings_path();
        assert!(global.to_string_lossy().contains(".poemai"));
        assert!(project.to_string_lossy().contains(".poemai"));
    }
}
