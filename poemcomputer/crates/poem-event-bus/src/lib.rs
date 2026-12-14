//! PoemAI 事件总线。
//!
//! 此 crate 提供以下事件总线能力：
//! - 发布-订阅模式
//! - 异步事件处理
//! - 事件过滤
//! - 拦截器支持
//! - 事件持久化

pub mod bus;
pub mod error;
pub mod interceptor;
pub mod primitives;

pub use bus::{EventBus, EventBusConfig, EventHandler, FnEventHandler};
pub use error::{EventBusError, EventBusResult};
pub use interceptor::{EventInterceptor, InterceptorAction, InterceptorChain};
pub use primitives::{
    Event, EventId, EventMetadata, EventPriority, EventType, SubscriptionFilter, SubscriptionId,
};
