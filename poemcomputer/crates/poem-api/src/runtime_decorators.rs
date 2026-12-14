//! 运行时装饰器：把语义缓存、客户端限频和事件分发接入 `ModelProvider` 调用链。
//!
//! 每个装饰器包裹任意 provider，不修改被包裹 provider 的内部结构；组合顺序由运行时组装点决定。
//!
//! 装饰器组合链：
//!
//! ```text
//! RealModelProvider                  // 真实 HTTP 请求
//!   ← SemanticCacheProvider           // prompt 近似缓存
//!     ← RateLimitedProvider           // TokenBucket + SlidingWindow 限频
//!       ← EventEmittingProvider       // agent/tool 生命周期事件分发
//! ```
//!
//! 本模块的语义缓存与 `response_cache` 的 SHA256 精确缓存互补：前者允许 prompt 近似命中，
//! 后者只接受完全相同的确定性请求。

// 外部底层 crate 提供缓存、限频、事件和 telemetry 能力；本模块只负责把它们适配到 provider trait。
use crate::{ApiError, ModelProvider, ModelRequest, ModelStreamResponse};
use poem_cache::{
    BigramSimilarity, CacheConfig, CacheKey, LayeredCache, SemanticCache,
    SemanticSimilarityProvider,
};
use poem_event_bus::{Event, EventBus, EventBusConfig};
use poem_rate_limit::{MultiTierLimiter, RateLimitStatus, RateLimiter, SlidingWindow, TokenBucket};
use poem_telemetry::runtime_metrics;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
use tokio::sync::Mutex;

// ─────────────────────────────────────────────────────────────────────────────
// 类型别名：装饰器链最终类型（供 build_http_provider 返回类型使用）
// ─────────────────────────────────────────────────────────────────────────────

/// 装饰器链的最终类型：语义缓存包裹限频，限频包裹事件分发，最内层为真实 provider。
pub type DecoratedProvider<P> =
    SemanticCacheProvider<RateLimitedProvider<EventEmittingProvider<P>>>;

// ─────────────────────────────────────────────────────────────────────────────
// 全局单例：语义缓存 / 限频器 / 事件总线
// ─────────────────────────────────────────────────────────────────────────────

/// 全局语义缓存（bigram Jaccard，threshold 0.92）。
///
/// 内存型，容量 2048 条。key 为 prompt 摘要，value 为响应在
/// [`ResponseStore`] 中的句柄。
///
/// **单例说明**：此函数返回 `&'static`，与装饰器链 `SemanticCacheProvider`
/// 共享同一实例。`poem-cli::integration` 模块重新导出此函数作为统一入口，
/// 避免出现两套互不共享的缓存实例。
pub fn global_semantic_cache() -> &'static SemanticCache {
    static CACHE: OnceLock<SemanticCache> = OnceLock::new();
    CACHE.get_or_init(|| {
        SemanticCache::with_provider(
            LayeredCache::memory_only(CacheConfig {
                max_entries: 2048,
                ..Default::default()
            }),
            ScopedPromptSimilarity,
            0.92,
        )
        .with_index_capacity(2048)
    })
}

const SEMANTIC_SCOPE_SEPARATOR: char = '\u{1e}';

#[derive(Debug)]
struct ScopedPromptSimilarity;

impl SemanticSimilarityProvider for ScopedPromptSimilarity {
    fn similarity(&self, left: &str, right: &str) -> f32 {
        let Some((left_scope, left_text)) = left.split_once(SEMANTIC_SCOPE_SEPARATOR) else {
            return 0.0;
        };
        let Some((right_scope, right_text)) = right.split_once(SEMANTIC_SCOPE_SEPARATOR) else {
            return 0.0;
        };
        if left_scope != right_scope {
            return 0.0;
        }
        BigramSimilarity.similarity(left_text, right_text)
    }
}

/// 全局限频器（TokenBucket 60/s 突发 + SlidingWindow 60s 内 1000 请求）。
///
/// **单例说明**：与 `RateLimitedProvider` 装饰器共享同一实例。
pub fn global_rate_limiter() -> &'static MultiTierLimiter {
    static LIMITER: OnceLock<MultiTierLimiter> = OnceLock::new();
    LIMITER.get_or_init(|| {
        MultiTierLimiter::new()
            .add(TokenBucket::new(60, 60))
            .add(SlidingWindow::new(60, 1000))
    })
}

/// 全局事件总线（broadcast 容量 1024，每订阅者 256，持久化最近 10000 条）。
///
/// **单例说明**：与 `EventEmittingProvider` 装饰器共享同一实例。
pub fn global_event_bus() -> &'static EventBus {
    static BUS: OnceLock<EventBus> = OnceLock::new();
    BUS.get_or_init(|| {
        EventBus::new(EventBusConfig {
            broadcast_capacity: 1024,
            subscription_capacity: 256,
            persist_events: true,
            max_persisted: 10000,
        })
    })
}

/// 响应存储：把 [`ModelStreamResponse`]（未实现 Serialize）按 prompt 摘要句柄保存。
///
/// [`SemanticCache`] 只负责 key 的相似度检索；value 在此处以对象形式保留，
/// 避免 ModelStreamResponse 派生 Serialize 的连锁改动。
fn global_response_store() -> &'static ResponseStore {
    static STORE: OnceLock<ResponseStore> = OnceLock::new();
    STORE.get_or_init(ResponseStore::default)
}

struct ResponseStore {
    inner: Mutex<ResponseStoreState>,
    capacity: usize,
}

#[derive(Default)]
struct ResponseStoreState {
    entries: HashMap<String, Arc<ModelStreamResponse>>,
    access_order: VecDeque<String>,
}

impl Default for ResponseStore {
    fn default() -> Self {
        Self::with_capacity(2048)
    }
}

impl ResponseStore {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(ResponseStoreState::default()),
            capacity: capacity.max(1),
        }
    }

    async fn get(&self, key: &str) -> Option<Arc<ModelStreamResponse>> {
        let mut guard = self.inner.lock().await;
        let response = guard.entries.get(key).cloned()?;
        guard.access_order.retain(|candidate| candidate != key);
        guard.access_order.push_back(key.to_string());
        Some(response)
    }

    async fn insert(&self, key: String, response: Arc<ModelStreamResponse>) {
        let mut guard = self.inner.lock().await;
        guard.access_order.retain(|candidate| candidate != &key);
        guard.entries.insert(key.clone(), response);
        guard.access_order.push_back(key);
        while guard.entries.len() > self.capacity {
            if let Some(evicted) = guard.access_order.pop_front() {
                guard.entries.remove(&evicted);
            } else {
                break;
            }
        }
    }

    async fn remove(&self, key: &str) {
        let mut guard = self.inner.lock().await;
        guard.entries.remove(key);
        guard.access_order.retain(|candidate| candidate != key);
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 语义缓存装饰器
// ─────────────────────────────────────────────────────────────────────────────

/// 语义近似缓存装饰器。
///
/// 与 [`crate::response_cache::CachedModelProvider`] 的精确哈希缓存互补：
/// 当已有精确缓存命中时，应置于其外层（先精确后语义），避免重复计算。
///
/// 缓存资格沿用 [`crate::response_cache::is_cache_eligible`]：仅对非流式、
/// temperature=0、无工具调用的确定性请求启用，避免缓存带副作用的响应。
pub struct SemanticCacheProvider<P> {
    inner: P,
    namespace: String,
    near_duplicate_matching: bool,
}

impl<P> SemanticCacheProvider<P> {
    pub fn new(inner: P) -> Self {
        Self {
            inner,
            namespace: String::new(),
            near_duplicate_matching: false,
        }
    }

    /// 将语义匹配限制在嵌入运行时选定的权限范围内。
    ///
    /// 调用方应使用提供商/工作区标识的稳定、非机密摘要。
    /// 每个键都会独立包含请求会话，因此该作用域不会削弱会话隔离。
    pub fn with_namespace(mut self, namespace: impl Into<String>) -> Self {
        self.namespace = namespace.into();
        self
    }

    /// 显式启用词法近重复响应复用。
    ///
    /// 默认禁用此功能，因为词法相似并不能证明语义等价。
    /// 精确的确定性缓存仍保持启用。
    pub fn with_near_duplicate_matching(mut self, enabled: bool) -> Self {
        self.near_duplicate_matching = enabled;
        self
    }

    /// 访问被包裹的内层 provider。
    pub fn inner(&self) -> &P {
        &self.inner
    }
}

impl<P: ModelProvider> ModelProvider for SemanticCacheProvider<P> {
    fn stream_message_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut crate::ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        if !crate::response_cache::is_cache_eligible(&request) {
            runtime_metrics().record_response_cache("semantic_bypass");
            return self.inner.stream_message_with_callback(request, callback);
        }
        let response = self.stream_message(request)?;
        for event in &response.events {
            callback(&crate::ModelStreamEvent::Query(event.clone()));
        }
        Ok(response)
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        // 仅对确定性、无副作用请求启用语义缓存；其余请求直接交给内层 provider。
        if !crate::response_cache::is_cache_eligible(&request) {
            runtime_metrics().record_response_cache("semantic_bypass");
            return self.inner.stream_message(request);
        }

        let prompt_key = semantic_prompt_key(&self.namespace, &request);
        // 缓存只保存句柄字节，完整响应由 ResponseStore 按同一键单独持有。
        let cache_key = CacheKey::new(prompt_key.clone());

        // 同步 provider trait 需要等待异步语义缓存查询。
        let cached_result = tokio_block_on(async {
            if self.near_duplicate_matching {
                global_semantic_cache()
                    .get(&cache_key)
                    .await
                    .map(|(value, _is_exact)| value)
            } else {
                global_semantic_cache().get_exact(&cache_key).await
            }
        });
        let cached = match cached_result {
            Ok(cached) => cached,
            Err(error) => {
                runtime_metrics().record_response_cache("semantic_read_error");
                tracing::warn!(provider = self.name(), %error, "semantic cache lookup failed");
                None
            }
        };

        if let Some(stored_key_bytes) = cached {
            // 语义缓存返回的是摘要句柄；只有 ResponseStore 仍保有对象时才算真正命中。
            let stored_key = String::from_utf8_lossy(&stored_key_bytes).into_owned();
            if let Some(response) = tokio_block_on(global_response_store().get(&stored_key)) {
                runtime_metrics().record_response_cache("semantic_hit");
                tracing::debug!(
                    provider = self.name(),
                    "semantic cache hit, skipping API call"
                );
                return Ok((*response).clone());
            }
            let stale_key = CacheKey::new(stored_key.clone());
            if let Err(error) = tokio_block_on(global_semantic_cache().remove(&stale_key)) {
                tracing::warn!(provider = self.name(), %error, key = %stored_key, "failed to remove stale semantic cache handle");
            }
        }

        runtime_metrics().record_response_cache("semantic_miss");
        // 未命中时保持原请求不变，交给内层 provider 发起实际调用。
        let response = self.inner.stream_message(request)?;
        // 只有正常 end_turn 响应才写入缓存，避免保存错误、截断或工具中间状态。
        if response.stop_reason.as_deref() == Some("end_turn") {
            let response_arc = Arc::new(response.clone());
            let store_key = prompt_key.clone();
            let cache_write = tokio_block_on(async {
                global_response_store()
                    .insert(store_key.clone(), response_arc)
                    .await;
                if let Err(error) = global_semantic_cache()
                    .set(&cache_key, prompt_key.into_bytes())
                    .await
                {
                    global_response_store().remove(&store_key).await;
                    return Err(error);
                }
                Ok(())
            });
            if let Err(error) = cache_write {
                runtime_metrics().record_response_cache("semantic_write_error");
                tracing::warn!(provider = self.name(), %error, "semantic cache write failed and response store was rolled back");
            }
        }
        Ok(response)
    }
}

/// 构建用于模糊查找的作用域提示键。
///
/// 与安全及响应相关的字段形成精确 SHA-256 作用域。
/// 只有分隔符之后的消息文本参与模糊比较。
fn semantic_prompt_key(namespace: &str, request: &ModelRequest) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hash_semantic_scope(&mut hasher, "version", &3u8);
    hash_semantic_scope(&mut hasher, "namespace", &namespace);
    hash_semantic_scope(&mut hasher, "session", &request.session_id);
    hash_semantic_scope(&mut hasher, "model", &request.model);
    hash_semantic_scope(&mut hasher, "provider_hint", &request.provider_hint);
    hash_semantic_scope(&mut hasher, "max_tokens", &request.max_tokens);
    hash_semantic_scope(&mut hasher, "temperature", &request.temperature);
    hash_semantic_scope(&mut hasher, "effort", &request.effort);
    hash_semantic_scope(&mut hasher, "system_prompt", &request.system_prompt);
    hash_semantic_scope(&mut hasher, "system_blocks", &request.system_blocks);
    hash_semantic_scope(&mut hasher, "output_format", &request.output_format_json);
    hash_semantic_scope(&mut hasher, "query_source", &request.query_source);
    hash_semantic_scope(
        &mut hasher,
        "non_interactive",
        &request.is_non_interactive_session,
    );
    hash_semantic_scope(
        &mut hasher,
        "append_system",
        &request.has_append_system_prompt,
    );

    let mut prompt_text = String::new();
    for message in &request.messages {
        hash_semantic_scope(&mut hasher, "role", &message.role);
        hash_semantic_scope(&mut hasher, "meta", &message.is_meta);
        hash_semantic_scope(&mut hasher, "cache_control", &message.cache_control);
        for block in &message.content {
            if let poem_protocol::ContentBlock::Text { text } = block {
                prompt_text.push_str(text);
                prompt_text.push('\u{1f}');
            } else {
                hash_semantic_scope(&mut hasher, "non_text_block", block);
            }
        }
    }
    format!(
        "{}{}{}",
        hex::encode(hasher.finalize()),
        SEMANTIC_SCOPE_SEPARATOR,
        prompt_text
    )
}

fn hash_semantic_scope(hasher: &mut sha2::Sha256, label: &str, value: &impl std::fmt::Debug) {
    use sha2::Digest;
    let encoded = format!("{value:?}");
    hasher.update((label.len() as u64).to_le_bytes());
    hasher.update(label.as_bytes());
    hasher.update((encoded.len() as u64).to_le_bytes());
    hasher.update(encoded.as_bytes());
}

#[cfg(test)]
mod cache_scope_tests {
    use super::{ResponseStore, ScopedPromptSimilarity, semantic_prompt_key};
    use crate::{ModelRequest, ModelStreamResponse, Usage};
    use poem_cache::SemanticSimilarityProvider;
    use poem_protocol::{Message, SessionId};
    use std::sync::Arc;

    fn request(session: &str) -> ModelRequest {
        ModelRequest::new(
            SessionId::new(session).unwrap(),
            "test-model",
            vec![Message::text(
                poem_protocol::MessageRole::User,
                "same prompt",
            )],
        )
        .unwrap()
    }

    #[test]
    fn full_runtime_provider_chain_delivers_events_before_completion() {
        use crate::{ModelEventCallback, ModelProvider, ModelStreamEvent};
        use std::sync::atomic::{AtomicBool, Ordering};
        struct LiveProvider(Arc<AtomicBool>);
        impl ModelProvider for LiveProvider {
            fn name(&self) -> &'static str {
                "live-chain-regression"
            }
            fn stream_message(
                &self,
                _: ModelRequest,
            ) -> Result<ModelStreamResponse, crate::ApiError> {
                panic!("buffered provider must never be used for a live request")
            }
            fn stream_message_with_callback(
                &self,
                _: ModelRequest,
                callback: &mut ModelEventCallback<'_>,
            ) -> Result<ModelStreamResponse, crate::ApiError> {
                callback(&ModelStreamEvent::Query(
                    poem_protocol::QueryEvent::AssistantDelta {
                        text: "live response".into(),
                    },
                ));
                assert!(
                    self.0.load(Ordering::SeqCst),
                    "callback must run before HTTP request completes"
                );
                Ok(ModelStreamResponse {
                    events: vec![],
                    usage: Usage::default(),
                    stop_reason: Some("end_turn".into()),
                })
            }
        }
        let observed = Arc::new(AtomicBool::new(false));
        let provider = crate::response_cache::CachedModelProvider::with_global_cache(
            super::SemanticCacheProvider::new(super::RateLimitedProvider::new(
                super::EventEmittingProvider::new(LiveProvider(observed.clone())),
            )),
            "live-chain-test",
        );
        let callback_observed = observed.clone();
        let mut callback: ModelEventCallback<'_> = Box::new(move |event| {
            if matches!(
                event,
                ModelStreamEvent::Query(poem_protocol::QueryEvent::AssistantDelta { .. })
            ) {
                callback_observed.store(true, Ordering::SeqCst);
            }
        });
        let mut request = request("live-chain-session");
        request.stream = true;
        provider
            .stream_message_with_callback(request, &mut callback)
            .unwrap();
        assert!(observed.load(Ordering::SeqCst));
    }

    #[test]
    fn semantic_digest_isolated_by_namespace_and_session() {
        let first = request("session-a");
        assert_ne!(
            semantic_prompt_key("workspace-a", &first),
            semantic_prompt_key("workspace-b", &first)
        );
        let second = request("session-b");
        assert_ne!(
            semantic_prompt_key("workspace-a", &first),
            semantic_prompt_key("workspace-a", &second)
        );
    }

    #[test]
    fn scoped_similarity_allows_nearby_text_only_within_exact_scope() {
        let mut first = request("session-a");
        first.messages[0] = Message::text(
            poem_protocol::MessageRole::User,
            "same prompt with enough stable surrounding context to keep one tiny suffix edit nearby",
        );
        let mut nearby = first.clone();
        nearby.messages[0] = Message::text(
            poem_protocol::MessageRole::User,
            "same prompt with enough stable surrounding context to keep one tiny suffix edit nearby.",
        );
        let left = semantic_prompt_key("workspace-a", &first);
        let right = semantic_prompt_key("workspace-a", &nearby);
        assert!(ScopedPromptSimilarity.similarity(&left, &right) > 0.9);

        let other_session = semantic_prompt_key("workspace-a", &request("session-b"));
        assert_eq!(
            ScopedPromptSimilarity.similarity(&left, &other_session),
            0.0
        );
    }

    fn response(tag: &str) -> Arc<ModelStreamResponse> {
        Arc::new(ModelStreamResponse {
            events: Vec::new(),
            usage: Usage::default(),
            stop_reason: Some(tag.to_string()),
        })
    }

    #[tokio::test]
    async fn response_store_evicts_least_recently_used_entry() {
        let store = ResponseStore::with_capacity(2);
        store.insert("a".to_string(), response("a")).await;
        store.insert("b".to_string(), response("b")).await;
        assert!(store.get("a").await.is_some());

        store.insert("c".to_string(), response("c")).await;

        assert!(store.get("a").await.is_some());
        assert!(store.get("b").await.is_none());
        assert!(store.get("c").await.is_some());
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 客户端限频装饰器
// ─────────────────────────────────────────────────────────────────────────────

/// 客户端限频装饰器。
///
/// 在每次请求前检查 [`MultiTierLimiter`]（TokenBucket 突发 + SlidingWindow 稳态）。
/// 超限时返回 [`ApiError::RateLimit`]，让上层重试逻辑按退避等待，而非把突发流量
/// 打到上游 provider 触发服务端 429。
pub struct RateLimitedProvider<P> {
    inner: P,
}

impl<P> RateLimitedProvider<P> {
    pub fn new(inner: P) -> Self {
        Self { inner }
    }

    /// 访问被包裹的内层 provider。
    pub fn inner(&self) -> &P {
        &self.inner
    }

    /// 查询限频状态（诊断用）。
    pub fn status(&self, key: &str) -> RateLimitStatus {
        tokio_block_on(global_rate_limiter().status(key))
    }
}

impl<P: ModelProvider> ModelProvider for RateLimitedProvider<P> {
    fn stream_message_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut crate::ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let allowed =
            tokio_block_on(global_rate_limiter().check(self.name())).map_err(|error| {
                ApiError::ProviderUnavailable {
                    reason: format!("client-side rate limiter failed: {error}"),
                }
            })?;
        if !allowed {
            return Err(ApiError::RateLimit {
                reason: "client-side rate limiter deferred request".into(),
                retry_after_seconds: Some(1),
            });
        }
        self.inner.stream_message_with_callback(request, callback)
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        let limiter_key = self.name();
        // 使用 provider 名称作为共享限频键，使同一 provider 的实例共同受控。
        let allowed =
            tokio_block_on(global_rate_limiter().check(limiter_key)).map_err(|error| {
                ApiError::ProviderUnavailable {
                    reason: format!("client-side rate limiter failed: {error}"),
                }
            })?;
        if !allowed {
            tracing::warn!(
                provider = limiter_key,
                "client-side rate limit exceeded, deferring request"
            );
            return Err(ApiError::RateLimit {
                reason: "client-side rate limiter deferred request".to_string(),
                retry_after_seconds: Some(1),
            });
        }
        self.inner.stream_message(request)
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 事件分发装饰器
// ─────────────────────────────────────────────────────────────────────────────

/// 事件分发装饰器。
///
/// 在 provider 请求前后向全局 [`EventBus`] 发布事件，使外部订阅者（监控、
/// 审计、UI）能观测 provider 调用生命周期。发布失败不影响主流程。
pub struct EventEmittingProvider<P> {
    inner: P,
    source: String,
}

impl<P> EventEmittingProvider<P> {
    pub fn new(inner: P) -> Self {
        Self {
            inner,
            source: "model_provider".to_string(),
        }
    }

    pub fn with_source(inner: P, source: impl Into<String>) -> Self {
        Self {
            inner,
            source: source.into(),
        }
    }

    /// 访问被包裹的内层 provider。
    pub fn inner(&self) -> &P {
        &self.inner
    }

    async fn emit(&self, event_type: &str, payload: serde_json::Value) {
        let event = Event::new(event_type, payload, self.source.clone());
        let _ = global_event_bus().publish(event).await;
    }
}

impl<P: ModelProvider> ModelProvider for EventEmittingProvider<P> {
    fn stream_message_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut crate::ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        tokio_block_on(self.emit(
            "provider.request",
            serde_json::json!({
                "provider": self.name(), "model": request.model, "messages": request.messages.len()
            }),
        ));
        let result = self.inner.stream_message_with_callback(request, callback);
        match &result {
            Ok(response) => tokio_block_on(self.emit("provider.response", serde_json::json!({
                "provider": self.name(), "stop_reason": response.stop_reason,
                "input_tokens": response.usage.input_tokens, "output_tokens": response.usage.output_tokens
            }))),
            Err(error) => tokio_block_on(self.emit("provider.error", serde_json::json!({
                "provider": self.name(), "error": error.to_string()
            }))),
        }
        result
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        let provider_name = self.name().to_string();
        let model = request.model.clone();
        let message_count = request.messages.len();

        // 请求前事件用于记录模型、provider 和消息数量；发布失败不阻断主请求。
        tokio_block_on(self.emit(
            "provider.request",
            serde_json::json!({
                "provider": provider_name,
                "model": model,
                "messages": message_count,
            }),
        ));

        match self.inner.stream_message(request) {
            Ok(response) => {
                // 成功事件记录停止原因和 token 用量，供监控统计而不改变响应。
                let stop = response.stop_reason.clone();
                let input = response.usage.input_tokens;
                let output = response.usage.output_tokens;
                tokio_block_on(self.emit(
                    "provider.response",
                    serde_json::json!({
                        "provider": provider_name,
                        "stop_reason": stop,
                        "input_tokens": input,
                        "output_tokens": output,
                    }),
                ));
                Ok(response)
            }
            Err(error) => {
                // 失败事件只携带错误文本用于诊断，原始错误仍按 provider 链向上返回。
                tokio_block_on(self.emit(
                    "provider.error",
                    serde_json::json!({
                        "provider": provider_name,
                        "error": error.to_string(),
                    }),
                ));
                Err(error)
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 辅助：在同步 ModelProvider 接口内阻塞执行 async 调用
// ─────────────────────────────────────────────────────────────────────────────

/// 在当前线程阻塞执行一个 future。
///
/// `ModelProvider::stream_message` 是同步接口，而 SemanticCache/EventBus/RateLimiter
/// 是 async。此函数在 tokio runtime 上下文内阻塞执行 future：
/// - **multi_thread runtime**：用 `tokio::task::block_in_place` + `Handle::block_on`，
///   把阻塞移到阻塞线程池，不占用 worker 线程。
/// - **current_thread runtime**：直接 `Handle::block_on`（block_in_place 在此 panic）。
/// - **无 runtime**：新建临时 current_thread runtime（仅诊断/测试路径）。
fn tokio_block_on<F: std::future::Future>(future: F) -> F::Output {
    match tokio::runtime::Handle::try_current() {
        Ok(handle)
            if matches!(
                handle.runtime_flavor(),
                tokio::runtime::RuntimeFlavor::MultiThread
            ) =>
        {
            tokio::task::block_in_place(|| handle.block_on(future))
        }
        // 这些装饰器 future 仅使用内存中的异步锁和队列。
        // 直接驱动它们可避免在单线程运行时中嵌套调用 Handle::block_on。
        _ => futures::executor::block_on(future),
    }
}
