//! PoemAI 密钥管理。
//!
//! 本 crate 提供密钥管理功能，包含：
//! - 多种后端（内存、文件、环境变量）
//! - 安全存储与加密（age）
//! - OS keyring 集成
//! - 密钥轮换支持
//! - 敏感数据清零
//! - 日志与输出的密钥脱敏
//!
//! 借鉴 Codex 的密钥管理模式：
//! - age 加密 + OS keyring 存储
//! - 原子文件写入
//! - 密钥脱敏检测
//!
//! # 示例：密钥脱敏
//!
//! ```rust
//! use poem_secrets::SecretSanitizer;
//!
//! let text = "API key: sk-1234567890";
//! let sanitized = SecretSanitizer::sanitize(text);
//! assert!(sanitized.contains("***REDACTED***"));
//! ```

pub mod age_backend;
pub mod error;
pub mod primitives;
pub mod store;

pub use age_backend::{AgeBackend, AgeConfig, SecretSanitizer};
pub use error::{SecretsError, SecretsResult};
pub use primitives::{
    SecretBackendType, SecretKey, SecretMetadata, SecretValue, SecretVersion, SecretVersionStatus,
};
pub use store::{EnvSecretStore, MemorySecretStore, SecretStore};

/// 便捷的文本脱敏函数。
pub fn sanitize(text: &str) -> String {
    SecretSanitizer::sanitize(text)
}

/// 便捷的原地文本脱敏函数。
pub fn sanitize_in_place(text: &mut String) {
    SecretSanitizer::sanitize_in_place(text)
}
