//! TraceContext 跨边界传播工具。
//!
//! 提供三种传播机制，确保 Trace ID 在全链路（线程、异步任务、HTTP 调用）中贯穿：
//!
//! 1. **Thread-local 当前 Span**：同步代码中获取/设置当前 TraceContext。
//! 2. **Async task-local 传播**：异步任务跨 `.await` 边界传播 TraceContext。
//! 3. **HTTP header 注入/提取**：在出站请求注入 traceparent/tracestate，
//!    在入站请求提取并恢复 Span。
//!
//! ## 使用示例
//!
//! ```rust,ignore
//! use poem_telemetry::propagation;
//! use poem_telemetry::TraceContext;
//!
//! // 在请求入口提取或创建 TraceContext
//! let ctx = TraceContext::from_env().unwrap_or_else(TraceContext::new);
//!
//! // 进入带追踪的作用域
//! propagation::scope(&ctx, || {
//!     // 此作用域内 current() 返回该 ctx
//!     tracing::info!("processing request");
//! });
//!
//! // 异步传播
//! propagation::async_scope(&ctx, async {
//!     do_async_work().await;
//! }).await;
//!
//! // HTTP 注入
//! let mut headers = reqwest::header::HeaderMap::new();
//! propagation::inject_http_headers(&ctx, &mut headers);
//! ```

use crate::trace_context::TraceContext;
use std::cell::RefCell;
use std::future::Future;

// Thread-local 当前 TraceContext 存储。
//
// 同步代码中使用，避免在函数签名中到处传递 `&TraceContext`。
thread_local! {
    static CURRENT_CONTEXT: RefCell<Option<TraceContext>> = RefCell::new(None);
}

// Tokio task-local TraceContext 存储。
//
// 异步任务中跨 `.await` 边界传播。
tokio::task_local! {
    static ASYNC_CONTEXT: Option<TraceContext>;
}

/// 获取当前线程的 TraceContext（同步）。
///
/// 如果当前线程未设置 TraceContext，返回 `None`。
/// 对于异步上下文，请在 `async_scope` 内使用。
pub fn current() -> Option<TraceContext> {
    current_async().or_else(|| CURRENT_CONTEXT.with(|c| c.borrow().clone()))
}

/// 尝试从异步上下文获取 TraceContext。
///
/// 仅在 `async_scope` 内有效。
pub fn current_async() -> Option<TraceContext> {
    ASYNC_CONTEXT
        .try_with(|ctx| ctx.as_ref().map(|c| (*c).clone()))
        .ok()
        .flatten()
}

/// 在同步闭包作用域内设置 TraceContext。
///
/// `ctx` 是要设置的 TraceContext；`f` 是在该作用域内执行的闭包。
/// 闭包返回后恢复原有 TraceContext。
///
/// # 示例
///
/// ```rust
/// use poem_telemetry::{TraceContext, propagation};
///
/// let ctx = TraceContext::new();
/// propagation::scope(&ctx, || {
///     assert!(propagation::current().is_some());
/// });
/// ```
pub fn scope<F, R>(ctx: &TraceContext, f: F) -> R
where
    F: FnOnce() -> R,
{
    let previous = CURRENT_CONTEXT.with(|c| c.borrow_mut().replace(ctx.clone()));
    let result = f();
    CURRENT_CONTEXT.with(|c| {
        *c.borrow_mut() = previous;
    });
    result
}

/// 在异步作用域内传播 TraceContext。
///
/// `ctx` 是要传播的 TraceContext；`f` 是异步 future。
/// 在 `f` 执行期间（包括所有 `.await` 点），`current()` 返回该 ctx。
///
/// # 示例
///
/// ```rust,ignore
/// use poem_telemetry::{TraceContext, propagation};
///
/// let ctx = TraceContext::new();
/// propagation::async_scope(&ctx, async {
///     do_work().await;
/// }).await;
/// ```
pub async fn async_scope<F, R>(ctx: &TraceContext, f: F) -> R
where
    F: Future<Output = R>,
{
    ASYNC_CONTEXT.scope(Some(ctx.clone()), f).await
}

/// 获取当前 TraceContext，若不存在则创建新的并设置。
///
/// 用于"懒初始化"场景：首次调用创建根 Span，后续调用复用。
pub fn current_or_new() -> TraceContext {
    if let Some(ctx) = current() {
        return ctx;
    }

    let ctx = TraceContext::new();
    set_thread_local(&ctx);
    ctx
}

/// 设置当前线程的 TraceContext（thread-local）。
///
/// 通常使用 `scope()` 更安全（自动恢复），
/// 此函数用于需要长期设置的场景。
pub fn set_thread_local(ctx: &TraceContext) {
    CURRENT_CONTEXT.with(|c| {
        *c.borrow_mut() = Some(ctx.clone());
    });
}

/// 清除当前线程的 TraceContext。
pub fn clear_thread_local() {
    CURRENT_CONTEXT.with(|c| {
        *c.borrow_mut() = None;
    });
}

/// HTTP header 名称：traceparent。
pub const TRACEPARENT_HEADER: &str = "traceparent";

/// HTTP header 名称：tracestate。
pub const TRACESTATE_HEADER: &str = "tracestate";

/// 注入 TraceContext 到 HTTP headers。
///
/// 将 traceparent 和 tracestate 写入 headers，供出站请求携带。
///
/// # 参数
///
/// * `ctx` - 要注入的 TraceContext
/// * `headers` - 目标 header map（需实现 HeadersMut trait）
///
/// # 示例
///
/// ```rust,ignore
/// use poem_telemetry::{TraceContext, propagation};
/// use reqwest::header::HeaderMap;
///
/// let ctx = TraceContext::new();
/// let mut headers = HeaderMap::new();
/// propagation::inject_http_headers(&ctx, &mut headers);
/// assert!(headers.contains_key("traceparent"));
/// ```
pub fn inject_http_headers<H>(ctx: &TraceContext, headers: &mut H)
where
    H: HeadersMut,
{
    let traceparent = ctx.to_traceparent();
    if let Ok(name) = H::name(TRACEPARENT_HEADER) {
        if let Ok(val) = H::value(traceparent.as_bytes()) {
            headers.insert(name, val);
        }
    }

    let tracestate = ctx.to_tracestate();
    if !tracestate.is_empty() {
        if let Ok(name) = H::name(TRACESTATE_HEADER) {
            if let Ok(val) = H::value(tracestate.as_bytes()) {
                headers.insert(name, val);
            }
        }
    }
}

/// 从 HTTP headers 提取 TraceContext。
///
/// 用于入站请求恢复 TraceContext。
///
/// # 参数
///
/// * `headers` - 源 header map（需实现 HeadersRef trait）
///
/// # 返回
///
/// 如果存在有效的 traceparent header，返回 Some(TraceContext)。
///
/// # 示例
///
/// ```rust,ignore
/// use poem_telemetry::propagation;
/// use reqwest::header::HeaderMap;
///
/// let headers: HeaderMap = /* ... */;
/// if let Some(ctx) = propagation::extract_http_headers(&headers) {
///     propagation::set_thread_local(&ctx);
/// }
/// ```
pub fn extract_http_headers<H>(headers: &H) -> Option<TraceContext>
where
    H: HeadersRef,
{
    let traceparent = headers.get_str(TRACEPARENT_HEADER)?;
    let ctx = TraceContext::from_traceparent(traceparent)?;

    // 尝试提取 tracestate
    if let Some(state_str) = headers.get_str(TRACESTATE_HEADER) {
        let mut ctx_with_state = ctx;
        for entry in parse_tracestate_entries(state_str).into_iter().rev() {
            ctx_with_state.add_trace_state(entry.0, entry.1);
        }
        return Some(ctx_with_state);
    }

    Some(ctx)
}

/// 解析 tracestate 字符串为条目列表。
fn parse_tracestate_entries(state: &str) -> Vec<(String, String)> {
    state
        .split(',')
        .filter_map(|entry| {
            let parts: Vec<&str> = entry.splitn(2, '=').collect();
            if parts.len() == 2 {
                Some((parts[0].to_string(), parts[1].to_string()))
            } else {
                None
            }
        })
        .collect()
}

/// HTTP headers 可变访问 trait。
///
/// 抽象不同 HTTP 库的 header map 操作（reqwest、http、hyper 等）。
pub trait HeadersMut {
    /// 获取 header name。
    fn name(s: &str) -> Result<Self::Name, HeaderError>
    where
        Self: Sized;

    /// 从字节创建 header value。
    fn value(bytes: &[u8]) -> Result<Self::Value, HeaderError>
    where
        Self: Sized;

    /// 插入 header。
    fn insert(&mut self, name: Self::Name, value: Self::Value);

    /// Name 类型。
    type Name;
    /// Value 类型。
    type Value;
}

/// HTTP headers 只读访问 trait。
pub trait HeadersRef {
    /// 获取 header 字符串值。
    fn get_str(&self, name: &str) -> Option<&str>;
}

/// Header 操作错误。
///
/// 错误码占用 poem-telemetry propagation 子范围 0xP0013001–0xP0013002；
/// `error_code()` 返回稳定字符串。
#[derive(Debug, thiserror::Error)]
pub enum HeaderError {
    /// 无效的 header name。
    #[error("[0xP0013001] invalid header name: {0}")]
    InvalidName(String),

    /// 无效的 header value。
    #[error("[0xP0013002] invalid header value")]
    InvalidValue,
}

impl HeaderError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidName(_) => "0xP0013001",
            Self::InvalidValue => "0xP0013002",
        }
    }
}

/// 为 reqwest::header::HeaderMap 实现 HeadersMut。
#[cfg(feature = "reqwest_headers")]
impl HeadersMut for reqwest::header::HeaderMap {
    type Name = reqwest::header::HeaderName;
    type Value = reqwest::header::HeaderValue;

    fn name(s: &str) -> Result<Self::Name, HeaderError> {
        reqwest::header::HeaderName::from_bytes(s.as_bytes())
            .map_err(|_| HeaderError::InvalidName(s.to_string()))
    }

    fn value(bytes: &[u8]) -> Result<Self::Value, HeaderError> {
        reqwest::header::HeaderValue::from_bytes(bytes).map_err(|_| HeaderError::InvalidValue)
    }

    fn insert(&mut self, name: Self::Name, value: Self::Value) {
        self.insert(name, value);
    }
}

/// 为 reqwest::header::HeaderMap 实现 HeadersRef。
#[cfg(feature = "reqwest_headers")]
impl HeadersRef for reqwest::header::HeaderMap {
    fn get_str(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(|v| v.to_str().ok())
    }
}

/// 简单的 String-to-String header map 实现（用于测试或自定义场景）。
#[derive(Debug, Clone, Default)]
pub struct StringHeaders {
    /// 内部存储。
    pub headers: std::collections::HashMap<String, String>,
}

impl StringHeaders {
    /// 创建空的 headers。
    pub fn new() -> Self {
        Self::default()
    }
}

impl HeadersMut for StringHeaders {
    type Name = String;
    type Value = String;

    fn name(s: &str) -> Result<Self::Name, HeaderError> {
        Ok(s.to_string())
    }

    fn value(bytes: &[u8]) -> Result<Self::Value, HeaderError> {
        String::from_utf8(bytes.to_vec()).map_err(|_| HeaderError::InvalidValue)
    }

    fn insert(&mut self, name: Self::Name, value: Self::Value) {
        self.headers.insert(name, value);
    }
}

impl HeadersRef for StringHeaders {
    fn get_str(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|s| s.as_str())
    }
}

/// 在当前追踪作用域内执行 future，自动传播 TraceContext。
///
/// 如果当前已有 TraceContext，则复用；否则创建新的。
pub async fn traced<F, R>(f: F) -> R
where
    F: Future<Output = R>,
{
    let ctx = current().unwrap_or_else(TraceContext::new);
    async_scope(&ctx, f).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scope_sets_and_restores() {
        // 初始为空
        clear_thread_local();
        assert!(current().is_none());

        let ctx = TraceContext::new();
        let trace_id = ctx.trace_id.clone();

        scope(&ctx, || {
            assert_eq!(current().unwrap().trace_id, trace_id);
        });

        // 退出 scope 后恢复
        assert!(current().is_none());
    }

    #[test]
    fn test_nested_scope() {
        let outer = TraceContext::new();
        let outer_id = outer.trace_id.clone();

        scope(&outer, || {
            assert_eq!(current().unwrap().trace_id, outer_id);

            let inner = outer.child_span();
            let inner_id = inner.trace_id.clone();
            // child span 共享 trace_id
            assert_eq!(inner_id, outer_id);

            scope(&inner, || {
                assert_eq!(current().unwrap().trace_id, inner_id);
            });

            // 恢复到 outer
            assert_eq!(current().unwrap().trace_id, outer_id);
        });
    }

    #[test]
    fn test_current_or_new_creates_once() {
        clear_thread_local();
        let ctx1 = current_or_new();
        let ctx2 = current_or_new();
        assert_eq!(ctx1.trace_id, ctx2.trace_id);
        clear_thread_local();
    }

    #[test]
    fn test_inject_and_extract_string_headers() {
        let ctx = TraceContext::new();
        let mut headers = StringHeaders::new();

        inject_http_headers(&ctx, &mut headers);
        assert!(headers.get_str(TRACEPARENT_HEADER).is_some());

        let extracted = extract_http_headers(&headers).unwrap();
        assert_eq!(extracted.trace_id, ctx.trace_id);
        assert_eq!(extracted.parent_span_id, ctx.parent_span_id);
    }

    #[test]
    fn test_extract_missing_headers_returns_none() {
        let headers = StringHeaders::new();
        assert!(extract_http_headers(&headers).is_none());
    }

    #[test]
    fn test_extract_with_tracestate() {
        let mut headers = StringHeaders::new();
        // W3C 示例 traceparent
        headers.headers.insert(
            "traceparent".to_string(),
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_string(),
        );
        headers.headers.insert(
            "tracestate".to_string(),
            "vendor=value1,key2=value2".to_string(),
        );

        let ctx = extract_http_headers(&headers).unwrap();
        assert_eq!(ctx.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(ctx.trace_state.len(), 2);
        assert_eq!(ctx.trace_state[0].0, "vendor");
    }

    #[test]
    fn test_set_and_clear_thread_local() {
        clear_thread_local();
        assert!(current().is_none());

        let ctx = TraceContext::new();
        set_thread_local(&ctx);
        assert!(current().is_some());

        clear_thread_local();
        assert!(current().is_none());
    }

    #[tokio::test]
    async fn test_async_scope_propagates_across_await() {
        let ctx = TraceContext::new();
        let trace_id = ctx.trace_id.clone();

        async_scope(&ctx, async {
            // 模拟异步操作
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            // await 后仍能获取
            assert_eq!(current().unwrap().trace_id, trace_id);
        })
        .await;
    }

    #[tokio::test]
    async fn test_traced_helper_creates_context() {
        // 清除任何现有 context
        clear_thread_local();

        let result = traced(async {
            assert!(current().is_some());
            current().unwrap().trace_id
        })
        .await;

        assert!(!result.is_empty());
        assert_eq!(result.len(), 32);
    }

    #[tokio::test]
    async fn test_async_scope_does_not_leak() {
        let ctx = TraceContext::new();

        async_scope(&ctx, async {
            assert!(current().is_some());
        })
        .await;

        // scope 退出后，task-local 不再可见
        // 注意：thread-local 仍然为空
        assert!(current().is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_async_scopes_keep_trace_ids_isolated_under_pressure() {
        const TASKS: usize = 512;
        const YIELDS: usize = 32;
        clear_thread_local();
        let mut handles = Vec::with_capacity(TASKS);
        for index in 0..TASKS {
            let context = TraceContext::new();
            let expected_trace = context.trace_id.clone();
            handles.push(tokio::spawn(async move {
                async_scope(&context, async move {
                    for iteration in 0..YIELDS {
                        tokio::task::yield_now().await;
                        let observed = current().expect("task-local trace context");
                        assert_eq!(observed.trace_id, expected_trace);
                        let child = observed.child_span();
                        assert_eq!(child.trace_id, expected_trace);
                        assert_ne!(child.parent_span_id, observed.parent_span_id);
                        if (index + iteration) % 7 == 0 {
                            tokio::time::sleep(std::time::Duration::from_micros(50)).await;
                        }
                    }
                    expected_trace
                })
                .await
            }));
        }
        let mut traces = std::collections::BTreeSet::new();
        for handle in handles {
            traces.insert(handle.await.unwrap());
        }
        assert_eq!(traces.len(), TASKS);
        assert!(current().is_none());
    }
}
