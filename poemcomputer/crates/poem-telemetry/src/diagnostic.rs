//! 诊断输出模块。
//!
//! crash report 生成和诊断信息收集。

use crate::{TelemetryEvent, TelemetryLevel};
use poem_i18n::t_with_params;

/// 诊断报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticReport {
    /// 报告 ID。
    pub id: String,
    /// 生成时间戳。
    pub timestamp: String,
    /// 系统信息。
    pub system_info: SystemInfo,
    /// 最近事件。
    pub recent_events: Vec<TelemetryEvent>,
    /// 错误摘要。
    pub error_summary: String,
}

/// 系统信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemInfo {
    /// 操作系统。
    pub os: String,
    /// 架构。
    pub arch: String,
    /// PoemAI 版本。
    pub version: String,
    /// 终端类型。
    pub terminal: String,
}

impl SystemInfo {
    /// 从当前环境收集系统信息。
    pub fn collect() -> Self {
        Self {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            terminal: std::env::var("TERM").unwrap_or_else(|_| "unknown".to_string()),
        }
    }
}

/// 诊断报告生成器。
pub struct DiagnosticReporter {
    /// 最大事件数。
    pub max_events: usize,
}

impl DiagnosticReporter {
    /// 创建诊断报告生成器。
    ///
    /// `max_events` 是报告中包含的最大事件数。
    pub fn new(max_events: usize) -> Self {
        Self { max_events }
    }

    /// 创建默认报告生成器。
    pub fn with_defaults() -> Self {
        Self::new(100)
    }

    /// 生成诊断报告。
    ///
    /// `events` 是事件列表。
    pub fn generate(&self, events: &[TelemetryEvent]) -> DiagnosticReport {
        let recent_events: Vec<TelemetryEvent> = if events.len() > self.max_events {
            events[events.len() - self.max_events..].to_vec()
        } else {
            events.to_vec()
        };

        let error_count = events
            .iter()
            .filter(|e| e.level == TelemetryLevel::Error)
            .count();
        let warn_count = events
            .iter()
            .filter(|e| e.level == TelemetryLevel::Warn)
            .count();

        let error_summary = t_with_params(
            "telemetry.diagnosticEventSummary",
            &[
                ("total", &events.len().to_string()),
                ("errors", &error_count.to_string()),
                ("warnings", &warn_count.to_string()),
            ],
        );

        DiagnosticReport {
            id: generate_report_id(),
            timestamp: current_timestamp(),
            system_info: SystemInfo::collect(),
            recent_events,
            error_summary,
        }
    }
}

impl Default for DiagnosticReporter {
    fn default() -> Self {
        Self::with_defaults()
    }
}

/// 生成报告 ID。
fn generate_report_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("diag-{}", now.as_millis())
}

/// 获取当前时间戳。
fn current_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", now.as_secs())
}

/// 渲染诊断报告为文本。
pub fn render_report(report: &DiagnosticReport) -> String {
    use poem_i18n::t;

    let mut lines = Vec::new();
    lines.push(t_with_params(
        "telemetry.diagnosticReportHeader",
        &[("id", &report.id)],
    ));
    lines.push(t_with_params(
        "telemetry.diagnosticReportTimestamp",
        &[("ts", &report.timestamp)],
    ));
    lines.push(t_with_params(
        "telemetry.diagnosticReportSystem",
        &[
            ("os", &report.system_info.os),
            ("arch", &report.system_info.arch),
            ("ver", &report.system_info.version),
        ],
    ));
    lines.push(t_with_params(
        "telemetry.diagnosticReportTerminal",
        &[("term", &report.system_info.terminal)],
    ));
    lines.push(String::new());
    lines.push(report.error_summary.clone());
    lines.push(String::new());

    if !report.recent_events.is_empty() {
        lines.push(t("telemetry.recentEvents").to_string());
        for event in &report.recent_events {
            lines.push(format!("  {}", event.render_line()));
        }
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TelemetryRedactor;

    /// 校验系统信息收集。
    #[test]
    fn system_info_collect() {
        let info = SystemInfo::collect();
        assert!(!info.os.is_empty());
        assert!(!info.arch.is_empty());
    }

    /// 校验诊断报告生成。
    #[test]
    fn diagnostic_report_generation() {
        let reporter = DiagnosticReporter::with_defaults();
        let redactor = TelemetryRedactor::default_redactor();
        let events = vec![
            TelemetryEvent::new(
                TelemetryLevel::Info,
                "test",
                &redactor,
                "mod",
                std::time::Duration::from_millis(100),
            ),
            TelemetryEvent::new(
                TelemetryLevel::Error,
                "error",
                &redactor,
                "mod",
                std::time::Duration::from_millis(200),
            ),
        ];
        let report = reporter.generate(&events);
        assert!(!report.id.is_empty());
        assert_eq!(
            report
                .recent_events
                .iter()
                .filter(|event| event.level == TelemetryLevel::Error)
                .count(),
            1
        );
    }

    /// 校验报告渲染。
    #[test]
    fn report_rendering() {
        let reporter = DiagnosticReporter::with_defaults();
        let events = vec![];
        let report = reporter.generate(&events);
        let rendered = render_report(&report);
        assert!(rendered.contains("诊断报告"));
    }

    /// 校验事件数限制。
    #[test]
    fn max_events_limit() {
        let reporter = DiagnosticReporter::new(2);
        let redactor = TelemetryRedactor::default_redactor();
        let events: Vec<TelemetryEvent> = (0..5)
            .map(|i| {
                TelemetryEvent::new(
                    TelemetryLevel::Info,
                    &format!("event {}", i),
                    &redactor,
                    "mod",
                    std::time::Duration::from_millis(i * 100),
                )
            })
            .collect();
        let report = reporter.generate(&events);
        assert_eq!(report.recent_events.len(), 2);
    }
}
