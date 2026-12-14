//! 指标基础类型。
//!
//! 用于指标收集的核心类型。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 指标名称。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MetricName(pub String);

impl MetricName {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn with_prefix(prefix: &str, name: impl Into<String>) -> Self {
        Self(format!("{}_{}", prefix, name.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for MetricName {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

/// Metric labels.
pub type MetricLabels = HashMap<String, String>;

/// Metric value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MetricValue {
    /// Counter (only increases).
    Counter(u64),
    /// Gauge (can increase or decrease).
    Gauge(f64),
    /// Histogram (distribution of values).
    Histogram(HistogramValue),
    /// Summary (quantile-based).
    Summary(SummaryValue),
}

/// Histogram value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistogramValue {
    /// Bucket boundaries.
    pub buckets: Vec<f64>,
    /// Bucket counts.
    pub counts: Vec<u64>,
    /// Sum of all values.
    pub sum: f64,
    /// Count of observations.
    pub count: u64,
}

impl HistogramValue {
    pub fn new(buckets: Vec<f64>) -> Self {
        let len = buckets.len() + 1; // +1 for +Inf bucket
        Self {
            buckets,
            counts: vec![0; len],
            sum: 0.0,
            count: 0,
        }
    }

    pub fn observe(&mut self, value: f64) {
        self.sum += value;
        self.count += 1;

        for (i, &bucket) in self.buckets.iter().enumerate() {
            if value <= bucket {
                self.counts[i] += 1;
            }
        }
        // +Inf bucket; malformed deserialized histograms fail closed instead of panicking.
        if let Some(infinite_bucket) = self.counts.last_mut() {
            *infinite_bucket += 1;
        }
    }
}

/// Summary value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryValue {
    /// Quantile values.
    pub quantiles: Vec<(f64, f64)>, // (quantile, value)
    /// Sum of all values.
    pub sum: f64,
    /// Count of observations.
    pub count: u64,
}

impl SummaryValue {
    pub fn new(quantiles: Vec<f64>) -> Self {
        Self {
            quantiles: quantiles.into_iter().map(|q| (q, 0.0)).collect(),
            sum: 0.0,
            count: 0,
        }
    }
}

/// Metric type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MetricType {
    Counter,
    Gauge,
    Histogram,
    Summary,
}

/// A single metric sample.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricSample {
    /// Metric name.
    pub name: MetricName,
    /// Metric labels.
    pub labels: MetricLabels,
    /// Metric value.
    pub value: MetricValue,
    /// Timestamp (Unix timestamp in milliseconds).
    pub timestamp: i64,
}

impl MetricSample {
    pub fn new(name: MetricName, labels: MetricLabels, value: MetricValue) -> Self {
        Self {
            name,
            labels,
            value,
            timestamp: chrono::Utc::now().timestamp_millis(),
        }
    }

    pub fn counter(name: MetricName, value: u64) -> Self {
        Self::new(name, MetricLabels::new(), MetricValue::Counter(value))
    }

    pub fn counter_with_labels(name: MetricName, labels: MetricLabels, value: u64) -> Self {
        Self::new(name, labels, MetricValue::Counter(value))
    }

    pub fn gauge(name: MetricName, value: f64) -> Self {
        Self::new(name, MetricLabels::new(), MetricValue::Gauge(value))
    }

    pub fn gauge_with_labels(name: MetricName, labels: MetricLabels, value: f64) -> Self {
        Self::new(name, labels, MetricValue::Gauge(value))
    }
}

/// Metric descriptor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricDescriptor {
    /// Metric name.
    pub name: MetricName,
    /// Metric help text.
    pub help: String,
    /// Metric type.
    pub metric_type: MetricType,
    /// Label names.
    pub label_names: Vec<String>,
}

impl MetricDescriptor {
    pub fn new(name: MetricName, help: impl Into<String>, metric_type: MetricType) -> Self {
        Self {
            name,
            help: help.into(),
            metric_type,
            label_names: Vec::new(),
        }
    }

    pub fn with_label(mut self, name: impl Into<String>) -> Self {
        self.label_names.push(name.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_metric_name() {
        let name = MetricName::with_prefix("poem", "requests_total");
        assert_eq!(name.as_str(), "poem_requests_total");
    }

    #[test]
    fn test_histogram() {
        let mut hist = HistogramValue::new(vec![0.1, 0.5, 1.0]);
        hist.observe(0.05);
        hist.observe(0.3);
        hist.observe(1.5);

        assert_eq!(hist.count, 3);
        assert_eq!(hist.sum, 1.85);
    }

    #[test]
    fn test_metric_sample() {
        let sample = MetricSample::counter(MetricName::new("requests"), 42);
        assert_eq!(sample.name.as_str(), "requests");
    }
}
