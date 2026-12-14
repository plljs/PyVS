//! 密钥管理基础类型。

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// 密钥值包装器（丢弃时清零）。
#[derive(Clone, Deserialize)]
pub struct SecretValue(String);

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0.clone()
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl From<String> for SecretValue {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

impl From<&str> for SecretValue {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

/// 密钥标识。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SecretKey(pub String);

impl SecretKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn parts(&self) -> Vec<&str> {
        self.0.split('.').collect()
    }
}

/// 密钥版本。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretVersion {
    pub version: u32,
    pub created_at: i64,
    pub status: SecretVersionStatus,
}

/// 密钥版本状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretVersionStatus {
    Active,
    Deprecated,
    Revoked,
}

/// 密钥元数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretMetadata {
    pub key: SecretKey,
    pub description: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub rotation_period_days: Option<u32>,
    pub tags: Vec<String>,
    pub versions: Vec<SecretVersion>,
    pub current_version: u32,
}

impl SecretMetadata {
    pub fn new(key: SecretKey) -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            key,
            description: String::new(),
            created_at: now,
            updated_at: now,
            rotation_period_days: None,
            tags: Vec::new(),
            versions: vec![SecretVersion {
                version: 1,
                created_at: now,
                status: SecretVersionStatus::Active,
            }],
            current_version: 1,
        }
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    pub fn with_rotation(mut self, days: u32) -> Self {
        self.rotation_period_days = Some(days);
        self
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }
}

/// 密钥存储后端类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretBackendType {
    Environment,
    File,
    Memory,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_secret_value() {
        let secret = SecretValue::new("my-secret-password");
        assert_eq!(secret.as_str(), "my-secret-password");
        assert_eq!(format!("{secret:?}"), "SecretValue([REDACTED])");
    }

    #[test]
    fn test_secret_key() {
        let key = SecretKey::new("database.password");
        assert_eq!(key.parts(), vec!["database", "password"]);
    }
}
