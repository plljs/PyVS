//! 指标注册表和收集。

use crate::primitives::*;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Counter 指标。
pub struct Counter {
    name: MetricName,
    help: String,
    labels: MetricLabels,
    value: AtomicU64,
}

impl Counter {
    pub fn new(name: MetricName, help: impl Into<String>) -> Self {
        Self {
            name,
            help: help.into(),
            labels: MetricLabels::new(),
            value: AtomicU64::new(0),
        }
    }

    pub fn with_labels(mut self, labels: MetricLabels) -> Self {
        self.labels = labels;
        self
    }

    pub fn inc(&self) {
        self.value.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_by(&self, delta: u64) {
        self.value.fetch_add(delta, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.value.load(Ordering::Relaxed)
    }

    pub fn reset(&self) {
        self.value.store(0, Ordering::Relaxed);
    }

    pub fn to_sample(&self) -> MetricSample {
        MetricSample::counter_with_labels(self.name.clone(), self.labels.clone(), self.get())
    }
}

/// Gauge 指标。
pub struct Gauge {
    name: MetricName,
    help: String,
    labels: MetricLabels,
    value: Arc<RwLock<f64>>,
}

impl Gauge {
    pub fn new(name: MetricName, help: impl Into<String>) -> Self {
        Self {
            name,
            help: help.into(),
            labels: MetricLabels::new(),
            value: Arc::new(RwLock::new(0.0)),
        }
    }

    pub fn with_labels(mut self, labels: MetricLabels) -> Self {
        self.labels = labels;
        self
    }

    pub fn set(&self, value: f64) {
        *self.value.write() = value;
    }

    pub fn inc(&self) {
        let mut v = self.value.write();
        *v += 1.0;
    }

    pub fn dec(&self) {
        let mut v = self.value.write();
        *v -= 1.0;
    }

    pub fn add(&self, delta: f64) {
        let mut v = self.value.write();
        *v += delta;
    }

    pub fn sub(&self, delta: f64) {
        let mut v = self.value.write();
        *v -= delta;
    }

    pub fn get(&self) -> f64 {
        *self.value.read()
    }

    pub fn to_sample(&self) -> MetricSample {
        MetricSample::gauge_with_labels(self.name.clone(), self.labels.clone(), self.get())
    }
}

/// Histogram 指标。
pub struct Histogram {
    name: MetricName,
    help: String,
    labels: MetricLabels,
    value: Arc<RwLock<HistogramValue>>,
}

impl Histogram {
    pub fn new(name: MetricName, help: impl Into<String>, buckets: Vec<f64>) -> Self {
        Self {
            name,
            help: help.into(),
            labels: MetricLabels::new(),
            value: Arc::new(RwLock::new(HistogramValue::new(buckets))),
        }
    }

    pub fn with_labels(mut self, labels: MetricLabels) -> Self {
        self.labels = labels;
        self
    }

    pub fn observe(&self, value: f64) {
        self.value.write().observe(value);
    }

    pub fn get(&self) -> HistogramValue {
        self.value.read().clone()
    }

    pub fn to_sample(&self) -> MetricSample {
        MetricSample::new(
            self.name.clone(),
            self.labels.clone(),
            MetricValue::Histogram(self.get()),
        )
    }
}

/// 指标注册表。
#[derive(Clone)]
pub struct MetricsRegistry {
    counters: Arc<RwLock<HashMap<String, Vec<Arc<Counter>>>>>,
    gauges: Arc<RwLock<HashMap<String, Vec<Arc<Gauge>>>>>,
    histograms: Arc<RwLock<HashMap<String, Vec<Arc<Histogram>>>>>,
    descriptors: Arc<RwLock<HashMap<String, MetricDescriptor>>>,
}

impl MetricsRegistry {
    pub fn new() -> Self {
        Self {
            counters: Arc::new(RwLock::new(HashMap::new())),
            gauges: Arc::new(RwLock::new(HashMap::new())),
            histograms: Arc::new(RwLock::new(HashMap::new())),
            descriptors: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 注册一个 Counter。
    pub fn register_counter(&self, counter: Counter) -> Arc<Counter> {
        let desc = MetricDescriptor::new(
            counter.name.clone(),
            counter.help.clone(),
            MetricType::Counter,
        );

        let counter = Arc::new(counter);
        let name = counter.name.as_str().to_string();

        self.descriptors.write().insert(name.clone(), desc);
        self.counters
            .write()
            .entry(name)
            .or_default()
            .push(counter.clone());

        counter
    }

    /// 注册一个 Gauge。
    pub fn register_gauge(&self, gauge: Gauge) -> Arc<Gauge> {
        let desc = MetricDescriptor::new(gauge.name.clone(), gauge.help.clone(), MetricType::Gauge);

        let gauge = Arc::new(gauge);
        let name = gauge.name.as_str().to_string();

        self.descriptors.write().insert(name.clone(), desc);
        self.gauges
            .write()
            .entry(name)
            .or_default()
            .push(gauge.clone());

        gauge
    }

    /// 注册一个 Histogram。
    pub fn register_histogram(&self, histogram: Histogram) -> Arc<Histogram> {
        let desc = MetricDescriptor::new(
            histogram.name.clone(),
            histogram.help.clone(),
            MetricType::Histogram,
        );

        let histogram = Arc::new(histogram);
        let name = histogram.name.as_str().to_string();

        self.descriptors.write().insert(name.clone(), desc);
        self.histograms
            .write()
            .entry(name)
            .or_default()
            .push(histogram.clone());

        histogram
    }

    /// 按名称获取 Counter。
    pub fn get_counter(&self, name: &str) -> Option<Arc<Counter>> {
        let counters = self.counters.read();
        counters.get(name).and_then(|v| v.first().cloned())
    }

    /// 按名称获取 Gauge。
    pub fn get_gauge(&self, name: &str) -> Option<Arc<Gauge>> {
        let gauges = self.gauges.read();
        gauges.get(name).and_then(|v| v.first().cloned())
    }

    /// 按名称获取 Histogram。
    pub fn get_histogram(&self, name: &str) -> Option<Arc<Histogram>> {
        let histograms = self.histograms.read();
        histograms.get(name).and_then(|v| v.first().cloned())
    }

    /// 收集所有指标。
    pub fn collect(&self) -> Vec<MetricSample> {
        let mut samples = Vec::new();

        // Collect counters
        let counters = self.counters.read();
        for (_, counter_list) in counters.iter() {
            for counter in counter_list {
                samples.push(counter.to_sample());
            }
        }

        // Collect gauges
        let gauges = self.gauges.read();
        for (_, gauge_list) in gauges.iter() {
            for gauge in gauge_list {
                samples.push(gauge.to_sample());
            }
        }

        // Collect histograms
        let histograms = self.histograms.read();
        for (_, hist_list) in histograms.iter() {
            for hist in hist_list {
                samples.push(hist.to_sample());
            }
        }

        samples
    }

    /// 获取所有描述符。
    pub fn descriptors(&self) -> Vec<MetricDescriptor> {
        self.descriptors.read().values().cloned().collect()
    }
}

impl Default for MetricsRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_counter() {
        let counter = Counter::new(MetricName::new("requests"), "Total requests");
        counter.inc();
        counter.inc_by(5);

        assert_eq!(counter.get(), 6);
    }

    #[test]
    fn test_gauge() {
        let gauge = Gauge::new(MetricName::new("temperature"), "Current temperature");
        gauge.set(25.0);
        gauge.inc();
        gauge.dec();

        assert_eq!(gauge.get(), 25.0);
    }

    #[test]
    fn test_histogram() {
        let hist = Histogram::new(
            MetricName::new("latency"),
            "Request latency",
            vec![0.1, 0.5, 1.0],
        );

        hist.observe(0.05);
        hist.observe(0.3);
        hist.observe(1.5);

        let value = hist.get();
        assert_eq!(value.count, 3);
    }

    #[test]
    fn test_registry() {
        let registry = MetricsRegistry::new();

        let counter =
            registry.register_counter(Counter::new(MetricName::new("requests"), "Total requests"));

        counter.inc();

        let samples = registry.collect();
        assert_eq!(samples.len(), 1);
    }
}
