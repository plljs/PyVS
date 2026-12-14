//! 分析服务。
//!
//! 本模块对齐 TS `services/analytics/`，提供事件日志、元数据和配置。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ─── Analytics Event Types ───────────────────────────────────────────────────

/// 分析事件类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnalyticsEventType {
    /// 工具使用。
    ToolUse,
    /// API 调用。
    ApiCall,
    /// 会话开始。
    SessionStart,
    /// 会话结束。
    SessionEnd,
    /// 错误发生。
    Error,
    /// 用户交互。
    UserInteraction,
    /// 权限决策。
    PermissionDecision,
    /// 重试事件。
    Retry,
    /// 压缩事件。
    Compaction,
    /// 自定义事件。
    Custom(String),
}

// ─── Analytics Event ─────────────────────────────────────────────────────────

/// 分析事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsEvent {
    /// 事件类型。
    pub event_type: AnalyticsEventType,
    /// 事件名称。
    pub name: String,
    /// 事件属性。
    pub properties: HashMap<String, String>,
    /// 数值指标。
    pub metrics: HashMap<String, f64>,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// 会话 ID。
    pub session_id: Option<String>,
    /// 用户 ID。
    pub user_id: Option<String>,
    /// 请求 ID。
    pub request_id: Option<String>,
}

impl AnalyticsEvent {
    /// 创建新的分析事件。
    pub fn new(event_type: AnalyticsEventType, name: impl Into<String>) -> Self {
        Self {
            event_type,
            name: name.into(),
            properties: HashMap::new(),
            metrics: HashMap::new(),
            timestamp: chrono::Utc::now(),
            session_id: None,
            user_id: None,
            request_id: None,
        }
    }

    /// 添加属性。
    pub fn with_property(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.properties.insert(key.into(), value.into());
        self
    }

    /// 添加数值指标。
    pub fn with_metric(mut self, key: impl Into<String>, value: f64) -> Self {
        self.metrics.insert(key.into(), value);
        self
    }

    /// 设置会话 ID。
    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// 设置请求 ID。
    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }
}

// ─── Analytics Config ────────────────────────────────────────────────────────

/// 分析配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsConfig {
    /// 是否启用分析。
    pub enabled: bool,
    /// 是否启用第一方事件日志。
    pub first_party_logging: bool,
    /// 采样率 (0.0 - 1.0)。
    pub sample_rate: f64,
    /// 最大缓冲区大小。
    pub max_buffer_size: usize,
    /// 自动刷新间隔（秒）。
    pub auto_flush_interval_secs: Option<u64>,
}

impl Default for AnalyticsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            first_party_logging: true,
            sample_rate: 1.0,
            max_buffer_size: 1000,
            auto_flush_interval_secs: Some(60),
        }
    }
}

// ─── Analytics Sink ──────────────────────────────────────────────────────────

/// 分析接收器类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AnalyticsSinkType {
    /// 控制台输出。
    Console,
    /// 文件输出。
    File(String),
    /// HTTP 端点。
    Http(String),
    /// 内存缓冲。
    Memory,
}

// ─── Analytics Metadata ──────────────────────────────────────────────────────

/// 分析元数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsMetadata {
    /// 应用版本。
    pub app_version: String,
    /// 平台。
    pub platform: String,
    /// 架构。
    pub arch: String,
    /// 用户代理。
    pub user_agent: Option<String>,
}

impl Default for AnalyticsMetadata {
    fn default() -> Self {
        Self {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            platform: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            user_agent: None,
        }
    }
}

// ─── Analytics Service ───────────────────────────────────────────────────────

/// 分析服务。
#[derive(Debug)]
pub struct AnalyticsService {
    /// 配置。
    config: AnalyticsConfig,
    /// 事件缓冲区。
    events: Vec<AnalyticsEvent>,
    /// 元数据。
    metadata: AnalyticsMetadata,
    /// 事件计数（按类型）。
    event_counts: HashMap<String, u64>,
    /// 总事件数。
    total_events: u64,
}

impl AnalyticsService {
    /// 创建分析服务。
    pub fn new(config: AnalyticsConfig) -> Self {
        Self {
            config,
            events: Vec::new(),
            metadata: AnalyticsMetadata::default(),
            event_counts: HashMap::new(),
            total_events: 0,
        }
    }

    /// 设置元数据。
    pub fn set_metadata(&mut self, metadata: AnalyticsMetadata) {
        self.metadata = metadata;
    }

    /// 记录事件。
    pub fn track(&mut self, event: AnalyticsEvent) {
        if !self.config.enabled {
            return;
        }

        // 采样
        if self.config.sample_rate < 1.0 {
            use rand::Rng;
            let mut rng = rand::thread_rng();
            if rng.r#gen::<f64>() > self.config.sample_rate {
                return;
            }
        }

        // 缓冲区限制
        if self.events.len() >= self.config.max_buffer_size {
            self.events.remove(0);
        }

        let _event_name = event.name.clone();
        let event_type = format!("{:?}", event.event_type);

        self.events.push(event);
        self.total_events += 1;
        *self.event_counts.entry(event_type).or_insert(0) += 1;
    }

    /// 获取所有事件。
    pub fn events(&self) -> &[AnalyticsEvent] {
        &self.events
    }

    /// 清空事件缓冲区。
    pub fn flush(&mut self) -> Vec<AnalyticsEvent> {
        std::mem::take(&mut self.events)
    }

    /// 获取事件计数。
    pub fn event_count(&self, event_type: &str) -> u64 {
        self.event_counts.get(event_type).copied().unwrap_or(0)
    }

    /// 获取总事件数。
    pub fn total_events(&self) -> u64 {
        self.total_events
    }

    /// 获取元数据。
    pub fn metadata(&self) -> &AnalyticsMetadata {
        &self.metadata
    }

    /// 获取配置。
    pub fn config(&self) -> &AnalyticsConfig {
        &self.config
    }

    /// 是否应该记录。
    pub fn should_log(&self) -> bool {
        self.config.enabled && self.config.first_party_logging
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytics_event_creation() {
        let event = AnalyticsEvent::new(AnalyticsEventType::ToolUse, "test_tool")
            .with_property("key", "value")
            .with_metric("duration_ms", 150.0)
            .with_session_id("session-1");
        assert_eq!(event.name, "test_tool");
        assert_eq!(event.properties.get("key").unwrap(), "value");
        assert_eq!(*event.metrics.get("duration_ms").unwrap(), 150.0);
        assert_eq!(event.session_id.unwrap(), "session-1");
    }

    #[test]
    fn analytics_service_tracks_events() {
        let config = AnalyticsConfig::default();
        let mut service = AnalyticsService::new(config);
        service.track(AnalyticsEvent::new(AnalyticsEventType::ToolUse, "test"));
        assert_eq!(service.events().len(), 1);
        assert_eq!(service.total_events(), 1);
    }

    #[test]
    fn analytics_service_flush() {
        let config = AnalyticsConfig::default();
        let mut service = AnalyticsService::new(config);
        service.track(AnalyticsEvent::new(AnalyticsEventType::ToolUse, "test1"));
        service.track(AnalyticsEvent::new(AnalyticsEventType::ApiCall, "test2"));
        let events = service.flush();
        assert_eq!(events.len(), 2);
        assert!(service.events().is_empty());
    }

    #[test]
    fn analytics_event_count_by_type() {
        let config = AnalyticsConfig::default();
        let mut service = AnalyticsService::new(config);
        service.track(AnalyticsEvent::new(AnalyticsEventType::ToolUse, "test1"));
        service.track(AnalyticsEvent::new(AnalyticsEventType::ToolUse, "test2"));
        service.track(AnalyticsEvent::new(AnalyticsEventType::ApiCall, "test3"));
        assert_eq!(service.event_count("ToolUse"), 2);
        assert_eq!(service.event_count("ApiCall"), 1);
    }

    #[test]
    fn analytics_disabled() {
        let config = AnalyticsConfig {
            enabled: false,
            ..Default::default()
        };
        let mut service = AnalyticsService::new(config);
        service.track(AnalyticsEvent::new(AnalyticsEventType::ToolUse, "test"));
        assert!(service.events().is_empty());
    }

    #[test]
    fn analytics_buffer_limit() {
        let config = AnalyticsConfig {
            max_buffer_size: 3,
            ..Default::default()
        };
        let mut service = AnalyticsService::new(config);
        for i in 0..5 {
            service.track(AnalyticsEvent::new(
                AnalyticsEventType::ToolUse,
                format!("test{}", i),
            ));
        }
        assert_eq!(service.events().len(), 3);
        assert_eq!(service.total_events(), 5);
    }

    #[test]
    fn analytics_metadata() {
        let config = AnalyticsConfig::default();
        let mut service = AnalyticsService::new(config);
        let metadata = AnalyticsMetadata {
            app_version: "1.0.0".to_string(),
            platform: "linux".to_string(),
            arch: "x86_64".to_string(),
            user_agent: Some("test-agent".to_string()),
        };
        service.set_metadata(metadata);
        assert_eq!(service.metadata().app_version, "1.0.0");
    }

    #[test]
    fn analytics_should_log() {
        let config = AnalyticsConfig {
            enabled: true,
            first_party_logging: true,
            ..Default::default()
        };
        let service = AnalyticsService::new(config);
        assert!(service.should_log());
    }
}
