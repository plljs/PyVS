//! 配置原语。
//!
//! 配置管理的核心类型。

use regex::Regex;
use serde::{Deserialize, Serialize};

/// 配置来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigSource {
    /// 默认内置配置。
    Default,
    /// 配置文件。
    File(String),
    /// 环境变量。
    EnvVar(String),
    /// 命令行参数。
    CommandLine(String),
    /// 用户覆盖。
    UserOverride,
}

impl ConfigSource {
    pub fn priority(&self) -> u8 {
        match self {
            ConfigSource::Default => 0,
            ConfigSource::File(_) => 1,
            ConfigSource::EnvVar(_) => 2,
            ConfigSource::CommandLine(_) => 3,
            ConfigSource::UserOverride => 4,
        }
    }
}

/// 配置键。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConfigKey(pub String);

impl ConfigKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn parts(&self) -> Vec<&str> {
        self.0.split('.').collect()
    }

    pub fn parent(&self) -> Option<ConfigKey> {
        let parts = self.parts();
        if parts.len() > 1 {
            Some(ConfigKey::new(parts[..parts.len() - 1].join(".")))
        } else {
            None
        }
    }
}

/// 带来源追踪的配置值。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigValue {
    /// 实际值。
    pub value: serde_json::Value,
    /// Source of the value.
    pub source: ConfigSource,
    /// Timestamp when value was set.
    pub timestamp: i64,
}

impl ConfigValue {
    pub fn new(value: serde_json::Value, source: ConfigSource) -> Self {
        Self {
            value,
            source,
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    pub fn default(value: serde_json::Value) -> Self {
        Self::new(value, ConfigSource::Default)
    }

    pub fn from_file(value: serde_json::Value, path: impl Into<String>) -> Self {
        Self::new(value, ConfigSource::File(path.into()))
    }

    pub fn from_env(value: serde_json::Value, var: impl Into<String>) -> Self {
        Self::new(value, ConfigSource::EnvVar(var.into()))
    }

    pub fn get<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_value(self.value.clone())
    }
}

/// Configuration schema definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSchema {
    /// Key pattern.
    pub key_pattern: String,
    /// Value type.
    pub value_type: ConfigType,
    /// Default value.
    pub default: Option<serde_json::Value>,
    /// Description.
    pub description: String,
    /// Whether the value is required.
    pub required: bool,
    /// Validation pattern (regex).
    pub validation: Option<String>,
    /// Allowed values (for enum types).
    pub allowed_values: Vec<String>,
}

impl ConfigSchema {
    pub fn new(key_pattern: impl Into<String>, value_type: ConfigType) -> Self {
        Self {
            key_pattern: key_pattern.into(),
            value_type,
            default: None,
            description: String::new(),
            required: false,
            validation: None,
            allowed_values: Vec::new(),
        }
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    pub fn with_default(mut self, default: serde_json::Value) -> Self {
        self.default = Some(default);
        self
    }

    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    pub fn validate(&self, value: &serde_json::Value) -> Result<(), ConfigValidationError> {
        // Type validation
        if !self.matches_type(value) {
            return Err(ConfigValidationError::TypeMismatch {
                expected: self.value_type.clone(),
                found: value.clone(),
            });
        }

        // Allowed values validation
        if !self.allowed_values.is_empty() {
            if let Some(str_val) = value.as_str() {
                if !self.allowed_values.contains(&str_val.to_string()) {
                    return Err(ConfigValidationError::InvalidValue {
                        allowed: self.allowed_values.clone(),
                        found: str_val.to_string(),
                    });
                }
            }
        }

        // Regex validation
        if let Some(ref pattern) = self.validation {
            if let Some(str_val) = value.as_str() {
                let regex = Regex::new(pattern).map_err(|e: regex::Error| {
                    ConfigValidationError::InvalidRegex(e.to_string())
                })?;
                if !regex.is_match(str_val) {
                    return Err(ConfigValidationError::ValidationFailed {
                        pattern: pattern.clone(),
                        value: str_val.to_string(),
                    });
                }
            }
        }

        Ok(())
    }

    fn matches_type(&self, value: &serde_json::Value) -> bool {
        match self.value_type {
            ConfigType::String => value.is_string(),
            ConfigType::Integer => value.is_i64() || value.is_u64(),
            ConfigType::Float => value.is_f64() || value.is_i64() || value.is_u64(),
            ConfigType::Boolean => value.is_boolean(),
            ConfigType::Array => value.is_array(),
            ConfigType::Object => value.is_object(),
            ConfigType::Any => true,
        }
    }
}

/// Configuration value type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigType {
    String,
    Integer,
    Float,
    Boolean,
    Array,
    Object,
    Any,
}

impl ConfigType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ConfigType::String => "string",
            ConfigType::Integer => "integer",
            ConfigType::Float => "float",
            ConfigType::Boolean => "boolean",
            ConfigType::Array => "array",
            ConfigType::Object => "object",
            ConfigType::Any => "any",
        }
    }
}

/// Configuration validation error.
///
/// Codes occupy the poem-config-center validation sub-range
/// 0xP000N101–0xP000N104 (the crate's `ConfigError` owns 0xP000N001–N007).
/// Each variant embeds its code in the `#[error(...)]` display string and
/// `error_code()` returns the same stable string for machine retrieval.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ConfigValidationError {
    #[error("[0xP000N101] Type mismatch: expected {expected:?}, found {found:?}")]
    TypeMismatch {
        expected: ConfigType,
        found: serde_json::Value,
    },

    #[error("[0xP000N102] Invalid value: allowed {allowed:?}, found {found:?}")]
    InvalidValue { allowed: Vec<String>, found: String },

    #[error("[0xP000N103] Validation failed: pattern {pattern:?}, value {value:?}")]
    ValidationFailed { pattern: String, value: String },

    #[error("[0xP000N104] Invalid regex: {0}")]
    InvalidRegex(String),
}

impl ConfigValidationError {
    /// Returns the stable error code; callers should rely on this value rather
    /// than parsing the display text.
    pub fn error_code(&self) -> &'static str {
        match self {
            ConfigValidationError::TypeMismatch { .. } => "0xP000N101",
            ConfigValidationError::InvalidValue { .. } => "0xP000N102",
            ConfigValidationError::ValidationFailed { .. } => "0xP000N103",
            ConfigValidationError::InvalidRegex(_) => "0xP000N104",
        }
    }
}

/// Configuration change event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigChangeEvent {
    /// Key that changed.
    pub key: ConfigKey,
    /// Old value.
    pub old_value: Option<ConfigValue>,
    /// New value.
    pub new_value: ConfigValue,
    /// Timestamp of change.
    pub timestamp: i64,
}

impl ConfigChangeEvent {
    pub fn new(key: ConfigKey, old_value: Option<ConfigValue>, new_value: ConfigValue) -> Self {
        Self {
            key,
            old_value,
            new_value,
            timestamp: chrono::Utc::now().timestamp(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_key() {
        let key = ConfigKey::new("server.port");
        assert_eq!(key.parts(), vec!["server", "port"]);

        let parent = key.parent().unwrap();
        assert_eq!(parent.as_str(), "server");
    }

    #[test]
    fn test_config_source_priority() {
        assert!(
            ConfigSource::CommandLine("arg".to_string()).priority()
                > ConfigSource::EnvVar("var".to_string()).priority()
        );
        assert!(ConfigSource::UserOverride.priority() > ConfigSource::Default.priority());
    }

    #[test]
    fn test_config_schema_validation() {
        let schema = ConfigSchema::new("server.port", ConfigType::Integer)
            .with_default(serde_json::json!(8080));

        assert!(schema.validate(&serde_json::json!(8080)).is_ok());
        assert!(schema.validate(&serde_json::json!("not an int")).is_err());
    }
}
