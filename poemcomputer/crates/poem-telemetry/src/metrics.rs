//! 指标统计模块。
//!
//! 启动耗时、请求耗时、工具执行耗时等指标统计。
//! 借鉴 Codex 的 OpenTelemetry Metrics 实现。

use poem_i18n::t_with_params;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn lock_recover<'a, T>(lock: &'a Mutex<T>, component: &'static str) -> MutexGuard<'a, T> {
    lock.lock().unwrap_or_else(|poisoned| {
        tracing::error!(component, "recovering poisoned metrics lock");
        poisoned.into_inner()
    })
}

/// 指标类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetricType {
    /// 计数器（单调递增）。
    Counter,
    /// 计时器（耗时）。
    Timer,
    /// 仪表盘（瞬时值）。
    Gauge,
    /// 直方图（分布统计）。
    Histogram,
}

/// 直方图边界（毫秒）。
///
/// 借鉴 Codex 的边界配置，提供低耗时区域的高分辨率。
pub const HISTOGRAM_BOUNDARIES_MS: &[u64] = &[
    0, 5, 10, 25, 50, 75, 100, 250, 500, 750, 1000, 2500, 5000, 7500, 10000,
];

/// 直方图统计。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistogramStats {
    /// 各桶计数。
    buckets: Vec<u64>,
    /// 总计数。
    count: u64,
    /// 总值（用于计算平均）。
    sum: u64,
}

impl HistogramStats {
    /// 创建空的直方图统计。
    pub fn new() -> Self {
        Self {
            buckets: vec![0; HISTOGRAM_BOUNDARIES_MS.len() + 1],
            count: 0,
            sum: 0,
        }
    }

    /// 记录一个值。
    ///
    /// `value_ms` 是毫秒值。
    pub fn record(&mut self, value_ms: u64) {
        // 找到对应的桶
        let bucket_idx = HISTOGRAM_BOUNDARIES_MS
            .iter()
            .position(|&b| value_ms <= b)
            .unwrap_or(HISTOGRAM_BOUNDARIES_MS.len());

        self.buckets[bucket_idx] = self.buckets[bucket_idx].saturating_add(1);
        self.count = self.count.saturating_add(1);
        self.sum = self.sum.saturating_add(value_ms);
    }

    /// 获取平均值。
    pub fn average(&self) -> u64 {
        if self.count == 0 {
            0
        } else {
            self.sum / self.count
        }
    }

    /// 获取桶计数。
    pub fn buckets(&self) -> &[u64] {
        &self.buckets
    }

    /// 获取总计数。
    pub fn count(&self) -> u64 {
        self.count
    }

    /// 估算百分位数。
    ///
    /// `p` 是百分位数（0-100）。
    pub fn percentile(&self, p: u64) -> u64 {
        if self.count == 0 {
            return 0;
        }

        let target = ((self.count as u128 * p.min(100) as u128 / 100) as u64).max(1);
        let mut cumulative = 0u64;

        for (i, &bucket_count) in self.buckets.iter().enumerate() {
            cumulative = cumulative.saturating_add(bucket_count);
            if cumulative >= target {
                // 返回桶边界值
                return if i < HISTOGRAM_BOUNDARIES_MS.len() {
                    HISTOGRAM_BOUNDARIES_MS[i]
                } else {
                    // 超出最大边界，估算为最大边界的 2 倍
                    HISTOGRAM_BOUNDARIES_MS[HISTOGRAM_BOUNDARIES_MS.len() - 1] * 2
                };
            }
        }

        HISTOGRAM_BOUNDARIES_MS[HISTOGRAM_BOUNDARIES_MS.len() - 1]
    }

    /// 渲染直方图摘要。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("count={}, avg={}ms", self.count, self.average()));

        for (i, &count) in self.buckets.iter().enumerate() {
            let boundary = if i < HISTOGRAM_BOUNDARIES_MS.len() {
                HISTOGRAM_BOUNDARIES_MS[i]
            } else {
                u64::MAX
            };
            lines.push(format!("  <{}ms: {}", boundary, count));
        }

        lines.join("\n")
    }
}

/// 指标样本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricSample {
    /// 指标名称。
    pub name: String,
    /// 指标类型。
    pub metric_type: MetricType,
    /// 值（计数器为累计值，计时器为微秒，仪表盘为瞬时值）。
    pub value: u64,
    /// 标签。
    pub labels: BTreeMap<String, String>,
    /// 时间戳。
    pub timestamp_ms: u64,
}

/// 指标收集器。
///
/// 线程安全的指标收集器，支持计数器、计时器、仪表盘和直方图。
pub struct MetricsCollector {
    /// 指标存储。
    metrics: Mutex<BTreeMap<String, MetricSample>>,
    /// 直方图存储。
    histograms: Mutex<BTreeMap<String, HistogramStats>>,
    /// 启动时间。
    start_time: Instant,
}

impl MetricsCollector {
    /// 创建指标收集器。
    pub fn new() -> Self {
        Self {
            metrics: Mutex::new(BTreeMap::new()),
            histograms: Mutex::new(BTreeMap::new()),
            start_time: Instant::now(),
        }
    }

    /// 递增计数器。
    ///
    /// `name` 是指标名称；`value` 是递增值。
    pub fn increment_counter(&self, name: &str, value: u64) {
        let mut metrics = lock_recover(&self.metrics, "metrics.samples");
        let entry = metrics.entry(name.to_string()).or_insert(MetricSample {
            name: name.to_string(),
            metric_type: MetricType::Counter,
            value: 0,
            labels: BTreeMap::new(),
            timestamp_ms: self.start_time.elapsed().as_millis() as u64,
        });
        entry.value = entry.value.saturating_add(value);
        entry.timestamp_ms = self.start_time.elapsed().as_millis() as u64;
    }

    /// 记录计时器值。
    ///
    /// `name` 是指标名称；`duration` 是耗时。
    pub fn record_timer(&self, name: &str, duration: Duration) {
        let mut metrics = lock_recover(&self.metrics, "metrics.samples");
        metrics.insert(
            name.to_string(),
            MetricSample {
                name: name.to_string(),
                metric_type: MetricType::Timer,
                value: duration.as_micros() as u64,
                labels: BTreeMap::new(),
                timestamp_ms: self.start_time.elapsed().as_millis() as u64,
            },
        );
    }

    /// 记录计时器值（带标签）。
    ///
    /// `name` 是指标名称；`duration` 是耗时；`tags` 是标签。
    pub fn record_timer_with_tags(
        &self,
        name: &str,
        duration: Duration,
        tags: Vec<(String, String)>,
    ) {
        let mut metrics = lock_recover(&self.metrics, "metrics.samples");
        let labels: BTreeMap<String, String> = tags.into_iter().collect();
        metrics.insert(
            name.to_string(),
            MetricSample {
                name: name.to_string(),
                metric_type: MetricType::Timer,
                value: duration.as_micros() as u64,
                labels,
                timestamp_ms: self.start_time.elapsed().as_millis() as u64,
            },
        );
    }

    /// 设置仪表盘值。
    ///
    /// `name` 是指标名称；`value` 是瞬时值。
    pub fn set_gauge(&self, name: &str, value: u64) {
        let mut metrics = lock_recover(&self.metrics, "metrics.samples");
        metrics.insert(
            name.to_string(),
            MetricSample {
                name: name.to_string(),
                metric_type: MetricType::Gauge,
                value,
                labels: BTreeMap::new(),
                timestamp_ms: self.start_time.elapsed().as_millis() as u64,
            },
        );
    }

    /// 记录直方图值。
    ///
    /// `name` 是指标名称；`value_ms` 是毫秒值。
    pub fn record_histogram(&self, name: &str, value_ms: u64) {
        let mut histograms = lock_recover(&self.histograms, "metrics.histograms");
        let entry = histograms
            .entry(name.to_string())
            .or_insert_with(HistogramStats::new);
        entry.record(value_ms);
    }

    /// 获取直方图统计。
    pub fn get_histogram(&self, name: &str) -> Option<HistogramStats> {
        let histograms = lock_recover(&self.histograms, "metrics.histograms");
        histograms.get(name).cloned()
    }

    /// 获取指标快照。
    pub fn snapshot(&self) -> Vec<MetricSample> {
        let metrics = lock_recover(&self.metrics, "metrics.samples");
        metrics.values().cloned().collect()
    }

    /// 获取指定指标的值。
    pub fn get(&self, name: &str) -> Option<MetricSample> {
        let metrics = lock_recover(&self.metrics, "metrics.samples");
        metrics.get(name).cloned()
    }

    /// 渲染指标摘要。
    pub fn render_summary(&self) -> String {
        let metrics = lock_recover(&self.metrics, "metrics.samples");
        let histograms = lock_recover(&self.histograms, "metrics.histograms");
        let mut lines = Vec::new();
        lines.push(t_with_params(
            "telemetry.metricsTotal",
            &[("count", &metrics.len().to_string())],
        ));
        for sample in metrics.values() {
            let unit = match sample.metric_type {
                MetricType::Counter => "",
                MetricType::Timer => "us",
                MetricType::Gauge => "",
                MetricType::Histogram => "ms",
            };
            lines.push(format!("  {}: {}{}", sample.name, sample.value, unit));
        }
        if !histograms.is_empty() {
            lines.push(t_with_params(
                "telemetry.histogramsTotal",
                &[("count", &histograms.len().to_string())],
            ));
            for (name, stats) in histograms.iter() {
                lines.push(format!(
                    "  {}: count={}, avg={}ms",
                    name,
                    stats.count(),
                    stats.average()
                ));
            }
        }
        lines.join("\n")
    }
}

impl Default for MetricsCollector {
    fn default() -> Self {
        Self::new()
    }
}

/// 计时上下文。
///
/// 自动记录代码块的执行时间。
pub struct TimingContext<'a> {
    /// 指标名称。
    name: String,
    /// 开始时间。
    start: Instant,
    /// 指标收集器引用。
    collector: &'a MetricsCollector,
}

impl<'a> TimingContext<'a> {
    /// 创建计时上下文。
    ///
    /// `collector` 是指标收集器；`name` 是指标名称。
    pub fn start(collector: &'a MetricsCollector, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            start: Instant::now(),
            collector,
        }
    }

    /// 停止计时并记录。
    pub fn stop(self) -> Duration {
        let elapsed = self.start.elapsed();
        self.collector.record_timer(&self.name, elapsed);
        elapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// 校验计数器递增。
    #[test]
    fn counter_increment() {
        let collector = MetricsCollector::new();
        collector.increment_counter("requests", 1);
        collector.increment_counter("requests", 2);
        let sample = collector.get("requests").unwrap();
        assert_eq!(sample.value, 3);
        assert_eq!(sample.metric_type, MetricType::Counter);
    }

    /// 校验计时器记录。
    #[test]
    fn timer_recording() {
        let collector = MetricsCollector::new();
        collector.record_timer("latency", Duration::from_millis(100));
        let sample = collector.get("latency").unwrap();
        assert_eq!(sample.value, 100_000); // 100ms = 100,000us
        assert_eq!(sample.metric_type, MetricType::Timer);
    }

    /// 校验计时器带标签。
    #[test]
    fn timer_with_tags() {
        let collector = MetricsCollector::new();
        collector.record_timer_with_tags(
            "api_call",
            Duration::from_millis(50),
            vec![("endpoint".to_string(), "/api/v1".to_string())],
        );
        let sample = collector.get("api_call").unwrap();
        assert_eq!(sample.value, 50_000);
        assert_eq!(sample.labels.get("endpoint"), Some(&"/api/v1".to_string()));
    }

    /// 校验仪表盘设置。
    #[test]
    fn gauge_setting() {
        let collector = MetricsCollector::new();
        collector.set_gauge("memory", 1024);
        let sample = collector.get("memory").unwrap();
        assert_eq!(sample.value, 1024);
        assert_eq!(sample.metric_type, MetricType::Gauge);
    }

    /// 校验直方图记录。
    #[test]
    fn histogram_recording() {
        let collector = MetricsCollector::new();
        collector.record_histogram("response_time", 50);
        collector.record_histogram("response_time", 100);
        collector.record_histogram("response_time", 200);

        let stats = collector.get_histogram("response_time").unwrap();
        assert_eq!(stats.count(), 3);
        assert_eq!(stats.average(), 116); // (50 + 100 + 200) / 3
    }

    /// 校验直方图百分位数。
    #[test]
    fn histogram_percentile() {
        let mut stats = HistogramStats::new();
        for i in 1..=100 {
            stats.record(i);
        }
        assert_eq!(stats.percentile(50), 50);
        assert_eq!(stats.percentile(95), 100);
    }

    /// 校验指标快照。
    #[test]
    fn metrics_snapshot() {
        let collector = MetricsCollector::new();
        collector.increment_counter("a", 1);
        collector.increment_counter("b", 2);
        let snapshot = collector.snapshot();
        assert_eq!(snapshot.len(), 2);
    }

    /// 校验指标摘要渲染。
    #[test]
    fn metrics_summary_render() {
        let collector = MetricsCollector::new();
        collector.increment_counter("requests", 10);
        collector.record_timer("latency", Duration::from_millis(50));
        collector.record_histogram("response_time", 100);
        let summary = collector.render_summary();
        assert!(summary.contains("requests: 10"));
        assert!(summary.contains("latency:"));
        assert!(summary.contains("count=1"));
    }

    #[test]
    fn metrics_recover_poisoned_locks_and_saturate_counters() {
        let collector = MetricsCollector::new();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _metrics = collector.metrics.lock().expect("initial metrics lock");
            panic!("poison metrics");
        }));
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _histograms = collector
                .histograms
                .lock()
                .expect("initial histograms lock");
            panic!("poison histograms");
        }));

        collector.increment_counter("requests", u64::MAX);
        collector.increment_counter("requests", 1);
        collector.record_histogram("latency", u64::MAX);
        collector.record_histogram("latency", 1);
        assert_eq!(collector.get("requests").unwrap().value, u64::MAX);
        assert_eq!(collector.get_histogram("latency").unwrap().count(), 2);
    }

    #[test]
    fn timing_context_records_through_lifetime_bound_reference() {
        let collector = MetricsCollector::new();
        let elapsed = TimingContext::start(&collector, "scoped").stop();
        assert!(collector.get("scoped").is_some());
        assert!(elapsed <= Duration::from_secs(1));
    }
}
