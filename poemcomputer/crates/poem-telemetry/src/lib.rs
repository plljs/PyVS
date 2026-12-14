//! PoemAI 诊断与遥测基础库。
//!
//! 本 crate 覆盖 tracing 初始化、日志收集、诊断输出、事件缓冲和指标统计。
//! 所有遥测数据在本地处理，不自动上报网络。敏感信息在进入日志前必须脱敏。
//!
//! ## 模块概述
//!
//! - [`init`] - 遥测初始化
//! - [`metrics`] - 指标统计
//! - [`diagnostic`] - 诊断输出
//! - [`propagation`] - TraceContext 跨边界传播（线程/异步/HTTP）
//!
//! ## 关键特性
//!
//! - **RAII Timer**: 自动记录耗时的计时器，离开作用域时自动提交
//! - **TraceContext**: W3C TraceContext 传播，支持跨进程追踪
//! - **Propagation**: thread-local + async task-local + HTTP header 全链路传播
//! - **Histogram**: 直方图指标，支持预定义边界

pub mod diagnostic;
pub mod init;
pub mod metrics;
pub mod metrics_endpoint;
pub mod otlp_metrics;
pub mod propagation;
pub mod runtime_metrics;
pub mod timer;
pub mod trace_context;

pub use metrics_endpoint::{MetricsEndpoint, MetricsEndpointError};
pub use otlp_metrics::{
    OtlpExporterConfig, OtlpExporterError, OtlpExporterStats, OtlpMetricsExporter,
};
pub use propagation::{
    HeadersMut, HeadersRef, StringHeaders, TRACEPARENT_HEADER, TRACESTATE_HEADER, async_scope,
    clear_thread_local, current, current_async, current_or_new, extract_http_headers,
    inject_http_headers, scope, set_thread_local,
};
pub use runtime_metrics::{
    MetricOutcome, RuntimeMetricGuard, RuntimeMetrics, render_prometheus_metrics, runtime_metrics,
};
pub use trace_context::TraceContext;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 日志级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TelemetryLevel {
    /// 调试信息。
    Debug,
    /// 普通信息。
    Info,
    /// 警告信息。
    Warn,
    /// 错误信息。
    Error,
}

impl TelemetryLevel {
    /// 返回稳定级别字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            TelemetryLevel::Debug => "debug",
            TelemetryLevel::Info => "info",
            TelemetryLevel::Warn => "warn",
            TelemetryLevel::Error => "error",
        }
    }
}

/// 遥测脱敏器。
///
/// 在诊断事件进入日志或快照前移除敏感片段。
#[derive(Debug, Clone)]
pub struct TelemetryRedactor {
    /// 替换文本。
    replacement: String,
    /// 敏感模式列表。
    patterns: Vec<String>,
}

impl TelemetryRedactor {
    /// 创建遥测脱敏器。
    ///
    /// `replacement` 是敏感值替换文本。
    pub fn new(replacement: impl Into<String>) -> Self {
        Self {
            replacement: replacement.into(),
            patterns: vec![
                "sk-".to_string(),
                "api_key=".to_string(),
                "token=".to_string(),
                "Authorization:".to_string(),
                "password=".to_string(),
                "secret=".to_string(),
                "Bearer ".to_string(),
            ],
        }
    }

    /// 创建默认遥测脱敏器。
    pub fn default_redactor() -> Self {
        Self::new("[REDACTED]")
    }

    /// 添加自定义脱敏模式。
    ///
    /// `pattern` 是要匹配的前缀模式。
    pub fn add_pattern(&mut self, pattern: impl Into<String>) {
        self.patterns.push(pattern.into());
    }

    /// 对消息做脱敏。
    ///
    /// `message` 是原始诊断文本；返回值会替换匹配模式的片段。
    pub fn redact(&self, message: &str) -> String {
        message
            .split_whitespace()
            .map(|part| {
                let lower = part.to_ascii_lowercase();
                if self
                    .patterns
                    .iter()
                    .any(|p| lower.starts_with(&p.to_ascii_lowercase()))
                {
                    self.replacement.as_str()
                } else {
                    part
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// 诊断事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryEvent {
    /// 事件级别。
    pub level: TelemetryLevel,
    /// 已脱敏消息。
    pub message: String,
    /// 事件来源模块。
    pub module: String,
    /// 事件时间戳（相对启动的毫秒数）。
    pub timestamp_ms: u64,
}

impl TelemetryEvent {
    /// 构造诊断事件。
    ///
    /// `level` 是事件级别；`message` 是原始消息；`redactor` 是脱敏器；
    /// `module` 是来源模块；`elapsed` 是启动以来的时间。
    pub fn new(
        level: TelemetryLevel,
        message: &str,
        redactor: &TelemetryRedactor,
        module: impl Into<String>,
        elapsed: Duration,
    ) -> Self {
        Self {
            level,
            message: redactor.redact(message),
            module: module.into(),
            timestamp_ms: elapsed.as_millis() as u64,
        }
    }

    /// 渲染为稳定快照行。
    pub fn render_line(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.timestamp_ms,
            self.level.as_str(),
            self.module,
            self.message
        )
    }
}

/// 事件缓冲区配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventBufferConfig {
    /// 最大事件数量。
    pub max_events: usize,
    /// 最低记录级别。
    pub min_level: TelemetryLevel,
}

impl Default for EventBufferConfig {
    fn default() -> Self {
        Self {
            max_events: 10000,
            min_level: TelemetryLevel::Info,
        }
    }
}

/// 事件缓冲区。
///
/// 线程安全的环形缓冲区，存储最近的诊断事件。
pub struct EventBuffer {
    /// 内部缓冲区。
    buffer: Mutex<VecDeque<TelemetryEvent>>,
    /// 配置。
    config: EventBufferConfig,
    /// 启动时间。
    start_time: Instant,
}

fn lock_event_buffer<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| {
        tracing::error!("recovering poisoned telemetry event buffer lock");
        poisoned.into_inner()
    })
}

impl EventBuffer {
    /// 创建事件缓冲区。
    ///
    /// `config` 是缓冲区配置。
    pub fn new(config: EventBufferConfig) -> Self {
        Self {
            buffer: Mutex::new(VecDeque::new()),
            config,
            start_time: Instant::now(),
        }
    }

    /// 创建默认事件缓冲区。
    pub fn with_default_config() -> Self {
        Self::new(EventBufferConfig::default())
    }

    /// 记录事件。
    ///
    /// `level` 是事件级别；`message` 是原始消息；`module` 是来源模块；
    /// `redactor` 是脱敏器。如果级别低于最低记录级别则忽略。
    pub fn record(
        &self,
        level: TelemetryLevel,
        message: &str,
        module: &str,
        redactor: &TelemetryRedactor,
    ) {
        if level < self.config.min_level {
            return;
        }
        if self.config.max_events == 0 {
            return;
        }
        let event =
            TelemetryEvent::new(level, message, redactor, module, self.start_time.elapsed());
        let mut buf = lock_event_buffer(&self.buffer);
        if buf.len() >= self.config.max_events {
            buf.pop_front();
        }
        buf.push_back(event);
    }

    /// 获取所有事件的快照。
    pub fn snapshot(&self) -> Vec<TelemetryEvent> {
        let buf = lock_event_buffer(&self.buffer);
        buf.iter().cloned().collect()
    }

    /// 获取事件数量。
    pub fn len(&self) -> usize {
        let buf = lock_event_buffer(&self.buffer);
        buf.len()
    }

    /// 判断缓冲区是否为空。
    pub fn is_empty(&self) -> bool {
        let buf = lock_event_buffer(&self.buffer);
        buf.is_empty()
    }

    /// 清空缓冲区。
    pub fn clear(&self) {
        let mut buf = lock_event_buffer(&self.buffer);
        buf.clear();
    }

    /// 按级别过滤事件。
    ///
    /// `level` 是最低级别；返回不低于该级别的所有事件。
    pub fn filter_by_level(&self, level: TelemetryLevel) -> Vec<TelemetryEvent> {
        let buf = lock_event_buffer(&self.buffer);
        buf.iter().filter(|e| e.level >= level).cloned().collect()
    }
}

/// 简单 profile 计数器。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileCounter {
    /// 已记录事件数量。
    pub event_count: u64,
    /// 各级别事件计数。
    pub level_counts: [u64; 4],
    /// 总耗时（微秒）。
    pub total_elapsed_us: u64,
}

impl ProfileCounter {
    /// 记录一次事件。
    ///
    /// `level` 是事件级别；`elapsed_us` 是事件耗时（微秒）。
    pub fn record_event(&mut self, level: TelemetryLevel, elapsed_us: u64) {
        self.event_count = self.event_count.saturating_add(1);
        self.level_counts[level as usize] = self.level_counts[level as usize].saturating_add(1);
        self.total_elapsed_us = self.total_elapsed_us.saturating_add(elapsed_us);
    }

    /// 获取指定级别的事件计数。
    pub fn count_for_level(&self, level: TelemetryLevel) -> u64 {
        self.level_counts[level as usize]
    }

    /// 渲染统计摘要。
    pub fn render_summary(&self) -> String {
        format!(
            "events={}, debug={}, info={}, warn={}, error={}, elapsed_us={}",
            self.event_count,
            self.level_counts[0],
            self.level_counts[1],
            self.level_counts[2],
            self.level_counts[3],
            self.total_elapsed_us,
        )
    }
}

/// 遥测初始化配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryConfig {
    /// 是否启用遥测。
    pub enabled: bool,
    /// 事件缓冲区配置。
    pub buffer_config: EventBufferConfig,
    /// 是否输出到 stderr。
    pub log_to_stderr: bool,
    /// 最低 stderr 输出级别。
    pub stderr_level: TelemetryLevel,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            buffer_config: EventBufferConfig::default(),
            log_to_stderr: false,
            stderr_level: TelemetryLevel::Warn,
        }
    }
}

/// 遥测系统。
///
/// 汇总事件缓冲区、脱敏器和配置。
pub struct TelemetrySystem {
    /// 配置。
    config: TelemetryConfig,
    /// 事件缓冲区。
    buffer: EventBuffer,
    /// 脱敏器。
    redactor: TelemetryRedactor,
    /// 启动时间。
    start_time: Instant,
}

impl TelemetrySystem {
    /// 创建遥测系统。
    ///
    /// `config` 是遥测配置。
    pub fn new(config: TelemetryConfig) -> Self {
        let buffer = EventBuffer::new(config.buffer_config.clone());
        Self {
            config,
            buffer,
            redactor: TelemetryRedactor::default_redactor(),
            start_time: Instant::now(),
        }
    }

    /// 记录调试事件。
    pub fn debug(&self, module: &str, message: &str) {
        if self.config.enabled {
            self.buffer
                .record(TelemetryLevel::Debug, message, module, &self.redactor);
        }
    }

    /// 记录信息事件。
    pub fn info(&self, module: &str, message: &str) {
        if self.config.enabled {
            self.buffer
                .record(TelemetryLevel::Info, message, module, &self.redactor);
        }
    }

    /// 记录警告事件。
    pub fn warn(&self, module: &str, message: &str) {
        if self.config.enabled {
            self.buffer
                .record(TelemetryLevel::Warn, message, module, &self.redactor);
        }
    }

    /// 记录错误事件。
    pub fn error(&self, module: &str, message: &str) {
        if self.config.enabled {
            self.buffer
                .record(TelemetryLevel::Error, message, module, &self.redactor);
        }
    }

    /// 获取事件快照。
    pub fn snapshot(&self) -> Vec<TelemetryEvent> {
        self.buffer.snapshot()
    }

    /// 获取事件数量。
    pub fn event_count(&self) -> usize {
        self.buffer.len()
    }

    /// 获取启动以来的耗时。
    pub fn uptime(&self) -> Duration {
        self.start_time.elapsed()
    }

    /// 渲染诊断摘要。
    pub fn render_diagnostics(&self) -> String {
        let events = self.buffer.snapshot();
        let warn_count = events
            .iter()
            .filter(|e| e.level == TelemetryLevel::Warn)
            .count();
        let error_count = events
            .iter()
            .filter(|e| e.level == TelemetryLevel::Error)
            .count();
        format!(
            "Telemetry: {} events, {} warnings, {} errors, uptime {:?}",
            events.len(),
            warn_count,
            error_count,
            self.uptime(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// 校验脱敏器移除 token。
    #[test]
    fn redactor_removes_token_like_parts() {
        let redactor = TelemetryRedactor::default_redactor();
        let redacted = redactor.redact("token=abc ok");
        assert!(!redacted.contains("abc"));
        assert!(redacted.contains("[REDACTED]"));
    }

    /// 校验自定义脱敏模式。
    #[test]
    fn redactor_custom_pattern() {
        let mut redactor = TelemetryRedactor::default_redactor();
        redactor.add_pattern("custom_secret=");
        let redacted = redactor.redact("custom_secret=xyz visible");
        assert!(!redacted.contains("xyz"));
        assert!(redacted.contains("visible"));
    }

    /// 校验事件渲染稳定。
    #[test]
    fn event_render_line_is_stable() {
        let redactor = TelemetryRedactor::default_redactor();
        let event = TelemetryEvent::new(
            TelemetryLevel::Info,
            "hello",
            &redactor,
            "test",
            Duration::from_millis(100),
        );
        let line = event.render_line();
        assert!(line.contains("info"));
        assert!(line.contains("hello"));
        assert!(line.contains("test"));
    }

    /// 校验事件缓冲区容量限制。
    #[test]
    fn event_buffer_respects_capacity() {
        let config = EventBufferConfig {
            max_events: 3,
            min_level: TelemetryLevel::Debug,
        };
        let buffer = EventBuffer::new(config);
        let redactor = TelemetryRedactor::default_redactor();
        for i in 0..5 {
            buffer.record(
                TelemetryLevel::Info,
                &format!("event {}", i),
                "test",
                &redactor,
            );
        }
        assert_eq!(buffer.len(), 3);
    }

    #[test]
    fn zero_capacity_buffer_stays_empty_and_poison_is_recoverable() {
        let zero = EventBuffer::new(EventBufferConfig {
            max_events: 0,
            min_level: TelemetryLevel::Debug,
        });
        let redactor = TelemetryRedactor::default_redactor();
        zero.record(TelemetryLevel::Info, "ignored", "test", &redactor);
        assert!(zero.is_empty());

        let buffer = EventBuffer::with_default_config();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _events = buffer.buffer.lock().expect("initial event buffer lock");
            panic!("poison event buffer");
        }));
        buffer.record(TelemetryLevel::Info, "recovered", "test", &redactor);
        assert_eq!(buffer.len(), 1);
    }

    /// 校验事件级别过滤。
    #[test]
    fn event_buffer_filters_by_level() {
        let buffer = EventBuffer::with_default_config();
        let redactor = TelemetryRedactor::default_redactor();
        buffer.record(TelemetryLevel::Debug, "d", "test", &redactor);
        buffer.record(TelemetryLevel::Info, "i", "test", &redactor);
        buffer.record(TelemetryLevel::Warn, "w", "test", &redactor);
        buffer.record(TelemetryLevel::Error, "e", "test", &redactor);
        let warnings_and_above = buffer.filter_by_level(TelemetryLevel::Warn);
        assert_eq!(warnings_and_above.len(), 2);
    }

    /// 校验 profile 计数器统计。
    #[test]
    fn profile_counter_tracks_levels() {
        let mut counter = ProfileCounter::default();
        counter.record_event(TelemetryLevel::Info, 100);
        counter.record_event(TelemetryLevel::Error, 200);
        assert_eq!(counter.event_count, 2);
        assert_eq!(counter.count_for_level(TelemetryLevel::Info), 1);
        assert_eq!(counter.count_for_level(TelemetryLevel::Error), 1);
        assert_eq!(counter.total_elapsed_us, 300);
    }

    #[test]
    fn profile_counter_saturates_at_numeric_limits() {
        let mut counter = ProfileCounter {
            event_count: u64::MAX,
            level_counts: [u64::MAX; 4],
            total_elapsed_us: u64::MAX,
        };
        counter.record_event(TelemetryLevel::Error, u64::MAX);
        assert_eq!(counter.event_count, u64::MAX);
        assert_eq!(counter.count_for_level(TelemetryLevel::Error), u64::MAX);
        assert_eq!(counter.total_elapsed_us, u64::MAX);
    }

    /// 校验遥测系统记录和摘要。
    #[test]
    fn telemetry_system_records_and_summarizes() {
        let system = TelemetrySystem::new(TelemetryConfig::default());
        system.info("test", "hello");
        system.warn("test", "token=secret123 warning");
        assert_eq!(system.event_count(), 2);
        let diagnostics = system.render_diagnostics();
        assert!(diagnostics.contains("2 events"));
        assert!(diagnostics.contains("1 warnings"));
    }

    /// 校验禁用遥测时不记录。
    #[test]
    fn telemetry_disabled_does_not_record() {
        let config = TelemetryConfig {
            enabled: false,
            ..Default::default()
        };
        let system = TelemetrySystem::new(config);
        system.info("test", "should not record");
        assert_eq!(system.event_count(), 0);
    }

    /// 校验级别排序。
    #[test]
    fn level_ordering() {
        assert!(TelemetryLevel::Debug < TelemetryLevel::Info);
        assert!(TelemetryLevel::Info < TelemetryLevel::Warn);
        assert!(TelemetryLevel::Warn < TelemetryLevel::Error);
    }
}
