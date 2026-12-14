//! Prometheus 格式的指标导出器。

use crate::primitives::*;
use crate::registry::MetricsRegistry;

/// Prometheus 文本格式导出器。
pub struct PrometheusExporter {
    /// 指标注册表。
    registry: MetricsRegistry,
}

impl PrometheusExporter {
    /// 创建一个新的 Prometheus 导出器。
    pub fn new(registry: MetricsRegistry) -> Self {
        Self { registry }
    }

    /// 以 Prometheus 文本格式导出指标。
    pub fn export(&self) -> String {
        let mut output = String::new();
        let descriptors = self.registry.descriptors();
        let samples = self.registry.collect();

        for desc in &descriptors {
            // Emit HELP and TYPE lines
            output.push_str(&format!("# HELP {} {}\n", desc.name.as_str(), desc.help));
            output.push_str(&format!(
                "# TYPE {} {}\n",
                desc.name.as_str(),
                self.type_str(desc.metric_type)
            ));

            // Emit metric values
            for sample in &samples {
                if sample.name.as_str() == desc.name.as_str() {
                    output.push_str(&self.format_sample(sample));
                }
            }
        }

        output
    }

    /// 格式化单个指标样本。
    fn format_sample(&self, sample: &MetricSample) -> String {
        let labels_str = self.format_labels(&sample.labels);

        match &sample.value {
            MetricValue::Counter(v) => {
                format!("{}{} {}\n", sample.name.as_str(), labels_str, v)
            }
            MetricValue::Gauge(v) => {
                format!("{}{} {}\n", sample.name.as_str(), labels_str, v)
            }
            MetricValue::Histogram(h) => self.format_histogram(sample, h, &labels_str),
            MetricValue::Summary(s) => self.format_summary(sample, s, &labels_str),
        }
    }

    /// 格式化标签。
    fn format_labels(&self, labels: &MetricLabels) -> String {
        if labels.is_empty() {
            String::new()
        } else {
            let mut parts: Vec<String> = labels
                .iter()
                .map(|(k, v)| format!("{}=\"{}\"", k, v.replace('\\', "\\\\").replace('"', "\\\"")))
                .collect();
            parts.sort();
            format!("{{{}}}", parts.join(","))
        }
    }

    /// 格式化直方图。
    fn format_histogram(
        &self,
        sample: &MetricSample,
        hist: &HistogramValue,
        _labels_str: &str,
    ) -> String {
        let mut output = String::new();
        let name = sample.name.as_str();

        // _bucket lines
        for (i, bucket) in hist.buckets.iter().enumerate() {
            let bucket_labels =
                self.format_labels_with_extra(&sample.labels, "le", bucket.to_string());
            output.push_str(&format!(
                "{}_bucket{} {}\n",
                name, bucket_labels, hist.counts[i]
            ));
        }

        // +Inf bucket
        let inf_labels = self.format_labels_with_extra(&sample.labels, "le", "+Inf".to_string());
        output.push_str(&format!("{}_bucket{} {}\n", name, inf_labels, hist.count));

        // _sum and _count
        let labels_str = self.format_labels(&sample.labels);
        output.push_str(&format!("{}_sum{} {}\n", name, labels_str, hist.sum));
        output.push_str(&format!("{}_count{} {}\n", name, labels_str, hist.count));

        output
    }

    /// 格式化摘要。
    fn format_summary(
        &self,
        sample: &MetricSample,
        summary: &SummaryValue,
        _labels_str: &str,
    ) -> String {
        let mut output = String::new();
        let name = sample.name.as_str();

        for (quantile, value) in &summary.quantiles {
            let quantile_labels =
                self.format_labels_with_extra(&sample.labels, "quantile", quantile.to_string());
            output.push_str(&format!("{}{} {}\n", name, quantile_labels, value));
        }

        let labels_str = self.format_labels(&sample.labels);
        output.push_str(&format!("{}_sum{} {}\n", name, labels_str, summary.sum));
        output.push_str(&format!("{}_count{} {}\n", name, labels_str, summary.count));

        output
    }

    /// 格式化标签并附加一个额外的键值对。
    fn format_labels_with_extra(&self, labels: &MetricLabels, key: &str, value: String) -> String {
        let mut all_labels = labels.clone();
        all_labels.insert(key.to_string(), value);
        self.format_labels(&all_labels)
    }

    /// 获取 Prometheus 类型字符串。
    fn type_str(&self, metric_type: MetricType) -> &'static str {
        match metric_type {
            MetricType::Counter => "counter",
            MetricType::Gauge => "gauge",
            MetricType::Histogram => "histogram",
            MetricType::Summary => "summary",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Counter;

    #[test]
    fn test_prometheus_export() {
        let registry = MetricsRegistry::new();

        let counter = registry.register_counter(Counter::new(
            MetricName::new("requests_total"),
            "Total number of requests",
        ));
        counter.inc_by(42);

        let mut labels = MetricLabels::new();
        labels.insert("method".to_string(), "GET".to_string());
        let counter2 = registry.register_counter(
            Counter::new(
                MetricName::new("requests_total"),
                "Total number of requests",
            )
            .with_labels(labels),
        );
        counter2.inc();

        let exporter = PrometheusExporter::new(registry);
        let output = exporter.export();

        assert!(output.contains("requests_total 42"));
        assert!(output.contains("requests_total{method=\"GET\"} 1"));
    }
}
