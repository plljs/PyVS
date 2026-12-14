//! 面向确定性模型请求的保守型内存精确响应缓存。
//!
//! 仅缓存完全相同且无明显副作用的请求；通过 TTL、容量上限、LRU 淘汰和 single-flight
//! 避免缓存无限增长及同一 key 的并发重复请求。

// 缓存核心依赖：请求/响应模型、协议内容块、哈希计算，以及并发状态同步原语。
use crate::{ApiError, ModelProvider, ModelRequest, ModelStreamResponse};
use poem_protocol::ContentBlock;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// 精确响应缓存的容量、大小和过期策略。
#[derive(Debug, Clone)]
pub struct ResponseCacheConfig {
    /// 最多保留的缓存条目数。
    pub max_entries: usize,
    /// 缓存总字节上限；超出时优先淘汰最久未访问条目。
    pub max_size_bytes: usize,
    /// 单条缓存响应的 TTL。
    pub ttl: Duration,
}

impl Default for ResponseCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 256,
            max_size_bytes: 64 * 1024 * 1024,
            ttl: Duration::from_secs(5 * 60),
        }
    }
}

/// 缓存命中、未命中、绕过及当前占用情况的快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResponseCacheStats {
    /// 命中次数。
    pub hits: u64,
    /// 未命中并由本次请求负责生成响应的次数。
    pub misses: u64,
    /// 因配置或请求条件不满足而绕过缓存的次数。
    pub bypasses: u64,
    /// 当前有效条目数。
    pub entries: usize,
    /// 当前缓存占用字节数。
    pub size_bytes: usize,
}

#[derive(Clone)]
struct CacheEntry {
    response: ModelStreamResponse,
    inserted: Instant,
    last_access: u64,
    size_bytes: usize,
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<String, CacheEntry>,
    in_flight: HashSet<String>,
    access_clock: u64,
    size_bytes: usize,
}

/// 精确响应缓存装饰器。
///
/// 只对 `is_cache_eligible` 判定为安全的确定性请求启用缓存；其他请求直接转发给内部 provider。
pub struct ExactResponseCache {
    config: ResponseCacheConfig,
    state: Mutex<CacheState>,
    changed: Condvar,
    hits: AtomicU64,
    misses: AtomicU64,
    bypasses: AtomicU64,
}

impl ExactResponseCache {
    pub fn new(config: ResponseCacheConfig) -> Self {
        // 状态、统计计数和 single-flight 通知均从空缓存开始。
        Self {
            config,
            state: Mutex::new(CacheState::default()),
            changed: Condvar::new(),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            bypasses: AtomicU64::new(0),
        }
    }

    /// 返回缓存统计快照；原子计数器保证并发更新不会破坏统计。
    pub fn stats(&self) -> ResponseCacheStats {
        let state = self.lock_state();
        ResponseCacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            bypasses: self.bypasses.load(Ordering::Relaxed),
            entries: state.entries.len(),
            size_bytes: state.size_bytes,
        }
    }

    /// 清空所有已保存响应，但保留累计命中/未命中计数。
    pub fn clear(&self) {
        let mut state = self.lock_state();
        state.entries.clear();
        state.size_bytes = 0;
    }

    fn lock_state(&self) -> MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(|poisoned| {
            tracing::error!("recovering poisoned exact response cache lock");
            poisoned.into_inner()
        })
    }

    /// 为请求占有 key；命中直接返回，首个请求成为 owner，其余请求等待通知。
    fn reserve<'a>(
        &'a self,
        key: String,
        request: &ModelRequest,
    ) -> Result<CacheLookup<'a>, ApiError> {
        if self.config.max_entries == 0
            || self.config.max_size_bytes == 0
            || self.config.ttl.is_zero()
        {
            // 任一容量或 TTL 配置为零都显式关闭缓存，避免进入等待状态。
            self.bypasses.fetch_add(1, Ordering::Relaxed);
            return Ok(CacheLookup::Bypass);
        }
        let mut state = self.lock_state();
        loop {
            // 每次循环先清理 TTL 过期项，保证过期条目不会阻塞容量判断或误报命中。
            remove_expired(&mut state, self.config.ttl);
            if state.entries.contains_key(&key) {
                state.access_clock = state.access_clock.saturating_add(1);
                let access_clock = state.access_clock;
                if let Some(entry) = state.entries.get_mut(&key) {
                    entry.last_access = access_clock;
                    let response = entry.response.clone();
                    self.hits.fetch_add(1, Ordering::Relaxed);
                    return Ok(CacheLookup::Hit(response));
                }
                // 状态已锁定，这只是为了防范未来重构在查找与访问之间修改映射。
                tracing::warn!("exact response cache entry disappeared during lookup");
            }
            if state.in_flight.insert(key.clone()) {
                // 首个请求成为 owner；其余相同 key 请求等待该 owner 完成或释放预留。
                self.misses.fetch_add(1, Ordering::Relaxed);
                return Ok(CacheLookup::Owner(CacheReservation {
                    cache: self,
                    key: Some(key),
                }));
            }
            if request.is_cancelled() {
                // 等待 single-flight 期间响应调用方取消，立即退出而不继续占用等待循环。
                return Err(ApiError::Cancelled);
            }
            let waited = self.changed.wait_timeout(state, Duration::from_millis(50));
            // 有界等待既响应 owner 的通知，也定期重新检查取消状态和 TTL。
            state = match waited {
                Ok((guard, _)) => guard,
                Err(poisoned) => {
                    tracing::error!("recovering poisoned exact response cache wait");
                    poisoned.into_inner().0
                }
            };
        }
    }

    /// 插入响应并执行过期清理、同 key 替换和 LRU/容量淘汰。
    fn insert(&self, key: String, response: ModelStreamResponse) {
        let size_bytes = retained_response_size(&response);
        if size_bytes > self.config.max_size_bytes {
            // 单条响应超过总容量时无法缓存，但不影响本次请求结果返回。
            return;
        }
        let mut state = self.lock_state();
        remove_expired(&mut state, self.config.ttl);
        if let Some(old) = state.entries.remove(&key) {
            state.size_bytes = state.size_bytes.saturating_sub(old.size_bytes);
        }
        while state.entries.len() >= self.config.max_entries
            || state.size_bytes.saturating_add(size_bytes) > self.config.max_size_bytes
        {
            // 逐个淘汰最久未访问条目，直到同时满足数量和字节上限。
            let Some(lru_key) = state
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_access)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(evicted) = state.entries.remove(&lru_key) {
                state.size_bytes = state.size_bytes.saturating_sub(evicted.size_bytes);
            }
        }
        state.access_clock = state.access_clock.saturating_add(1);
        let last_access = state.access_clock;
        state.size_bytes = state.size_bytes.saturating_add(size_bytes);
        state.entries.insert(
            key,
            CacheEntry {
                response,
                inserted: Instant::now(),
                last_access,
                size_bytes,
            },
        );
    }
}

enum CacheLookup<'a> {
    Hit(ModelStreamResponse),
    Owner(CacheReservation<'a>),
    Bypass,
}

struct CacheReservation<'a> {
    cache: &'a ExactResponseCache,
    key: Option<String>,
}

impl CacheReservation<'_> {
    fn complete(mut self, response: ModelStreamResponse) {
        // 完成 owner 的响应写入，并释放 in_flight 标记以唤醒相同 key 的等待者。
        let Some(key) = self.key.take() else {
            tracing::error!("exact response cache reservation completed without a key");
            self.cache.changed.notify_all();
            return;
        };
        self.cache.insert(key.clone(), response);
        let mut state = self.cache.lock_state();
        state.in_flight.remove(&key);
        drop(state);
        self.cache.changed.notify_all();
    }
}

impl Drop for CacheReservation<'_> {
    fn drop(&mut self) {
        // owner 请求失败、取消或未达到缓存条件时，也必须释放 in_flight，避免永久阻塞等待者。
        let Some(key) = self.key.take() else {
            return;
        };
        let mut state = self.cache.lock_state();
        state.in_flight.remove(&key);
        drop(state);
        self.cache.changed.notify_all();
    }
}

/// 精确响应缓存装饰器。
///
/// 不持久化 prompt，也不会缓存可能产生副作用或具有非确定性结果的请求。
/// 只有完全相同的确定性请求才会复用响应。
pub struct CachedModelProvider<P> {
    inner: P,
    cache: Arc<ExactResponseCache>,
    namespace: String,
}

impl<P> CachedModelProvider<P> {
    pub fn new(inner: P, config: ResponseCacheConfig) -> Self {
        // 每个装饰器实例拥有独立缓存，适合需要隔离命名空间的调用链。
        Self {
            inner,
            cache: Arc::new(ExactResponseCache::new(config)),
            namespace: String::new(),
        }
    }

    pub fn with_shared_cache(inner: P, cache: Arc<ExactResponseCache>) -> Self {
        // 复用调用方提供的缓存，便于多个 provider 共享统计、容量和 single-flight 状态。
        Self {
            inner,
            cache,
            namespace: String::new(),
        }
    }

    pub fn with_global_cache(inner: P, namespace: impl Into<String>) -> Self {
        // 使用全局缓存，并以 namespace 纳入 key，避免不同调用场景互相污染。
        Self {
            inner,
            cache: global_exact_response_cache(),
            namespace: namespace.into(),
        }
    }

    pub fn cache(&self) -> &Arc<ExactResponseCache> {
        &self.cache
    }

    pub fn into_inner(self) -> P {
        self.inner
    }

    pub fn inner(&self) -> &P {
        &self.inner
    }
}

impl<P: ModelProvider> ModelProvider for CachedModelProvider<P> {
    fn stream_message_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut crate::ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        if !is_cache_eligible(&request) {
            self.cache.bypasses.fetch_add(1, Ordering::Relaxed);
            poem_telemetry::runtime_metrics().record_response_cache("bypass");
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
        // 不满足确定性缓存资格时直接旁路，确保工具、副作用和随机生成不会被复用。
        if !is_cache_eligible(&request) {
            self.cache.bypasses.fetch_add(1, Ordering::Relaxed);
            poem_telemetry::runtime_metrics().record_response_cache("bypass");
            return self.inner.stream_message(request);
        }
        let key = response_cache_key(&self.namespace, &request);
        // reserve 同时处理命中、single-flight 所有者和并发等待者的旁路结果。
        match self.cache.reserve(key, &request)? {
            CacheLookup::Hit(mut response) => {
                // 命中响应返回副本，并把原输入 token 记为缓存读取量而非新请求消耗。
                poem_telemetry::runtime_metrics().record_response_cache("hit");
                let cached_input = response.usage.input_tokens;
                response.usage = crate::Usage {
                    cache_read_tokens: cached_input,
                    ..crate::Usage::default()
                };
                Ok(response)
            }
            CacheLookup::Owner(reservation) => {
                // 当前调用成为 single-flight 所有者；只有正常 end_turn 才完成缓存预留。
                poem_telemetry::runtime_metrics().record_response_cache("miss");
                let response = self.inner.stream_message(request)?;
                if response.stop_reason.as_deref() == Some("end_turn") {
                    reservation.complete(response.clone());
                }
                Ok(response)
            }
            CacheLookup::Bypass => {
                poem_telemetry::runtime_metrics().record_response_cache("bypass");
                self.inner.stream_message(request)
            }
        }
    }
}

pub fn is_cache_eligible(request: &ModelRequest) -> bool {
    !request.stream
        && request.temperature == Some(0.0)
        && !request.thinking_config.is_enabled()
        && request.tools.is_empty()
        && request.extra_anthropic_tools.is_empty()
        && request.mcp_tools.is_empty()
        && request.messages.iter().all(|message| {
            message.content.iter().all(|block| {
                !matches!(
                    block,
                    ContentBlock::ToolUse { .. }
                        | ContentBlock::ToolResult { .. }
                        | ContentBlock::ToolResultBlocks { .. }
                )
            })
        })
}

fn response_cache_key(namespace: &str, request: &ModelRequest) -> String {
    let mut hasher = Sha256::new();
    hash_debug(&mut hasher, "version", &2u8);
    hash_debug(&mut hasher, "namespace", &namespace);
    // 模型响应可能包含未完全体现在渲染文本块中的会话私有指令和事实。
    // 保持全局缓存物理共享，同时将每个逻辑会话明确作为缓存隔离边界。
    hash_debug(&mut hasher, "session_id", &request.session_id);
    hash_debug(&mut hasher, "model", &request.model);
    hash_debug(&mut hasher, "provider_hint", &request.provider_hint);
    hash_debug(&mut hasher, "messages", &request.messages);
    hash_debug(&mut hasher, "max_tokens", &request.max_tokens);
    hash_debug(&mut hasher, "temperature", &request.temperature);
    hash_debug(&mut hasher, "effort", &request.effort);
    hash_debug(&mut hasher, "system_prompt", &request.system_prompt);
    hash_debug(&mut hasher, "system_blocks", &request.system_blocks);
    hash_debug(&mut hasher, "tools", &request.tools);
    hash_debug(&mut hasher, "extra_tools", &request.extra_anthropic_tools);
    hash_debug(&mut hasher, "output_format", &request.output_format_json);
    hash_debug(&mut hasher, "query_source", &request.query_source);
    hash_debug(
        &mut hasher,
        "non_interactive",
        &request.is_non_interactive_session,
    );
    hash_debug(
        &mut hasher,
        "append_system",
        &request.has_append_system_prompt,
    );
    hash_debug(&mut hasher, "mcp_tools", &request.mcp_tools);
    hash_debug(&mut hasher, "thinking", &request.thinking_config);
    format!("{:x}", hasher.finalize())
}

pub fn global_exact_response_cache() -> Arc<ExactResponseCache> {
    static CACHE: OnceLock<Arc<ExactResponseCache>> = OnceLock::new();
    Arc::clone(
        CACHE.get_or_init(|| Arc::new(ExactResponseCache::new(ResponseCacheConfig::default()))),
    )
}

fn hash_debug(hasher: &mut Sha256, label: &str, value: &impl Debug) {
    let encoded = format!("{value:?}");
    hasher.update((label.len() as u64).to_le_bytes());
    hasher.update(label.as_bytes());
    hasher.update((encoded.len() as u64).to_le_bytes());
    hasher.update(encoded.as_bytes());
}

fn remove_expired(state: &mut CacheState, ttl: Duration) {
    let now = Instant::now();
    let expired = state
        .entries
        .iter()
        .filter(|(_, entry)| now.duration_since(entry.inserted) >= ttl)
        .map(|(key, _)| key.clone())
        .collect::<Vec<_>>();
    for key in expired {
        if let Some(entry) = state.entries.remove(&key) {
            state.size_bytes = state.size_bytes.saturating_sub(entry.size_bytes);
        }
    }
}

fn retained_response_size(response: &ModelStreamResponse) -> usize {
    std::mem::size_of::<ModelStreamResponse>()
        .saturating_add(format!("{:?}", response.events).len())
        .saturating_add(response.stop_reason.as_ref().map_or(0, String::len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{Message, MessageRole, QueryEvent, SessionId};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};

    struct CountingProvider {
        calls: AtomicUsize,
    }
    impl ModelProvider for CountingProvider {
        fn name(&self) -> &'static str {
            "counting"
        }
        fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ModelStreamResponse {
                events: vec![QueryEvent::Message {
                    message: Message::text(
                        MessageRole::Assistant,
                        format!("answer:{}", request.model),
                    ),
                }],
                usage: crate::Usage {
                    input_tokens: 7,
                    output_tokens: 3,
                    ..Default::default()
                },
                stop_reason: Some("end_turn".to_string()),
            })
        }
    }

    fn request(text: &str) -> ModelRequest {
        ModelRequest::new(
            SessionId::new(format!("session-{text}")).unwrap(),
            "model",
            vec![Message::text(MessageRole::User, text)],
        )
        .unwrap()
        .with_stream(false)
        .with_temperature(0.0)
    }

    #[test]
    fn exact_deterministic_request_is_not_cached_across_sessions() {
        let provider = CachedModelProvider::new(
            CountingProvider {
                calls: AtomicUsize::new(0),
            },
            ResponseCacheConfig::default(),
        );
        let first = provider.stream_message(request("same")).unwrap();
        let mut second_request = request("same");
        second_request.session_id = SessionId::new("other-session").unwrap();
        let second = provider.stream_message(second_request).unwrap();
        assert_eq!(provider.inner.calls.load(Ordering::SeqCst), 2);
        assert_eq!(first.events, second.events);
        assert_eq!(second.usage.input_tokens, 7);
        assert_eq!(second.usage.cache_read_tokens, 0);
    }

    #[test]
    fn tool_capable_and_nondeterministic_requests_bypass_cache() {
        let provider = CachedModelProvider::new(
            CountingProvider {
                calls: AtomicUsize::new(0),
            },
            ResponseCacheConfig::default(),
        );
        let mut nondeterministic = request("same");
        nondeterministic.temperature = Some(0.2);
        provider.stream_message(nondeterministic.clone()).unwrap();
        provider.stream_message(nondeterministic).unwrap();
        assert_eq!(provider.inner.calls.load(Ordering::SeqCst), 2);
        assert_eq!(provider.cache.stats().bypasses, 2);
    }

    #[test]
    fn zero_capacity_is_an_explicit_bypass() {
        let provider = CachedModelProvider::new(
            CountingProvider {
                calls: AtomicUsize::new(0),
            },
            ResponseCacheConfig {
                max_entries: 0,
                ..ResponseCacheConfig::default()
            },
        );
        provider.stream_message(request("same")).unwrap();
        provider.stream_message(request("same")).unwrap();
        assert_eq!(provider.inner.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_identical_requests_are_single_flight() {
        let provider = Arc::new(CachedModelProvider::new(
            CountingProvider {
                calls: AtomicUsize::new(0),
            },
            ResponseCacheConfig::default(),
        ));
        let barrier = Arc::new(Barrier::new(8));
        let threads = (0..8)
            .map(|_| {
                let provider = Arc::clone(&provider);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    provider.stream_message(request("concurrent")).unwrap()
                })
            })
            .collect::<Vec<_>>();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(provider.inner.calls.load(Ordering::SeqCst), 1);
        let stats = provider.cache.stats();
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.hits, 7);
    }

    #[test]
    fn expired_entry_is_recomputed() {
        let provider = CachedModelProvider::new(
            CountingProvider {
                calls: AtomicUsize::new(0),
            },
            ResponseCacheConfig {
                ttl: Duration::from_millis(1),
                ..ResponseCacheConfig::default()
            },
        );
        provider.stream_message(request("expires")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        provider.stream_message(request("expires")).unwrap();
        assert_eq!(provider.inner.calls.load(Ordering::SeqCst), 2);
    }
}
