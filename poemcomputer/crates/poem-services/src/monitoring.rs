//! 监控服务。
//!
//! 本模块对齐 TS `services/monitoring/`，提供 API 监控、健康检查和错误追踪。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

// ─── Health Status ───────────────────────────────────────────────────────────

/// 系统健康状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemHealthStatus {
    /// 健康。
    Healthy,
    /// 降级。
    Degraded,
    /// 不健康。
    Unhealthy,
    /// 未知。
    Unknown,
}

/// 健康检查结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheckResult {
    /// 组件名称。
    pub component: String,
    /// 状态。
    pub status: SystemHealthStatus,
    /// 消息。
    pub message: Option<String>,
    /// 延迟。
    pub latency_ms: Option<u64>,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

// ─── Monitor Event ───────────────────────────────────────────────────────────

/// 监控事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorEvent {
    /// 事件类型。
    pub event_type: String,
    /// 延迟。
    pub latency_ms: u64,
    /// 是否成功。
    pub success: bool,
    /// 错误信息。
    pub error: Option<String>,
    /// 状态码。
    pub status_code: Option<u16>,
    /// 请求 ID。
    pub request_id: Option<String>,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// 额外属性。
    pub attributes: HashMap<String, String>,
}

// ─── Error Tracking ──────────────────────────────────────────────────────────

/// 错误条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorEntry {
    /// 错误类型。
    pub error_type: String,
    /// 错误消息。
    pub message: String,
    /// 状态码。
    pub status_code: Option<u16>,
    /// 发生次数。
    pub count: u64,
    /// 首次发生时间。
    pub first_seen: chrono::DateTime<chrono::Utc>,
    /// 最后发生时间。
    pub last_seen: chrono::DateTime<chrono::Utc>,
    /// 堆栈跟踪（可选）。
    pub stack_trace: Option<String>,
}

// ─── Monitor Config ──────────────────────────────────────────────────────────

/// 监控配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 采样率。
    pub sample_rate: f64,
    /// 最大事件数。
    pub max_events: usize,
    /// 健康检查间隔（秒）。
    pub health_check_interval_secs: Option<u64>,
    /// 错误追踪启用。
    pub error_tracking_enabled: bool,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sample_rate: 1.0,
            max_events: 1000,
            health_check_interval_secs: Some(30),
            error_tracking_enabled: true,
        }
    }
}

// ─── API Monitor ─────────────────────────────────────────────────────────────

/// API 监控服务。
#[derive(Debug)]
pub struct ApiMonitor {
    /// 配置。
    config: MonitorConfig,
    /// 事件历史。
    events: Vec<MonitorEvent>,
    /// 错误追踪。
    errors: HashMap<String, ErrorEntry>,
    /// 健康检查结果。
    health_checks: Vec<HealthCheckResult>,
    /// 总请求数。
    total_requests: u64,
    /// 成功请求数。
    success_count: u64,
    /// 失败请求数。
    failure_count: u64,
}

impl ApiMonitor {
    /// 创建 API 监控服务。
    pub fn new(config: MonitorConfig) -> Self {
        Self {
            config,
            events: Vec::new(),
            errors: HashMap::new(),
            health_checks: Vec::new(),
            total_requests: 0,
            success_count: 0,
            failure_count: 0,
        }
    }

    /// 记录事件。
    pub fn record(
        &mut self,
        event_type: &str,
        latency: Duration,
        success: bool,
        error: Option<String>,
    ) {
        if !self.config.enabled {
            return;
        }

        self.total_requests += 1;
        if success {
            self.success_count += 1;
        } else {
            self.failure_count += 1;
        }

        // 缓冲区限制
        if self.events.len() >= self.config.max_events {
            self.events.remove(0);
        }

        self.events.push(MonitorEvent {
            event_type: event_type.to_string(),
            latency_ms: latency.as_millis() as u64,
            success,
            error: error.clone(),
            status_code: None,
            request_id: None,
            timestamp: chrono::Utc::now(),
            attributes: HashMap::new(),
        });

        // 错误追踪
        if !success
            && self.config.error_tracking_enabled
            && let Some(ref err_msg) = error
        {
            self.track_error(event_type, err_msg, None);
        }
    }

    /// 记录带状态码的事件。
    pub fn record_with_status(
        &mut self,
        event_type: &str,
        latency: Duration,
        status_code: u16,
        request_id: Option<String>,
    ) {
        if !self.config.enabled {
            return;
        }

        let success = status_code < 400;
        self.total_requests += 1;
        if success {
            self.success_count += 1;
        } else {
            self.failure_count += 1;
        }

        if self.events.len() >= self.config.max_events {
            self.events.remove(0);
        }

        self.events.push(MonitorEvent {
            event_type: event_type.to_string(),
            latency_ms: latency.as_millis() as u64,
            success,
            error: if !success {
                Some(format!("HTTP {}", status_code))
            } else {
                None
            },
            status_code: Some(status_code),
            request_id,
            timestamp: chrono::Utc::now(),
            attributes: HashMap::new(),
        });

        if !success && self.config.error_tracking_enabled {
            self.track_error(
                event_type,
                &format!("HTTP {}", status_code),
                Some(status_code),
            );
        }
    }

    /// 追踪错误。
    fn track_error(&mut self, error_type: &str, message: &str, status_code: Option<u16>) {
        let key = format!("{}:{}", error_type, message);
        let now = chrono::Utc::now();

        if let Some(entry) = self.errors.get_mut(&key) {
            entry.count += 1;
            entry.last_seen = now;
        } else {
            self.errors.insert(
                key,
                ErrorEntry {
                    error_type: error_type.to_string(),
                    message: message.to_string(),
                    status_code,
                    count: 1,
                    first_seen: now,
                    last_seen: now,
                    stack_trace: None,
                },
            );
        }
    }

    /// 记录健康检查。
    pub fn record_health_check(&mut self, result: HealthCheckResult) {
        if self.health_checks.len() >= 100 {
            self.health_checks.remove(0);
        }
        self.health_checks.push(result);
    }

    /// 获取事件历史。
    pub fn events(&self) -> &[MonitorEvent] {
        &self.events
    }

    /// 获取错误追踪。
    pub fn errors(&self) -> &HashMap<String, ErrorEntry> {
        &self.errors
    }

    /// 获取健康检查结果。
    pub fn health_checks(&self) -> &[HealthCheckResult] {
        &self.health_checks
    }

    /// 获取平均延迟。
    pub fn average_latency(&self) -> Option<Duration> {
        if self.events.is_empty() {
            return None;
        }
        let total: u64 = self.events.iter().map(|e| e.latency_ms).sum();
        Some(Duration::from_millis(total / self.events.len() as u64))
    }

    /// 获取 P99 延迟。
    pub fn p99_latency(&self) -> Option<Duration> {
        if self.events.is_empty() {
            return None;
        }
        let mut latencies: Vec<u64> = self.events.iter().map(|e| e.latency_ms).collect();
        latencies.sort_unstable();
        let index = (latencies.len() as f64 * 0.99) as usize;
        Some(Duration::from_millis(
            latencies[index.min(latencies.len() - 1)],
        ))
    }

    /// 成功率。
    pub fn success_rate(&self) -> f64 {
        if self.total_requests == 0 {
            return 1.0;
        }
        self.success_count as f64 / self.total_requests as f64
    }

    /// 获取总请求数。
    pub fn total_requests(&self) -> u64 {
        self.total_requests
    }

    /// 获取系统健康状态。
    pub fn system_health(&self) -> SystemHealthStatus {
        let rate = self.success_rate();
        if rate >= 0.99 {
            SystemHealthStatus::Healthy
        } else if rate >= 0.95 {
            SystemHealthStatus::Degraded
        } else {
            SystemHealthStatus::Unhealthy
        }
    }

    /// 获取最近的错误。
    pub fn recent_errors(&self, limit: usize) -> Vec<&ErrorEntry> {
        let mut errors: Vec<&ErrorEntry> = self.errors.values().collect();
        errors.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        errors.into_iter().take(limit).collect()
    }

    /// 清空事件。
    pub fn clear_events(&mut self) {
        self.events.clear();
    }

    /// 重置统计。
    pub fn reset_stats(&mut self) {
        self.total_requests = 0;
        self.success_count = 0;
        self.failure_count = 0;
        self.errors.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_monitor_records_events() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        monitor.record("api_call", Duration::from_millis(100), true, None);
        assert_eq!(monitor.events().len(), 1);
        assert!(monitor.average_latency().is_some());
    }

    #[test]
    fn api_monitor_tracks_errors() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        monitor.record(
            "api_call",
            Duration::from_millis(100),
            false,
            Some("timeout".to_string()),
        );
        monitor.record(
            "api_call",
            Duration::from_millis(100),
            false,
            Some("timeout".to_string()),
        );
        assert_eq!(monitor.errors().len(), 1);
        let error = monitor.errors().values().next().unwrap();
        assert_eq!(error.count, 2);
    }

    #[test]
    fn api_monitor_success_rate() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        monitor.record("call", Duration::from_millis(100), true, None);
        monitor.record("call", Duration::from_millis(100), true, None);
        monitor.record(
            "call",
            Duration::from_millis(100),
            false,
            Some("error".to_string()),
        );
        let rate = monitor.success_rate();
        assert!((rate - 0.666).abs() < 0.01);
    }

    #[test]
    fn api_monitor_system_health() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        for _ in 0..100 {
            monitor.record("call", Duration::from_millis(100), true, None);
        }
        assert_eq!(monitor.system_health(), SystemHealthStatus::Healthy);
    }

    #[test]
    fn api_monitor_p99_latency() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        for i in 0..100 {
            monitor.record("call", Duration::from_millis(i), true, None);
        }
        let p99 = monitor.p99_latency().unwrap();
        assert!(p99.as_millis() >= 90);
    }

    #[test]
    fn api_monitor_with_status() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        monitor.record_with_status(
            "api_call",
            Duration::from_millis(100),
            200,
            Some("req-1".to_string()),
        );
        monitor.record_with_status("api_call", Duration::from_millis(100), 500, None);
        assert_eq!(monitor.total_requests(), 2);
        assert_eq!(monitor.errors().len(), 1);
    }

    #[test]
    fn api_monitor_health_check() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        monitor.record_health_check(HealthCheckResult {
            component: "api".to_string(),
            status: SystemHealthStatus::Healthy,
            message: None,
            latency_ms: Some(50),
            timestamp: chrono::Utc::now(),
        });
        assert_eq!(monitor.health_checks().len(), 1);
    }

    #[test]
    fn api_monitor_disabled() {
        let config = MonitorConfig {
            enabled: false,
            ..Default::default()
        };
        let mut monitor = ApiMonitor::new(config);
        monitor.record("call", Duration::from_millis(100), true, None);
        assert!(monitor.events().is_empty());
    }

    #[test]
    fn api_monitor_recent_errors() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        monitor.record(
            "call",
            Duration::from_millis(100),
            false,
            Some("err1".to_string()),
        );
        monitor.record(
            "call",
            Duration::from_millis(100),
            false,
            Some("err2".to_string()),
        );
        let recent = monitor.recent_errors(5);
        assert!(!recent.is_empty());
    }

    #[test]
    fn api_monitor_reset() {
        let config = MonitorConfig::default();
        let mut monitor = ApiMonitor::new(config);
        monitor.record("call", Duration::from_millis(100), true, None);
        monitor.reset_stats();
        assert_eq!(monitor.total_requests(), 0);
    }
}
