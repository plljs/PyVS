//! API 请求/响应日志与 usage 统计。
//!
//! 本模块对齐 TS `services/api/logging.ts`，记录请求开始、完成、失败和重试事件，
//! 并按日志条目累计输入与输出 token。日志对象只保存诊断所需的元数据，不负责输出到具体后端。

use crate::Usage;
use poem_i18n::{t, t_with_params};
use std::fmt::{Display, Formatter};
use std::time::{Duration, Instant};

/// API 请求日志级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// 调试信息。
    Debug,
    /// 普通信息。
    Info,
    /// 警告。
    Warn,
    /// 错误。
    Error,
}

impl Display for LogLevel {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            LogLevel::Debug => write!(formatter, "DEBUG"),
            LogLevel::Info => write!(formatter, "INFO"),
            LogLevel::Warn => write!(formatter, "WARN"),
            LogLevel::Error => write!(formatter, "ERROR"),
        }
    }
}

/// API 请求日志条目。
#[derive(Debug, Clone)]
pub struct ApiLogEntry {
    /// 日志级别。
    pub level: LogLevel,
    /// 请求 ID。
    pub request_id: String,
    /// 模型名称。
    pub model: String,
    /// 日志消息。
    pub message: String,
    /// 持续时间。
    pub duration: Option<Duration>,
    /// usage 信息。
    pub usage: Option<Usage>,
}

impl Display for ApiLogEntry {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "[{}] {} model={} req={}",
            self.level, self.message, self.model, self.request_id
        )?;
        if let Some(duration) = &self.duration {
            write!(formatter, " duration={}ms", duration.as_millis())?;
        }
        if let Some(usage) = &self.usage {
            write!(
                formatter,
                " tokens={}/{}",
                usage.input_tokens, usage.output_tokens
            )?;
        }
        Ok(())
    }
}

/// API 日志收集器。
///
/// 收集 API 请求日志，用于诊断和 usage 统计。
#[derive(Debug, Clone, Default)]
pub struct ApiLogger {
    /// 日志条目。
    entries: Vec<ApiLogEntry>,
}

impl ApiLogger {
    /// 创建新的日志收集器。
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// 记录请求开始。
    pub fn log_request_start(&mut self, request_id: &str, model: &str) {
        self.entries.push(ApiLogEntry {
            level: LogLevel::Info,
            request_id: request_id.to_string(),
            model: model.to_string(),
            message: t("api.requestStart"),
            duration: None,
            usage: None,
        });
    }

    /// 记录请求完成。
    pub fn log_request_end(
        &mut self,
        request_id: &str,
        model: &str,
        duration: Duration,
        usage: &Usage,
    ) {
        self.entries.push(ApiLogEntry {
            level: LogLevel::Info,
            request_id: request_id.to_string(),
            model: model.to_string(),
            message: t("api.requestComplete"),
            duration: Some(duration),
            usage: Some(usage.clone()),
        });
    }

    /// 记录请求错误。
    pub fn log_request_error(&mut self, request_id: &str, model: &str, error: &str) {
        self.entries.push(ApiLogEntry {
            level: LogLevel::Error,
            request_id: request_id.to_string(),
            model: model.to_string(),
            message: t_with_params("api.requestFailed", &[("error", error)]),
            duration: None,
            usage: None,
        });
    }

    /// 记录重试。
    pub fn log_retry(&mut self, request_id: &str, model: &str, attempt: u32) {
        self.entries.push(ApiLogEntry {
            level: LogLevel::Warn,
            request_id: request_id.to_string(),
            model: model.to_string(),
            message: t_with_params("api.retryAttempt", &[("attempt", &attempt.to_string())]),
            duration: None,
            usage: None,
        });
    }

    /// 获取所有日志条目。
    pub fn entries(&self) -> &[ApiLogEntry] {
        &self.entries
    }

    /// 获取日志条目数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 判断日志是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 清空日志。
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// 计算总 usage。
    pub fn total_usage(&self) -> Usage {
        let mut total = Usage::default();
        for entry in &self.entries {
            if let Some(usage) = &entry.usage {
                total.input_tokens += usage.input_tokens;
                total.output_tokens += usage.output_tokens;
            }
        }
        total
    }
}

/// 请求计时器。
///
/// 用于测量 API 请求持续时间。
#[derive(Debug)]
pub struct RequestTimer {
    /// 开始时间。
    start: Instant,
}

impl RequestTimer {
    /// 创建并启动计时器。
    pub fn start() -> Self {
        Self {
            start: Instant::now(),
        }
    }

    /// 获取已用时间。
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logger_records_entries() {
        let mut logger = ApiLogger::new();
        logger.log_request_start("req-1", "claude-sonnet");
        logger.log_request_end(
            "req-1",
            "claude-sonnet",
            Duration::from_millis(500),
            &Usage {
                input_tokens: 100,
                output_tokens: 50,
                ..Default::default()
            },
        );
        assert_eq!(logger.len(), 2);
    }

    #[test]
    fn logger_calculates_total_usage() {
        let mut logger = ApiLogger::new();
        logger.log_request_end(
            "req-1",
            "model",
            Duration::from_millis(100),
            &Usage {
                input_tokens: 100,
                output_tokens: 50,
                ..Default::default()
            },
        );
        logger.log_request_end(
            "req-2",
            "model",
            Duration::from_millis(200),
            &Usage {
                input_tokens: 200,
                output_tokens: 100,
                ..Default::default()
            },
        );
        let total = logger.total_usage();
        assert_eq!(total.input_tokens, 300);
        assert_eq!(total.output_tokens, 150);
    }

    #[test]
    fn log_entry_display() {
        let entry = ApiLogEntry {
            level: LogLevel::Info,
            request_id: "req-1".to_string(),
            model: "claude-sonnet".to_string(),
            message: "测试".to_string(),
            duration: Some(Duration::from_millis(100)),
            usage: Some(Usage {
                input_tokens: 50,
                output_tokens: 25,
                ..Default::default()
            }),
        };
        let display = format!("{entry}");
        assert!(display.contains("INFO"));
        assert!(display.contains("claude-sonnet"));
        assert!(display.contains("100ms"));
    }

    #[test]
    fn request_timer_measures_duration() {
        let timer = RequestTimer::start();
        std::thread::sleep(Duration::from_millis(10));
        assert!(timer.elapsed() >= Duration::from_millis(10));
    }
}
