//! Event bus implementation.

use crate::error::EventBusResult;
use crate::primitives::*;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, broadcast, mpsc};

/// 丢弃事件警告的最小间隔。
const DROP_WARN_INTERVAL: Duration = Duration::from_secs(10);

/// 事件处理器 trait。
#[async_trait]
pub trait EventHandler: Send + Sync {
    /// 处理事件。
    async fn handle(&self, event: Event) -> EventBusResult<()>;

    /// 获取处理器名称。
    fn name(&self) -> &str;
}

/// 基于函数的事件处理器。
pub struct FnEventHandler<F>
where
    F: Fn(Event) -> EventBusResult<()> + Send + Sync,
{
    name: String,
    func: F,
}

impl<F> FnEventHandler<F>
where
    F: Fn(Event) -> EventBusResult<()> + Send + Sync,
{
    pub fn new(name: impl Into<String>, func: F) -> Self {
        Self {
            name: name.into(),
            func,
        }
    }
}

#[async_trait]
impl<F> EventHandler for FnEventHandler<F>
where
    F: Fn(Event) -> EventBusResult<()> + Send + Sync,
{
    async fn handle(&self, event: Event) -> EventBusResult<()> {
        (self.func)(event)
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// 订阅条目。
struct Subscription {
    filter: SubscriptionFilter,
    sender: mpsc::Sender<Event>,
}

/// 事件总线配置。
#[derive(Debug, Clone)]
pub struct EventBusConfig {
    /// 广播通道容量。
    pub broadcast_capacity: usize,
    /// 每个订阅的通道容量。
    pub subscription_capacity: usize,
    /// 启用事件持久化。
    pub persist_events: bool,
    /// 最大持久化事件数。
    pub max_persisted: usize,
}

impl Default for EventBusConfig {
    fn default() -> Self {
        Self {
            broadcast_capacity: 1024,
            subscription_capacity: 256,
            persist_events: false,
            max_persisted: 10000,
        }
    }
}

/// 事件总线实现。
pub struct EventBus {
    /// 配置。
    config: EventBusConfig,
    /// 广播发送器。
    broadcast_tx: broadcast::Sender<Event>,
    /// 订阅列表。
    subscriptions: Arc<RwLock<HashMap<SubscriptionId, Subscription>>>,
    /// 事件历史（可选）。
    history: Arc<RwLock<Vec<Event>>>,
    /// 因订阅通道已满或已关闭而未能投递的事件数。
    dropped: Arc<AtomicU64>,
    /// 上一次丢弃警告的时间，用于限流。
    last_drop_warn: Arc<StdMutex<Option<Instant>>>,
}

impl EventBus {
    /// 创建新的事件总线。
    pub fn new(config: EventBusConfig) -> Self {
        let (broadcast_tx, _) = broadcast::channel(config.broadcast_capacity);

        Self {
            config,
            broadcast_tx,
            subscriptions: Arc::new(RwLock::new(HashMap::new())),
            history: Arc::new(RwLock::new(Vec::new())),
            dropped: Arc::new(AtomicU64::new(0)),
            last_drop_warn: Arc::new(StdMutex::new(None)),
        }
    }

    /// 返回自创建以来因订阅者通道已满或已关闭而丢弃的事件总数。
    pub fn dropped_events(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// 记录一次丢弃，并至多每 `DROP_WARN_INTERVAL` 输出一次警告。
    fn record_drop(&self, subscription: &SubscriptionId, reason: &str) {
        let total = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
        let mut last = match self.last_drop_warn.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let now = Instant::now();
        let should_warn = last.is_none_or(|prev| now.duration_since(prev) >= DROP_WARN_INTERVAL);
        if should_warn {
            *last = Some(now);
            tracing::warn!(
                subscription = subscription.as_str(),
                reason,
                dropped_total = total,
                "event dropped for subscriber"
            );
        }
    }

    /// 使用默认配置创建。
    pub fn default_config() -> Self {
        Self::new(EventBusConfig::default())
    }

    /// 发布事件。
    pub async fn publish(&self, event: Event) -> EventBusResult<()> {
        tracing::debug!("Publishing event: {}", event.event_type.as_str());

        // Persist if enabled
        if self.config.persist_events {
            let mut history = self.history.write().await;
            history.push(event.clone());
            if history.len() > self.config.max_persisted {
                history.remove(0);
            }
        }

        // 发送到广播通道
        let _ = self.broadcast_tx.send(event.clone());

        // 发送到过滤的订阅
        let subscriptions = self.subscriptions.read().await;
        for (id, sub) in subscriptions.iter() {
            if sub.filter.matches(&event)
                && let Err(error) = sub.sender.try_send(event.clone())
            {
                let reason = match error {
                    mpsc::error::TrySendError::Full(_) => "subscriber channel full",
                    mpsc::error::TrySendError::Closed(_) => "subscriber channel closed",
                };
                self.record_drop(id, reason);
            }
        }

        Ok(())
    }

    /// 订阅事件。
    pub async fn subscribe(
        &self,
        filter: SubscriptionFilter,
    ) -> EventBusResult<(SubscriptionId, mpsc::Receiver<Event>)> {
        let id = SubscriptionId::new();
        let (tx, rx) = mpsc::channel(self.config.subscription_capacity);

        let subscription = Subscription { filter, sender: tx };

        let mut subscriptions = self.subscriptions.write().await;
        subscriptions.insert(id.clone(), subscription);

        tracing::debug!("Created subscription: {}", id.as_str());

        Ok((id, rx))
    }

    /// 取消订阅。
    pub async fn unsubscribe(&self, id: &SubscriptionId) -> EventBusResult<bool> {
        let mut subscriptions = self.subscriptions.write().await;
        let removed = subscriptions.remove(id).is_some();

        if removed {
            tracing::debug!("Removed subscription: {}", id.as_str());
        }

        Ok(removed)
    }

    /// 获取事件历史。
    pub async fn history(&self) -> Vec<Event> {
        self.history.read().await.clone()
    }

    /// 清除事件历史。
    pub async fn clear_history(&self) {
        self.history.write().await.clear();
    }

    /// 获取活跃订阅数。
    pub async fn subscription_count(&self) -> usize {
        self.subscriptions.read().await.len()
    }

    /// 使用处理器订阅。
    pub async fn subscribe_with_handler<H: EventHandler + 'static>(
        &self,
        filter: SubscriptionFilter,
        handler: H,
    ) -> EventBusResult<SubscriptionId> {
        let (id, mut rx) = self.subscribe(filter).await?;

        let handler = Arc::new(handler);
        let _bus = Arc::new(self.clone());

        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                if let Err(e) = handler.handle(event).await {
                    tracing::error!("Handler {} error: {}", handler.name(), e);
                }
            }
        });

        Ok(id)
    }
}

impl Clone for EventBus {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            broadcast_tx: self.broadcast_tx.clone(),
            subscriptions: self.subscriptions.clone(),
            history: self.history.clone(),
            dropped: self.dropped.clone(),
            last_drop_warn: self.last_drop_warn.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_publish_subscribe() {
        let bus = EventBus::default_config();

        let filter = SubscriptionFilter::for_event("test");
        let (_, mut rx) = bus.subscribe(filter).await.unwrap();

        let event = Event::new("test", serde_json::json!({"data": 42}), "test");
        bus.publish(event.clone()).await.unwrap();

        let received = rx.recv().await.unwrap();
        assert_eq!(received.id, event.id);
    }

    #[tokio::test]
    async fn test_filter() {
        let bus = EventBus::default_config();

        let filter = SubscriptionFilter::for_event("foo");
        let (_, mut rx) = bus.subscribe(filter).await.unwrap();

        let event = Event::new("bar", serde_json::json!({}), "test");
        bus.publish(event).await.unwrap();

        // 不应接收，因为过滤器不匹配
        let result = tokio::time::timeout(tokio::time::Duration::from_millis(100), rx.recv()).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn full_subscriber_channel_increments_dropped_counter() {
        let bus = EventBus::new(EventBusConfig {
            subscription_capacity: 1,
            ..EventBusConfig::default()
        });
        assert_eq!(bus.dropped_events(), 0);
        // Hold the receiver without draining so the 1-slot channel fills up.
        let (_, _rx) = bus.subscribe(SubscriptionFilter::all()).await.unwrap();

        bus.publish(Event::new("a", serde_json::json!({}), "test"))
            .await
            .unwrap();
        assert_eq!(bus.dropped_events(), 0);
        bus.publish(Event::new("b", serde_json::json!({}), "test"))
            .await
            .unwrap();
        bus.publish(Event::new("c", serde_json::json!({}), "test"))
            .await
            .unwrap();
        assert_eq!(bus.dropped_events(), 2);
        // Clones share the same counter.
        assert_eq!(bus.clone().dropped_events(), 2);
    }

    #[tokio::test]
    async fn test_subscription_count() {
        let bus = EventBus::default_config();

        assert_eq!(bus.subscription_count().await, 0);

        let filter = SubscriptionFilter::all();
        let (id, _) = bus.subscribe(filter).await.unwrap();

        assert_eq!(bus.subscription_count().await, 1);

        bus.unsubscribe(&id).await.unwrap();
        assert_eq!(bus.subscription_count().await, 0);
    }
}
