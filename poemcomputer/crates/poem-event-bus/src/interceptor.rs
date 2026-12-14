//! Event bus interceptor support.
//!
//! 允许在事件到达订阅者前进行拦截。

use crate::primitives::Event;
use std::future::Future;
use std::pin::Pin;

/// 拦截器动作。
pub enum InterceptorAction {
    /// 允许事件通过。
    Allow,
    /// 丢弃事件（不发送给订阅者）。
    Drop,
    /// 修改事件。
    Modify(Event),
}

/// 事件拦截器 trait。
pub trait EventInterceptor: Send + Sync {
    /// 拦截事件。
    fn intercept(&self, event: &Event) -> Pin<Box<dyn Future<Output = InterceptorAction> + Send>>;

    /// 获取拦截器名称。
    fn name(&self) -> &str;
}

/// 拦截器链。
pub struct InterceptorChain {
    interceptors: Vec<Box<dyn EventInterceptor>>,
}

impl InterceptorChain {
    /// 创建新的拦截器链。
    pub fn new() -> Self {
        Self {
            interceptors: Vec::new(),
        }
    }

    /// 添加拦截器。
    pub fn add<I: EventInterceptor + 'static>(&mut self, interceptor: I) {
        self.interceptors.push(Box::new(interceptor));
    }

    /// 让事件经过拦截器链处理。
    pub async fn process(&self, mut event: Event) -> Option<Event> {
        for interceptor in &self.interceptors {
            match interceptor.intercept(&event).await {
                InterceptorAction::Drop => return None,
                InterceptorAction::Modify(modified) => event = modified,
                InterceptorAction::Allow => {}
            }
        }

        Some(event)
    }

    /// 获取拦截器数量。
    pub fn len(&self) -> usize {
        self.interceptors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.interceptors.is_empty()
    }
}

impl Default for InterceptorChain {
    fn default() -> Self {
        Self::new()
    }
}

/// 日志拦截器。
pub struct LoggingInterceptor;

impl EventInterceptor for LoggingInterceptor {
    fn intercept(&self, event: &Event) -> Pin<Box<dyn Future<Output = InterceptorAction> + Send>> {
        let event_type = event.event_type.as_str().to_string();
        let event_id = event.id.as_str().to_string();
        let source = event.metadata.source.clone();

        Box::pin(async move {
            tracing::debug!("Event: {} [{}] from {}", event_type, event_id, source);
            InterceptorAction::Allow
        })
    }

    fn name(&self) -> &str {
        "logging"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_interceptor_chain() {
        let interceptor = LoggingInterceptor;
        let mut chain = InterceptorChain::new();
        chain.add(interceptor);

        let event = Event::new("test", serde_json::json!({}), "test");
        let result = chain.process(event).await;

        assert!(result.is_some());
    }
}
