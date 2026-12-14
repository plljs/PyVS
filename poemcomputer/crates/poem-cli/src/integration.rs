//! 孤岛 crate 集成层。
//!
//! 本模块把 `poem-secrets` 接入 `poem-cli` 运行时，并重新导出
//! `poem-api::runtime_decorators` 中已被装饰器链使用的全局单例，
//! 统一运行时基础设施的入口，避免出现两套互不共享的实例。
//!
//! - [`RuntimeSecrets`] — 用 `MemorySecretStore` + `SecretSanitizer` 统一密钥存储与脱敏。
//!   保留独立单例，因为密钥存储是纯内存的、被 `build_http_provider` 写入、
//!   被日志/telemetry 脱敏路径读取。
//! - 语义缓存 / 限频器 / 事件总线：直接重新导出 `runtime_decorators` 的全局单例
//!   （`global_semantic_cache` / `global_rate_limiter` / `global_event_bus`），
//!   这些单例已被 `SemanticCacheProvider` / `RateLimitedProvider` /
//!   `EventEmittingProvider` 装饰器链使用。过去本模块曾为它们各自 `new` 一份
//!   独立实例，导致"两套缓存不共享"的语义混乱——现已统一到权威单例。

// 重新导出已被装饰器链使用的全局单例，作为统一入口。
// 这些函数返回 `&'static`，与装饰器链引用的是同一实例。
pub use poem_api::runtime_decorators::{
    global_event_bus, global_rate_limiter, global_semantic_cache,
};

use poem_secrets::{MemorySecretStore, SecretKey, SecretStore, SecretValue};
use std::sync::Arc;

// ── RuntimeSecrets ───────────────────────────────────────────────────────────

/// 运行时密钥存储。
///
/// 包装 `poem_secrets::MemorySecretStore`，提供统一的密钥读写 + 日志脱敏。
/// 真实生产部署可替换为 `AgeBackend` 加密文件后端。
pub struct RuntimeSecrets {
    store: Arc<MemorySecretStore>,
}

impl RuntimeSecrets {
    /// 创建内存型密钥存储。
    pub fn memory() -> Self {
        Self {
            store: Arc::new(MemorySecretStore::new()),
        }
    }

    /// 存储一个密钥。
    pub async fn set(&self, key: impl Into<String>, value: impl Into<String>) -> bool {
        let key = SecretKey::new(key);
        let value = SecretValue::new(value);
        self.store.set(key, value).await.is_ok()
    }

    /// 读取一个密钥。
    pub async fn get(&self, key: &str) -> Option<String> {
        let key = SecretKey::new(key.to_string());
        match self.store.get(&key).await {
            Ok(Some(value)) => Some(value.as_str().to_string()),
            _ => None,
        }
    }

    /// 删除一个密钥。
    pub async fn delete(&self, key: &str) -> bool {
        let key = SecretKey::new(key.to_string());
        self.store.delete(&key).await.unwrap_or(false)
    }

    /// 列出所有密钥名（不含值）。
    pub async fn list(&self) -> Vec<String> {
        match self.store.list().await {
            Ok(keys) => keys.into_iter().map(|k| k.as_str().to_string()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// 脱敏一段文本（API key、token 等）。
    pub fn sanitize(text: &str) -> String {
        poem_secrets::sanitize(text)
    }

    /// 原地脱敏。
    pub fn sanitize_in_place(text: &mut String) {
        poem_secrets::sanitize_in_place(text);
    }
}

impl Default for RuntimeSecrets {
    fn default() -> Self {
        Self::memory()
    }
}

// ── 全局运行时单例 ──────────────────────────────────────────────────────────

/// 全局运行时集成层。
///
/// 仅持有 `RuntimeSecrets`。语义缓存 / 限频器 / 事件总线已统一由
/// `poem_api::runtime_decorators` 的全局单例提供（见模块顶部重新导出），
/// 它们被装饰器链 `SemanticCacheProvider<RateLimitedProvider<EventEmittingProvider<P>>>`
/// 直接引用，无需在此再持有一份。
pub struct RuntimeIntegration {
    pub secrets: RuntimeSecrets,
}

impl Default for RuntimeIntegration {
    fn default() -> Self {
        Self {
            secrets: RuntimeSecrets::default(),
        }
    }
}

impl RuntimeIntegration {
    /// 获取全局运行时集成层。
    pub fn global() -> &'static Self {
        static INSTANCE: std::sync::OnceLock<RuntimeIntegration> = std::sync::OnceLock::new();
        INSTANCE.get_or_init(RuntimeIntegration::default)
    }
}

// ── 测试 ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn secrets_round_trip() {
        let secrets = RuntimeSecrets::memory();
        assert!(secrets.set("api_key", "sk-test-123").await);
        assert_eq!(
            secrets.get("api_key").await,
            Some("sk-test-123".to_string())
        );
        assert!(secrets.delete("api_key").await);
        assert!(secrets.get("api_key").await.is_none());
    }

    #[tokio::test]
    async fn secrets_sanitize_redacts_keys() {
        let sanitized = RuntimeSecrets::sanitize("key: sk-1234567890abcdef");
        assert!(!sanitized.contains("sk-1234567890abcdef"));
    }

    /// 语义缓存统一到 runtime_decorators 的全局单例后，
    /// 重新导出的函数应返回同一 `&'static` 引用（与装饰器链共享实例）。
    #[test]
    fn global_semantic_cache_is_stable_singleton() {
        let a = global_semantic_cache() as *const _;
        let b = global_semantic_cache() as *const _;
        assert_eq!(a, b, "global_semantic_cache 必须返回同一单例");
    }

    #[test]
    fn global_event_bus_is_stable_singleton() {
        let a = global_event_bus() as *const _;
        let b = global_event_bus() as *const _;
        assert_eq!(a, b, "global_event_bus 必须返回同一单例");
    }

    #[test]
    fn global_runtime_secrets_lazily_initialized() {
        let rt = RuntimeIntegration::global();
        // 写入 + 读取闭环，验证密钥存储真实可用。
        let rt_clone = rt;
        let handle = tokio::runtime::Runtime::new().unwrap();
        handle.block_on(async {
            assert!(rt_clone.secrets.set("lazy_key", "lazy_val").await);
            assert_eq!(
                rt_clone.secrets.get("lazy_key").await,
                Some("lazy_val".to_string())
            );
        });
    }
}
