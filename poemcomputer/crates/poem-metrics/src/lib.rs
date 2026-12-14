//! PoemAI 指标系统。
//!
//! 本 crate 提供一个指标和监控系统，包含：
//! - Counter、Gauge、Histogram、Summary 指标
//! - Prometheus 格式导出
//! - 健康检查系统
//! - 线程安全的指标收集

pub mod error;
pub mod export;
pub mod health;
pub mod primitives;
pub mod registry;

pub use error::{MetricsError, MetricsResult};
pub use export::PrometheusExporter;
pub use health::{HealthCheckResult, HealthChecker, HealthReport, HealthStatus};
pub use primitives::{
    HistogramValue, MetricDescriptor, MetricLabels, MetricName, MetricSample, MetricType,
    MetricValue, SummaryValue,
};
pub use registry::{Counter, Gauge, Histogram, MetricsRegistry};
