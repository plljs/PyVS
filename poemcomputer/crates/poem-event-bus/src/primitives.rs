//! 事件总线基础类型。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// 事件 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EventId(pub String);

impl EventId {
    pub fn new() -> Self {
        Self(Uuid::now_v7().to_string())
    }

    pub fn from_string(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for EventId {
    fn default() -> Self {
        Self::new()
    }
}

/// 事件类型。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EventType(pub String);

impl EventType {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for EventType {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl From<String> for EventType {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

/// 事件优先级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventPriority {
    Low,
    Normal,
    High,
    Critical,
}

impl Default for EventPriority {
    fn default() -> Self {
        Self::Normal
    }
}

/// 事件元数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMetadata {
    /// 事件来源。
    pub source: String,
    /// 事件创建时间戳。
    pub created_at: i64,
    /// 用于追踪的关联 ID。
    pub correlation_id: Option<String>,
    /// 自定义元数据。
    pub custom: HashMap<String, String>,
}

impl EventMetadata {
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            created_at: chrono::Utc::now().timestamp_millis(),
            correlation_id: None,
            custom: HashMap::new(),
        }
    }

    pub fn with_correlation_id(mut self, id: impl Into<String>) -> Self {
        self.correlation_id = Some(id.into());
        self
    }

    pub fn with_custom(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.custom.insert(key.into(), value.into());
        self
    }
}

/// 包装所有事件数据的事件信封。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    /// 唯一事件 ID。
    pub id: EventId,
    /// 事件类型。
    pub event_type: EventType,
    /// 事件负载。
    pub payload: serde_json::Value,
    /// 事件元数据。
    pub metadata: EventMetadata,
    /// 事件优先级。
    pub priority: EventPriority,
}

impl Event {
    pub fn new(
        event_type: impl Into<EventType>,
        payload: serde_json::Value,
        source: impl Into<String>,
    ) -> Self {
        Self {
            id: EventId::new(),
            event_type: event_type.into(),
            payload,
            metadata: EventMetadata::new(source),
            priority: EventPriority::Normal,
        }
    }

    pub fn with_priority(mut self, priority: EventPriority) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_correlation_id(mut self, id: impl Into<String>) -> Self {
        self.metadata = self.metadata.with_correlation_id(id);
        self
    }
}

/// 事件订阅 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SubscriptionId(pub String);

impl SubscriptionId {
    pub fn new() -> Self {
        Self(Uuid::now_v7().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for SubscriptionId {
    fn default() -> Self {
        Self::new()
    }
}

/// 订阅过滤器。
#[derive(Debug, Clone)]
pub struct SubscriptionFilter {
    /// 要过滤的事件类型。
    pub event_types: Vec<EventType>,
    /// 来源过滤器。
    pub source: Option<String>,
    /// 最低优先级。
    pub min_priority: EventPriority,
}

impl SubscriptionFilter {
    pub fn all() -> Self {
        Self {
            event_types: Vec::new(),
            source: None,
            min_priority: EventPriority::Low,
        }
    }

    pub fn for_event(event_type: impl Into<EventType>) -> Self {
        Self {
            event_types: vec![event_type.into()],
            source: None,
            min_priority: EventPriority::Low,
        }
    }

    pub fn with_min_priority(mut self, priority: EventPriority) -> Self {
        self.min_priority = priority;
        self
    }

    pub fn from_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn matches(&self, event: &Event) -> bool {
        // 检查事件类型
        if !self.event_types.is_empty() && !self.event_types.contains(&event.event_type) {
            return false;
        }

        // 检查来源
        if let Some(ref source) = self.source {
            if &event.metadata.source != source {
                return false;
            }
        }

        // 检查优先级
        let priority_level = |p: &EventPriority| -> u8 {
            match p {
                EventPriority::Low => 0,
                EventPriority::Normal => 1,
                EventPriority::High => 2,
                EventPriority::Critical => 3,
            }
        };
        if priority_level(&event.priority) < priority_level(&self.min_priority) {
            return false;
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_event_creation() {
        let event = Event::new(
            "user.login",
            serde_json::json!({"user_id": "123"}),
            "auth-service",
        );

        assert_eq!(event.event_type.as_str(), "user.login");
        assert_eq!(event.metadata.source, "auth-service");
    }

    #[test]
    fn test_filter_matching() {
        let filter = SubscriptionFilter::for_event("user.login");

        let event = Event::new("user.login", serde_json::json!({}), "test");
        assert!(filter.matches(&event));

        let other = Event::new("user.logout", serde_json::json!({}), "test");
        assert!(!filter.matches(&other));
    }
}
