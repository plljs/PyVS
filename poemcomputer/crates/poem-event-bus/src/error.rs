//! 带唯一错误码的事件总线错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-event-bus 错误码范围：0xP000Q001 - 0xP000QFFF

use thiserror::Error;

/// 带唯一错误码的事件总线错误。
///
/// 错误码：
/// - 0xP000Q001: PublishFailed
/// - 0xP000Q002: SubscriptionNotFound
/// - 0xP000Q003: HandlerError
/// - 0xP000Q004: ChannelError
/// - 0xP000Q005: Serialization
#[derive(Debug, Error)]
pub enum EventBusError {
    /// [0xP000Q001] 事件发布失败。
    #[error("[0xP000Q001] Event publish failed: {0}")]
    PublishFailed(String),

    /// [0xP000Q002] 订阅不存在。
    #[error("[0xP000Q002] Subscription not found: {0}")]
    SubscriptionNotFound(String),

    /// [0xP000Q003] 处理器错误。
    #[error("[0xP000Q003] Handler error: {0}")]
    HandlerError(String),

    /// [0xP000Q004] 通道错误。
    #[error("[0xP000Q004] Channel error: {0}")]
    ChannelError(String),

    /// [0xP000Q005] 序列化错误。
    #[error("[0xP000Q005] Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

pub type EventBusResult<T> = std::result::Result<T, EventBusError>;

impl EventBusError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            EventBusError::PublishFailed(_) => "0xP000Q001",
            EventBusError::SubscriptionNotFound(_) => "0xP000Q002",
            EventBusError::HandlerError(_) => "0xP000Q003",
            EventBusError::ChannelError(_) => "0xP000Q004",
            EventBusError::Serialization(_) => "0xP000Q005",
        }
    }
}
