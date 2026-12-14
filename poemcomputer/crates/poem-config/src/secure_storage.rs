//! 安全存储模块。
//!
//! 提供跨平台凭据安全存储：
//! - Windows: Credential Manager
//! - macOS: Keychain
//! - Linux: libsecret (需要 GNOME keyring 服务)
//!
//! 参考 TS src/utils/secureStorage/index.ts 的设计：
//! - 优先使用 OS keychain
//! - keychain 不可用时降级到文件存储（带警告）
//!
//! 设计原则：
//! - **真实的 OS 集成**：通过 keyring crate 调用真实 keychain API
//! - **安全降级**：keychain 不可用时显式警告，而非静默降级
//! - **迁移友好**：支持从明文文件迁移到 keychain

use poem_i18n::t_with_params;
use std::path::PathBuf;

/// 安全存储服务名（用于 keychain entry 的 service 字段）。
pub const SERVICE_NAME: &str = "poemai-cli";

/// 存储 key 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageKey {
    /// API 密钥。
    ApiKey,
    /// API 基础 URL。
    BaseUrl,
    /// Provider 名称。
    Provider,
    /// OAuth 访问令牌。
    OAuthAccessToken,
    /// OAuth 刷新令牌。
    OAuthRefreshToken,
}

impl StorageKey {
    /// 获取 keyring 中的 key 名。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ApiKey => "api-key",
            Self::BaseUrl => "base-url",
            Self::Provider => "provider",
            Self::OAuthAccessToken => "oauth-access-token",
            Self::OAuthRefreshToken => "oauth-refresh-token",
        }
    }
}

/// 存储错误类型。
#[derive(Debug)]
pub enum StorageError {
    /// Keychain 不可用。
    KeyringUnavailable(String),
    /// 平台错误（keyring 操作失败）。
    PlatformError(String),
    /// 文件 I/O 错误。
    IoError(std::io::Error),
    /// 条目不存在。
    EntryNotFound,
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            Self::KeyringUnavailable(msg) => write!(
                f,
                "{}",
                t_with_params(
                    "storage.errors.keyringUnavailableDisplay",
                    &[("code", &code), ("message", msg)],
                )
            ),
            Self::PlatformError(msg) => write!(
                f,
                "{}",
                t_with_params(
                    "storage.errors.platformErrorDisplay",
                    &[("code", &code), ("message", msg)],
                )
            ),
            Self::IoError(e) => write!(
                f,
                "{}",
                t_with_params(
                    "storage.errors.ioDisplay",
                    &[("code", &code), ("message", &e.to_string())],
                )
            ),
            Self::EntryNotFound => write!(
                f,
                "{}",
                t_with_params("storage.errors.entryNotFoundDisplay", &[("code", &code)],)
            ),
        }
    }
}

impl StorageError {
    /// 返回稳定的错误码，用于跨语言诊断与 i18n 映射。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::KeyringUnavailable(_) => "storage.keyringUnavailable",
            Self::PlatformError(_) => "storage.platformError",
            Self::IoError(_) => "storage.io",
            Self::EntryNotFound => "storage.entryNotFound",
        }
    }

    /// 返回稳定的 i18n 翻译 key。
    pub fn message_key(&self) -> &'static str {
        match self {
            Self::KeyringUnavailable(_) => "storage.errors.keyringUnavailable",
            Self::PlatformError(_) => "storage.errors.platformError",
            Self::IoError(_) => "storage.errors.io",
            Self::EntryNotFound => "storage.errors.entryNotFound",
        }
    }
}

impl std::error::Error for StorageError {}

impl From<std::io::Error> for StorageError {
    fn from(e: std::io::Error) -> Self {
        Self::IoError(e)
    }
}

impl From<keyring::Error> for StorageError {
    fn from(e: keyring::Error) -> Self {
        match e {
            keyring::Error::NoEntry => Self::EntryNotFound,
            _ => Self::PlatformError(e.to_string()),
        }
    }
}

/// 安全存储客户端。
#[derive(Debug, Clone)]
pub struct SecureStorage {
    service: &'static str,
}

impl SecureStorage {
    /// 创建新的安全存储客户端。
    pub fn new() -> Self {
        Self {
            service: SERVICE_NAME,
        }
    }

    /// 检查 keychain 是否可用。
    ///
    /// 尝试创建一个测试 entry 来验证 keychain 可访问性。
    /// 在 CI 环境或无 GUI 的 Linux 上可能返回 false。
    pub fn is_available() -> bool {
        // 尝试创建一个临时 entry 来测试 keychain 可用性
        let test_entry = match keyring::Entry::new(SERVICE_NAME, "__test__") {
            Ok(e) => e,
            Err(_) => return false,
        };
        // 尝试获取密码（即使不存在也说明 keychain 可用）
        match test_entry.get_password() {
            Ok(_) => true,
            Err(keyring::Error::NoEntry) => true, // NoEntry 说明 keychain 可用，只是不存在
            Err(_) => false,
        }
    }

    /// 存储凭据到 keychain。
    ///
    /// 如果 keychain 不可用，会返回错误而非静默降级。
    pub fn store(&self, key: StorageKey, value: &str) -> Result<(), StorageError> {
        self.store_named(key.as_str(), value)
    }

    pub fn store_named(&self, key: &str, value: &str) -> Result<(), StorageError> {
        validate_named_key(key)?;
        let entry = keyring::Entry::new(self.service, key)?;
        entry.set_password(value)?;
        Ok(())
    }

    /// 从 keychain 获取凭据。
    ///
    /// 返回 `Ok(Some(value))` 如果找到，`Ok(None)` 如果不存在。
    pub fn retrieve(&self, key: StorageKey) -> Result<Option<String>, StorageError> {
        self.retrieve_named(key.as_str())
    }

    pub fn retrieve_named(&self, key: &str) -> Result<Option<String>, StorageError> {
        validate_named_key(key)?;
        let entry = keyring::Entry::new(self.service, key)?;
        match entry.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// 从 keychain 删除凭据。
    pub fn delete(&self, key: StorageKey) -> Result<(), StorageError> {
        self.delete_named(key.as_str())
    }

    pub fn delete_named(&self, key: &str) -> Result<(), StorageError> {
        validate_named_key(key)?;
        let entry = keyring::Entry::new(self.service, key)?;
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()), // 不存在也算成功
            Err(e) => Err(e.into()),
        }
    }

    /// 将凭据从明文文件迁移到 keychain。
    ///
    /// 迁移成功后删除明文文件。
    pub fn migrate_from_plaintext(
        &self,
        plaintext_path: &PathBuf,
    ) -> Result<MigrationResult, StorageError> {
        use std::fs;
        use std::io::{BufRead, BufReader};

        if !plaintext_path.exists() {
            return Ok(MigrationResult::NoFileToMigrate);
        }

        let file = fs::File::open(plaintext_path)?;
        let reader = BufReader::new(file);
        let mut migrated_keys = Vec::new();

        for line in reader.lines() {
            let line = line?;
            let Some((key, value)) = line.split_once('\t') else {
                continue;
            };
            let storage_key = match key.trim() {
                "api_key" if !value.trim().is_empty() => StorageKey::ApiKey,
                "base_url" if !value.trim().is_empty() => StorageKey::BaseUrl,
                "provider" if !value.trim().is_empty() => StorageKey::Provider,
                _ => continue,
            };
            self.store(storage_key, value.trim())?;
            migrated_keys.push(storage_key.as_str().to_string());
        }

        // 迁移成功后删除明文文件
        fs::remove_file(plaintext_path)?;

        Ok(MigrationResult::Migrated {
            keys: migrated_keys,
        })
    }
}

fn validate_named_key(key: &str) -> Result<(), StorageError> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.len() > 240 || trimmed.chars().any(char::is_control) {
        return Err(StorageError::PlatformError(t_with_params(
            "storage.errors.invalidNamedKey",
            &[],
        )));
    }
    Ok(())
}

impl Default for SecureStorage {
    fn default() -> Self {
        Self::new()
    }
}

/// 迁移结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationResult {
    /// 没有需要迁移的文件。
    NoFileToMigrate,
    /// 迁移成功，包含已迁移的 key 列表。
    Migrated { keys: Vec<String> },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_key_as_str() {
        assert_eq!(StorageKey::ApiKey.as_str(), "api-key");
        assert_eq!(StorageKey::BaseUrl.as_str(), "base-url");
        assert_eq!(StorageKey::Provider.as_str(), "provider");
    }

    #[test]
    fn secure_storage_new() {
        let storage = SecureStorage::new();
        assert_eq!(storage.service, SERVICE_NAME);
    }

    #[test]
    fn secure_storage_default() {
        let storage = SecureStorage::default();
        assert_eq!(storage.service, SERVICE_NAME);
    }

    // 注意：以下测试需要 keychain 可用，在 CI 中可能被跳过
    #[test]
    fn is_available_does_not_panic() {
        // 仅检查不 panic
        let _ = SecureStorage::is_available();
    }
}
