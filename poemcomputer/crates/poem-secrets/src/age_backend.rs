//! 安全加密后端，用于密钥存储。
//!
//! 使用 AES-256-GCM 进行认证加密，特性包括：
//! - 随机密钥生成（使用 `rand`）
//! - 每次加密使用随机 nonce
//! - PBKDF2 密钥派生，支持基于密码的加密
//! - Zeroize 安全内存清理

use crate::error::SecretsError;
use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit},
};
use rand::RngCore;
use std::collections::HashMap;
use std::sync::Mutex;
use zeroize::ZeroizeOnDrop;

/// AES-256 密钥长度（32 字节）。
const KEY_SIZE: usize = 32;

/// AES-GCM nonce 长度（12 字节）。
const NONCE_SIZE: usize = 12;

/// PBKDF2 密钥派生迭代次数（OWASP 推荐最小值）。
const PBKDF2_ITERATIONS: u32 = 600_000;

/// Age 加密配置。
#[derive(Debug, Clone)]
pub struct AgeConfig {
    /// 是否启用加密。
    pub enabled: bool,
    /// PBKDF2 密钥派生迭代次数。
    pub iterations: u32,
}

impl Default for AgeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            iterations: PBKDF2_ITERATIONS,
        }
    }
}

/// 安全加密后端，使用 AES-256-GCM。
///
/// 安全特性：
/// - 使用 `rand::thread_rng()` 随机生成密钥
/// - 每次加密操作使用随机 nonce
/// - 认证加密（AES-GCM 提供完整性保护）
/// - 丢弃时清零密钥
pub struct AgeBackend {
    /// 配置。
    config: AgeConfig,
    /// 用于密钥隔离的环境 ID。
    environment_id: String,
    /// 安全密钥缓存（密钥丢弃时清零）。
    key_cache: Mutex<HashMap<String, SecureKey>>,
}

/// 丢弃时清零的安全密钥包装器。
#[derive(ZeroizeOnDrop)]
struct SecureKey(Vec<u8>);

impl SecureKey {
    fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

impl AgeBackend {
    /// 创建新的安全加密后端。
    pub fn new(environment_id: impl Into<String>) -> Self {
        Self {
            config: AgeConfig::default(),
            environment_id: environment_id.into(),
            key_cache: Mutex::new(HashMap::new()),
        }
    }

    /// 设置 PBKDF2 迭代次数。
    pub fn with_iterations(mut self, iterations: u32) -> Self {
        self.config.iterations = iterations.max(100_000); // Minimum 100k iterations
        self
    }

    /// 禁用加密（仅用于测试）。
    pub fn disable(&mut self) {
        self.config.enabled = false;
    }

    /// 生成安全随机密钥。
    ///
    /// 使用 `rand::thread_rng()` 进行密码学安全的随机生成。
    pub fn generate_secure_key() -> Result<[u8; KEY_SIZE], SecretsError> {
        let mut key = [0u8; KEY_SIZE];
        rand::thread_rng().fill_bytes(&mut key);
        Ok(key)
    }

    /// 生成并存储新的加密密钥。
    ///
    /// 返回用于存储的十六进制编码密钥字符串。
    pub fn get_or_create_key(&self) -> Result<String, SecretsError> {
        // 检查密钥是否已存在于缓存中
        {
            let cache = self
                .key_cache
                .lock()
                .map_err(|_| SecretsError::StorageError("Lock failed".to_string()))?;
            if let Some(existing_key) = cache.get(&self.environment_id) {
                return Ok(hex::encode(existing_key.as_slice()));
            }
        }

        // 生成新的安全密钥
        let key_bytes = Self::generate_secure_key()?;

        // 存储在安全缓存中
        {
            let mut cache = self
                .key_cache
                .lock()
                .map_err(|_| SecretsError::StorageError("Lock failed".to_string()))?;
            cache.insert(
                self.environment_id.clone(),
                SecureKey::new(key_bytes.to_vec()),
            );
        }

        Ok(hex::encode(key_bytes))
    }

    /// 使用 PBKDF2 从密码派生密钥。
    ///
    /// 使用 SHA-256，支持可配置的迭代次数。
    pub fn derive_key_from_password(
        password: &str,
        salt: &[u8],
        iterations: u32,
    ) -> Result<[u8; KEY_SIZE], SecretsError> {
        let mut derived_key = [0u8; KEY_SIZE];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(
            password.as_bytes(),
            salt,
            iterations,
            &mut derived_key,
        );
        Ok(derived_key)
    }

    /// 生成 PBKDF2 随机盐值。
    pub fn generate_salt() -> Result<[u8; 16], SecretsError> {
        let mut salt = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt);
        Ok(salt)
    }

    /// 使用 AES-256-GCM 加密数据。
    ///
    /// 安全保证：
    /// - 认证加密（检测篡改）
    /// - 每次操作使用随机 nonce
    /// - 按环境隔离密钥
    pub fn encrypt(&self, plaintext: &[u8], key: &str) -> Result<String, SecretsError> {
        if !self.config.enabled {
            // Plaintext mode (for testing)
            return Ok(base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                plaintext,
            ));
        }

        // Parse key
        let key_bytes = hex::decode(key)
            .map_err(|e| SecretsError::Encryption(format!("Invalid key format: {}", e)))?;

        if key_bytes.len() != KEY_SIZE {
            return Err(SecretsError::Encryption(format!(
                "Invalid key size: expected {}, got {}",
                KEY_SIZE,
                key_bytes.len()
            )));
        }

        // Create cipher
        let key = Key::<Aes256Gcm>::from_slice(&key_bytes);
        let cipher = Aes256Gcm::new(key);

        // Generate random nonce (CRITICAL for security)
        let mut nonce_bytes = [0u8; NONCE_SIZE];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        // Encrypt
        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .map_err(|e| SecretsError::Encryption(format!("Encryption failed: {}", e)))?;

        // Combine nonce + ciphertext (nonce must be stored for decryption)
        let mut result = Vec::with_capacity(NONCE_SIZE + ciphertext.len());
        result.extend_from_slice(&nonce_bytes);
        result.extend_from_slice(&ciphertext);

        Ok(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            result,
        ))
    }

    /// 使用 AES-256-GCM 解密数据。
    ///
    /// 返回明文前验证数据真实性。
    pub fn decrypt(&self, ciphertext: &str, key: &str) -> Result<Vec<u8>, SecretsError> {
        if !self.config.enabled {
            return base64::Engine::decode(&base64::engine::general_purpose::STANDARD, ciphertext)
                .map_err(|e| SecretsError::Decryption(e.to_string()));
        }

        // Parse key
        let key_bytes = hex::decode(key)
            .map_err(|e| SecretsError::Decryption(format!("Invalid key format: {}", e)))?;

        if key_bytes.len() != KEY_SIZE {
            return Err(SecretsError::Decryption(format!(
                "Invalid key size: expected {}, got {}",
                KEY_SIZE,
                key_bytes.len()
            )));
        }

        // Decode combined nonce + ciphertext
        let combined =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, ciphertext)
                .map_err(|e| SecretsError::Decryption(format!("Invalid base64: {}", e)))?;

        if combined.len() < NONCE_SIZE + 16 {
            // Minimum: nonce (12) + auth tag (16)
            return Err(SecretsError::Decryption("Ciphertext too short".to_string()));
        }

        // 分离 nonce 和密文
        let (nonce_bytes, actual_ciphertext) = combined.split_at(NONCE_SIZE);

        // 创建密码器并解密
        let key = Key::<Aes256Gcm>::from_slice(&key_bytes);
        let cipher = Aes256Gcm::new(key);
        let nonce = Nonce::from_slice(nonce_bytes);

        let plaintext = cipher
            .decrypt(nonce, actual_ciphertext)
            .map_err(|e| SecretsError::Decryption(format!("Decryption failed: {}", e)))?;

        Ok(plaintext)
    }

    /// 获取环境 ID。
    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    /// Clear all cached keys (securely).
    pub fn clear_keys(&self) -> Result<(), SecretsError> {
        let mut cache = self
            .key_cache
            .lock()
            .map_err(|_| SecretsError::StorageError("Lock failed".to_string()))?;
        cache.clear(); // SecureKeys will be zeroized on drop
        Ok(())
    }
}

/// Secret sanitizer for detecting and redacting sensitive patterns.
pub struct SecretSanitizer;

impl SecretSanitizer {
    /// Detect sensitive patterns in text using simple string matching.
    pub fn detect(text: &str) -> Vec<SensitivePattern> {
        let mut patterns = Vec::new();
        let text_lower = text.to_lowercase();

        // 不使用正则的简单模式检测
        // 检查 API 密钥
        if text.contains("sk-") {
            patterns.push(SensitivePattern {
                name: "OpenAI API Key",
                pattern: "sk-",
            });
        }
        if text.contains("AKIA") {
            patterns.push(SensitivePattern {
                name: "AWS Access Key",
                pattern: "AKIA",
            });
        }
        if text.contains("ghp_") {
            patterns.push(SensitivePattern {
                name: "GitHub Token",
                pattern: "ghp_",
            });
        }

        // 检查 bearer 令牌
        if text_lower.contains("bearer ") {
            patterns.push(SensitivePattern {
                name: "Bearer Token",
                pattern: "bearer",
            });
        }

        // Check for password/secret references
        if text_lower.contains("password") {
            patterns.push(SensitivePattern {
                name: "Password Reference",
                pattern: "password",
            });
        }
        if text_lower.contains("secret") {
            patterns.push(SensitivePattern {
                name: "Secret Reference",
                pattern: "secret",
            });
        }

        patterns
    }

    /// Detect API key patterns.
    pub fn detect_api_keys(text: &str) -> bool {
        text.contains("sk-") || text.contains("AKIA")
    }

    /// Detect bearer token patterns.
    pub fn detect_bearer_tokens(text: &str) -> bool {
        text.to_lowercase().contains("bearer ")
    }

    /// Detect password references.
    pub fn detect_password_refs(text: &str) -> bool {
        text.to_lowercase().contains("password") || text.to_lowercase().contains("secret")
    }

    /// Sanitize text by redacting sensitive patterns.
    ///
    /// Returns a new string with sensitive values replaced by `***REDACTED***`.
    ///
    /// # Example
    ///
    /// ```rust
    /// use poem_secrets::SecretSanitizer;
    ///
    /// let sanitized = SecretSanitizer::sanitize("API key: sk-1234567890abcdef");
    /// assert!(sanitized.contains("***REDACTED***"));
    /// ```
    pub fn sanitize(text: &str) -> String {
        let mut result = text.to_string();

        // Redact OpenAI/Anthropic-style API keys (sk-xxx).
        // 下限 8 字符：覆盖测试用的 16 位 key 与真实 20+ 位 key。
        // sk-proj- 单独匹配（前缀更长，优先于 sk- 通配）。
        result = redact_pattern(
            result,
            r"sk-proj-[a-zA-Z0-9_-]{8,}",
            "sk-proj-***REDACTED***",
        );
        // sk-ant- keys (e.g. sk-ant-api03-...) contain hyphens, which the generic rule stops at.
        result = redact_pattern(result, r"sk-ant-[A-Za-z0-9_-]{8,}", "sk-ant-***REDACTED***");

        result = redact_pattern(result, r"sk-[a-zA-Z0-9]{8,}", "sk-***REDACTED***");

        // Redact AWS Access Keys
        result = redact_pattern(result, r"AKIA[A-Z0-9]{16}", "AKIA***REDACTED***");

        // Redact Bearer tokens
        result = redact_pattern(
            result,
            r"Bearer\s+[A-Za-z0-9\-._~+/]+=*",
            "Bearer ***REDACTED***",
        );

        // Redact GitHub tokens
        result = redact_pattern(result, r"ghp_[a-zA-Z0-9]{36}", "ghp_***REDACTED***");

        // Redact JWT tokens (three base64 segments)
        result = redact_pattern(
            result,
            r"eyJ[a-zA-Z0-9_-]*\.eyJ[a-zA-Z0-9_-]*\.[a-zA-Z0-9_-]*",
            "eyJ***REDACTED***",
        );

        // Redact private keys (PEM format)
        result = redact_pattern(
            result,
            r"-----BEGIN[ A-Z0-9]*PRIVATE KEY-----[\s\S]*?-----END[ A-Z0-9]*PRIVATE KEY-----",
            "***PRIVATE KEY REDACTED***",
        );

        // Redact generic secret=value patterns
        result = redact_pattern(
            result,
            r"(?i)(?:secret|token|api[_-]?key|password|passwd)[_-]?[a-z0-9_]*[=:\s]+[^\s]{8,}",
            "secret=***REDACTED***",
        );

        result
    }

    /// Sanitize text in-place.
    ///
    /// # Example
    ///
    /// ```rust
    /// use poem_secrets::SecretSanitizer;
    ///
    /// let mut text = "key: sk-1234567890".to_string();
    /// SecretSanitizer::sanitize_in_place(&mut text);
    /// assert!(text.contains("***REDACTED***"));
    /// ```
    pub fn sanitize_in_place(text: &mut String) {
        *text = Self::sanitize(text);
    }

    /// Check if text contains any secrets.
    pub fn contains_secrets(text: &str) -> bool {
        text.contains("sk-")
            || text.contains("AKIA")
            || text.contains("ghp_")
            || text.to_lowercase().contains("bearer ")
    }

    /// Count the number of detected secrets in text.
    pub fn count_secrets(text: &str) -> usize {
        let mut count = 0;

        // 保持计数语义与 `sanitize` 对齐，`sanitize` 在
        // OpenAI 风格的密钥包含至少八个字符时会将其编辑掉。
        count += count_pattern(text, r"sk-proj-[a-zA-Z0-9_-]{8,}");
        count += count_pattern(text, r"sk-ant-[A-Za-z0-9_-]{8,}");
        count += count_pattern(text, r"sk-[a-zA-Z0-9]{8,}");
        count += count_pattern(text, r"AKIA[A-Z0-9]{16}");
        count += count_pattern(text, r"Bearer\s+[A-Za-z0-9\-._~+/]+=*");

        count
    }
}

fn redact_pattern(text: String, pattern: &str, replacement: &str) -> String {
    match regex::Regex::new(pattern) {
        Ok(regex) => regex.replace_all(&text, replacement).into_owned(),
        Err(_) => text,
    }
}

fn count_pattern(text: &str, pattern: &str) -> usize {
    regex::Regex::new(pattern)
        .map(|regex| regex.find_iter(text).count())
        .unwrap_or(0)
}

/// Sensitive pattern detection result.
#[derive(Debug, Clone)]
pub struct SensitivePattern {
    pub name: &'static str,
    pub pattern: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_age_backend_creation() {
        let backend = AgeBackend::new("testid");
        assert!(backend.config.enabled);
        assert_eq!(backend.config.iterations, PBKDF2_ITERATIONS);
    }

    #[test]
    fn test_disable_encryption() {
        let mut backend = AgeBackend::new("testid");
        backend.disable();
        assert!(!backend.config.enabled);
    }

    #[test]
    fn test_generate_secure_key() {
        let key1 = AgeBackend::generate_secure_key().unwrap();
        let key2 = AgeBackend::generate_secure_key().unwrap();

        // 密钥应该不同（随机生成）
        assert_ne!(key1, key2);
        assert_eq!(key1.len(), KEY_SIZE);
    }

    #[test]
    fn test_get_or_create_key() {
        let backend = AgeBackend::new("testid");
        let key = backend.get_or_create_key().unwrap();

        // Should be 64 hex characters (32 bytes)
        assert_eq!(key.len(), 64);

        // 相同的后端应返回相同的密钥
        let key2 = backend.get_or_create_key().unwrap();
        assert_eq!(key, key2);
    }

    #[test]
    fn test_encrypt_decrypt_secure() {
        let backend = AgeBackend::new("testid");
        let key = backend.get_or_create_key().unwrap();
        let plaintext = b"secret data to encrypt";

        let encrypted = backend.encrypt(plaintext, &key).unwrap();
        let decrypted = backend.decrypt(&encrypted, &key).unwrap();

        assert_eq!(plaintext.to_vec(), decrypted);

        // 每次加密应产生不同的密文（随机 nonce）
        let encrypted2 = backend.encrypt(plaintext, &key).unwrap();
        assert_ne!(encrypted, encrypted2); // Different due to random nonce
    }

    #[test]
    fn test_encrypt_decrypt_disabled() {
        let mut backend = AgeBackend::new("testid");
        backend.disable();

        let key = backend.get_or_create_key().unwrap();
        let plaintext = b"test data";

        let encrypted = backend.encrypt(plaintext, &key).unwrap();
        let decrypted = backend.decrypt(&encrypted, &key).unwrap();

        assert_eq!(plaintext.to_vec(), decrypted);
    }

    #[test]
    fn test_derive_key_from_password() {
        let salt = AgeBackend::generate_salt().unwrap();
        let key = AgeBackend::derive_key_from_password("password123", &salt, 100_000).unwrap();

        assert_eq!(key.len(), KEY_SIZE);

        // Same password + salt = same key
        let key2 = AgeBackend::derive_key_from_password("password123", &salt, 100_000).unwrap();
        assert_eq!(key, key2);

        // Different password = different key
        let key3 = AgeBackend::derive_key_from_password("different", &salt, 100_000).unwrap();
        assert_ne!(key, key3);
    }

    #[test]
    fn test_invalid_key_size() {
        let backend = AgeBackend::new("testid");
        let short_key = hex::encode([0u8; 16]); // Only 16 bytes

        let result = backend.encrypt(b"test", &short_key);
        assert!(result.is_err());
    }

    #[test]
    fn test_key_isolation() {
        let backend1 = AgeBackend::new("env1");
        let backend2 = AgeBackend::new("env2");

        let key1 = backend1.get_or_create_key().unwrap();
        let key2 = backend2.get_or_create_key().unwrap();

        // 不同的环境应有不同的密钥
        assert_ne!(key1, key2);
    }

    #[test]
    fn test_clear_keys() {
        let backend = AgeBackend::new("testid");
        backend.get_or_create_key().unwrap();

        backend.clear_keys().unwrap();

        // After clearing, should generate new key
        let new_key = backend.get_or_create_key().unwrap();
        // 密钥应该仍然有效
        assert_eq!(new_key.len(), 64);
    }

    #[test]
    fn test_sanitizer_api_key_detection() {
        assert!(SecretSanitizer::detect_api_keys("key: sk-abc123"));
        assert!(SecretSanitizer::detect_api_keys("AWS AKIAIOSFODNN7EXAMPLE"));
        assert!(!SecretSanitizer::detect_api_keys("no key here"));
    }

    #[test]
    fn test_sanitizer_bearer_detection() {
        assert!(SecretSanitizer::detect_bearer_tokens(
            "Authorization: Bearer token"
        ));
        assert!(SecretSanitizer::detect_bearer_tokens("bearer token123"));
        assert!(!SecretSanitizer::detect_bearer_tokens("Basic auth"));
    }

    #[test]
    fn test_sanitizer_password_detection() {
        assert!(SecretSanitizer::detect_password_refs(
            "my password is secret"
        ));
        assert!(SecretSanitizer::detect_password_refs("secret key"));
        assert!(!SecretSanitizer::detect_password_refs("no sensitive info"));
    }

    #[test]
    fn test_sanitize_openai_key() {
        let text = "Using API key sk-abcd1234efgh5678ijkl9012mnop3456qrst7890uvwx";
        let sanitized = SecretSanitizer::sanitize(text);
        assert!(sanitized.contains("***REDACTED***"));
        assert!(!sanitized.contains("sk-abcd"));
    }

    #[test]
    fn test_sanitize_hyphenated_anthropic_and_openai_project_keys() {
        let ant = "key sk-ant-api03-AbCdEf123456_ghIjKl-mnOpQr";
        let sanitized = SecretSanitizer::sanitize(ant);
        assert!(!sanitized.contains("AbCdEf"), "{sanitized}");
        assert!(sanitized.contains("sk-ant-***REDACTED***"), "{sanitized}");

        let proj = "key sk-proj-AbCdEf123456_ghIjKl-mnOpQr";
        let sanitized = SecretSanitizer::sanitize(proj);
        assert!(!sanitized.contains("AbCdEf"), "{sanitized}");
        assert!(sanitized.contains("sk-proj-***REDACTED***"), "{sanitized}");

        assert_eq!(SecretSanitizer::count_secrets(ant), 1);
        assert_eq!(SecretSanitizer::count_secrets(proj), 1);
    }

    #[test]
    fn test_sanitize_aws_key() {
        let text = "AWS Key: AKIAIOSFODNN7EXAMPLE";
        let sanitized = SecretSanitizer::sanitize(text);
        assert!(sanitized.contains("***REDACTED***"));
        assert!(!sanitized.contains("AKIAIOSFODNN7EXAMPLE"));
    }

    #[test]
    fn test_sanitize_bearer_token() {
        let text = "Authorization: Bearer abc123def456ghi789";
        let sanitized = SecretSanitizer::sanitize(text);
        assert!(sanitized.contains("***REDACTED***"));
        assert!(!sanitized.contains("abc123def456"));
    }

    #[test]
    fn test_sanitize_jwt_token() {
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5";
        let sanitized = SecretSanitizer::sanitize(jwt);
        assert!(sanitized.contains("***REDACTED***"));
        assert!(!sanitized.contains("eyJhbGci"));
    }

    #[test]
    fn test_sanitize_in_place() {
        let mut text = "API key: sk-1234567890abcdef".to_string();
        SecretSanitizer::sanitize_in_place(&mut text);
        assert!(text.contains("***REDACTED***"));
        assert!(!text.contains("sk-123456"));
    }

    #[test]
    fn test_contains_secrets() {
        assert!(SecretSanitizer::contains_secrets("sk-1234567890"));
        assert!(SecretSanitizer::contains_secrets("AKIAIOSFODNN7EXAMPLE"));
        assert!(SecretSanitizer::contains_secrets("Bearer token123"));
        assert!(!SecretSanitizer::contains_secrets("hello world"));
    }

    #[test]
    fn test_count_secrets() {
        let text = "Keys: sk-1234567890 and AKIAIOSFODNN7EXAMPLE";
        let count = SecretSanitizer::count_secrets(text);
        assert!(count >= 2);
    }

    #[test]
    fn test_no_secrets_unchanged() {
        let text = "Hello, world!";
        let sanitized = SecretSanitizer::sanitize(text);
        assert_eq!(text, sanitized);
    }
}
