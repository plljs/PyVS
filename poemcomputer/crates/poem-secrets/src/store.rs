//! 密钥存储实现。

use crate::error::{SecretsError, SecretsResult};
use crate::primitives::*;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 密钥存储 trait。
#[async_trait]
pub trait SecretStore: Send + Sync {
    /// 获取密钥。
    async fn get(&self, key: &SecretKey) -> SecretsResult<Option<SecretValue>>;

    /// 设置密钥。
    async fn set(&self, key: SecretKey, value: SecretValue) -> SecretsResult<()>;

    /// 删除密钥。
    async fn delete(&self, key: &SecretKey) -> SecretsResult<bool>;

    /// 列出所有密钥。
    async fn list(&self) -> SecretsResult<Vec<SecretKey>>;

    /// 检查密钥是否存在。
    async fn contains(&self, key: &SecretKey) -> SecretsResult<bool>;

    /// 获取密钥元数据。
    async fn metadata(&self, key: &SecretKey) -> SecretsResult<Option<SecretMetadata>>;
}

/// 内存密钥存储。
pub struct MemorySecretStore {
    secrets: Arc<RwLock<HashMap<SecretKey, SecretValue>>>,
    metadata: Arc<RwLock<HashMap<SecretKey, SecretMetadata>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self {
            secrets: Arc::new(RwLock::new(HashMap::new())),
            metadata: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl Default for MemorySecretStore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn get(&self, key: &SecretKey) -> SecretsResult<Option<SecretValue>> {
        Ok(self.secrets.read().await.get(key).cloned())
    }

    async fn set(&self, key: SecretKey, value: SecretValue) -> SecretsResult<()> {
        let mut secrets = self.secrets.write().await;
        let mut metadata = self.metadata.write().await;

        secrets.insert(key.clone(), value);

        // Update metadata
        let meta = metadata.get_mut(&key);
        if let Some(meta) = meta {
            meta.updated_at = chrono::Utc::now().timestamp();
            meta.current_version += 1;
        } else {
            metadata.insert(key.clone(), SecretMetadata::new(key));
        }

        Ok(())
    }

    async fn delete(&self, key: &SecretKey) -> SecretsResult<bool> {
        let mut secrets = self.secrets.write().await;
        let mut metadata = self.metadata.write().await;

        Ok(secrets.remove(key).is_some() && metadata.remove(key).is_some())
    }

    async fn list(&self) -> SecretsResult<Vec<SecretKey>> {
        Ok(self.secrets.read().await.keys().cloned().collect())
    }

    async fn contains(&self, key: &SecretKey) -> SecretsResult<bool> {
        Ok(self.secrets.read().await.contains_key(key))
    }

    async fn metadata(&self, key: &SecretKey) -> SecretsResult<Option<SecretMetadata>> {
        Ok(self.metadata.read().await.get(key).cloned())
    }
}

/// 基于环境变量的密钥存储。
pub struct EnvSecretStore {
    prefix: String,
}

impl EnvSecretStore {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
        }
    }

    fn env_key(&self, key: &SecretKey) -> String {
        format!("{}_{}", self.prefix, key.as_str().replace('.', "_")).to_uppercase()
    }
}

#[async_trait]
impl SecretStore for EnvSecretStore {
    async fn get(&self, key: &SecretKey) -> SecretsResult<Option<SecretValue>> {
        let env_key = self.env_key(key);
        Ok(std::env::var(&env_key).ok().map(SecretValue::new))
    }

    async fn set(&self, _key: SecretKey, _value: SecretValue) -> SecretsResult<()> {
        Err(SecretsError::NotSupported(
            "Environment secrets cannot be set programmatically".to_string(),
        ))
    }

    async fn delete(&self, _key: &SecretKey) -> SecretsResult<bool> {
        Err(SecretsError::NotSupported(
            "Environment secrets cannot be deleted programmatically".to_string(),
        ))
    }

    async fn list(&self) -> SecretsResult<Vec<SecretKey>> {
        let mut keys = Vec::new();
        for (env_key, _) in std::env::vars() {
            if env_key.starts_with(&self.prefix.to_uppercase()) {
                let secret_key = env_key[self.prefix.len() + 1..]
                    .replace('_', ".")
                    .to_lowercase();
                keys.push(SecretKey::new(secret_key));
            }
        }
        Ok(keys)
    }

    async fn contains(&self, key: &SecretKey) -> SecretsResult<bool> {
        let env_key = self.env_key(key);
        Ok(std::env::var(&env_key).is_ok())
    }

    async fn metadata(&self, key: &SecretKey) -> SecretsResult<Option<SecretMetadata>> {
        if self.contains(key).await? {
            Ok(Some(SecretMetadata::new(key.clone())))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_memory_store() {
        let store = MemorySecretStore::new();

        let key = SecretKey::new("test.password");
        let value = SecretValue::new("secret123");

        store.set(key.clone(), value.clone()).await.unwrap();
        let retrieved = store.get(&key).await.unwrap().unwrap();

        assert_eq!(retrieved.as_str(), "secret123");
    }

    #[tokio::test]
    async fn test_env_store() {
        // SAFETY: This is a test that sets a test environment variable
        unsafe {
            std::env::set_var("POEM_TEST_PASSWORD", "env_secret");
        }
        let store = EnvSecretStore::new("POEM");

        let key = SecretKey::new("test.password");
        let value = store.get(&key).await.unwrap().unwrap();

        assert_eq!(value.as_str(), "env_secret");
    }
}
