//! 遥测初始化模块。
//!
//! 设置 subscriber、日志级别、输出格式。

use crate::{TelemetryConfig, TelemetryLevel};
use poem_i18n::t_with_params;

/// 遥测初始化器。
///
/// 负责配置和启动遥测系统。`install()` 安装 `tracing-subscriber`，
/// 让所有 `tracing::info!`/`warn!`/`debug!`/`error!` 宏在运行时实际输出。
///
/// 安装方式：
/// - `log_to_stderr = true`  → JSON 格式的 fmt layer 输出到 stderr
/// - `log_to_stderr = false` → JSON 格式的 fmt layer 输出到 stdout
/// - 支持 `RUST_LOG` 环境变量覆盖级别（如 `RUST_LOG=debug`）
pub struct TelemetryInitializer {
    /// 配置。
    pub config: TelemetryConfig,
    /// 初始化时间戳。
    pub init_timestamp: String,
}

impl TelemetryInitializer {
    /// 创建遥测初始化器。
    pub fn new(config: TelemetryConfig) -> Self {
        Self {
            config,
            init_timestamp: current_timestamp(),
        }
    }

    /// 创建默认初始化器。
    pub fn with_defaults() -> Self {
        Self::new(TelemetryConfig::default())
    }

    /// 获取日志级别字符串。
    pub fn level_string(&self) -> &'static str {
        self.config.buffer_config.min_level.as_str()
    }

    /// 判断是否启用 stderr 输出。
    pub fn should_log_to_stderr(&self) -> bool {
        self.config.log_to_stderr
    }

    /// 渲染初始化摘要。
    pub fn render_summary(&self) -> String {
        t_with_params(
            "telemetry.initSummary",
            &[
                ("enabled", &self.config.enabled.to_string()),
                ("level", &self.level_string()),
                ("stderr", &self.config.log_to_stderr.to_string()),
                ("timestamp", &self.init_timestamp),
            ],
        )
    }

    /// 安装 tracing-subscriber，使所有 tracing 宏在运行时实际输出。
    ///
    /// 使用 JSON 格式的 `tracing_subscriber::fmt` layer，输出到 stdout
    ///（`log_to_stderr = true` 时输出到 stderr）。支持 `RUST_LOG` 环境变量
    /// 覆盖过滤级别（如 `RUST_LOG=debug`）。
    ///
    /// 若 subscriber 已安装（重复调用），则跳过安装（幂等）。
    pub fn install(&self) {
        if !self.config.enabled {
            return;
        }

        let log_to_stderr = self.config.log_to_stderr;
        let env_filter =
            tracing_subscriber::EnvFilter::try_from_env("RUST_LOG").unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new(self.config.stderr_level.as_str())
            });

        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_env_filter(env_filter)
            .with_writer(move || -> Box<dyn std::io::Write + Send> {
                if log_to_stderr {
                    Box::new(std::io::stderr())
                } else {
                    Box::new(std::io::stdout())
                }
            })
            .finish();

        let _ = tracing::subscriber::set_global_default(subscriber);
    }
}

/// Install process diagnostics once; stdout remains available for machine protocols.
pub fn install_process_logging() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let config = TelemetryConfig {
            log_to_stderr: true,
            ..TelemetryConfig::default()
        };
        TelemetryInitializer::new(config).install();
    });
}

/// 获取当前时间戳（ISO8601 格式）。
fn current_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    // 从 epoch 秒数计算年月日时分秒
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let hours = time_of_day / 3600;
    let minutes = (time_of_day % 3600) / 60;
    let seconds = time_of_day % 60;
    // 简化的日期计算（从 1970-01-01 开始）
    let mut year = 1970u64;
    let mut remaining_days = days;
    loop {
        let days_in_year = if is_leap_year(year) { 366 } else { 365 };
        if remaining_days < days_in_year {
            break;
        }
        remaining_days -= days_in_year;
        year += 1;
    }
    let leap = is_leap_year(year);
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0usize;
    while month < 12 && remaining_days >= month_days[month] {
        remaining_days -= month_days[month];
        month += 1;
    }
    let day = remaining_days + 1;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year,
        month + 1,
        day,
        hours,
        minutes,
        seconds
    )
}

fn is_leap_year(year: u64) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

/// 解析日志级别字符串。
///
/// `level` 是级别字符串（如 "debug"、"info"、"warn"、"error"）。
pub fn parse_level(level: &str) -> TelemetryLevel {
    match level.to_ascii_lowercase().as_str() {
        "debug" => TelemetryLevel::Debug,
        "info" => TelemetryLevel::Info,
        "warn" | "warning" => TelemetryLevel::Warn,
        "error" => TelemetryLevel::Error,
        _ => TelemetryLevel::Info,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验初始化器创建。
    #[test]
    fn initializer_creation() {
        let init = TelemetryInitializer::with_defaults();
        assert_eq!(init.level_string(), "info");
        assert!(!init.should_log_to_stderr());
    }

    /// 校验日志级别解析。
    #[test]
    fn level_parsing() {
        assert_eq!(parse_level("debug"), TelemetryLevel::Debug);
        assert_eq!(parse_level("INFO"), TelemetryLevel::Info);
        assert_eq!(parse_level("warning"), TelemetryLevel::Warn);
        assert_eq!(parse_level("error"), TelemetryLevel::Error);
        assert_eq!(parse_level("unknown"), TelemetryLevel::Info);
    }

    /// 校验初始化摘要。
    #[test]
    fn initializer_summary() {
        let init = TelemetryInitializer::with_defaults();
        let summary = init.render_summary();
        assert!(summary.contains("enabled=true"));
        assert!(summary.contains("level=info"));
    }
}
