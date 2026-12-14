//! OTLP/HTTP JSON 指标批量导出。

use crate::runtime_metrics;
use poem_metrics::{MetricSample, MetricValue};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// OTLP 导出配置。
#[derive(Debug, Clone)]
pub struct OtlpExporterConfig {
    pub endpoint: String,
    pub interval: Duration,
    pub timeout: Duration,
    pub queue_capacity: usize,
    pub headers: BTreeMap<String, String>,
    pub resource_attributes: BTreeMap<String, String>,
}

impl OtlpExporterConfig {
    pub fn new(endpoint: impl Into<String>) -> Self {
        let mut resource_attributes = BTreeMap::new();
        resource_attributes.insert("service.name".to_string(), "poemai".to_string());
        resource_attributes.insert(
            "service.version".to_string(),
            env!("CARGO_PKG_VERSION").to_string(),
        );
        Self {
            endpoint: endpoint.into(),
            interval: Duration::from_secs(15),
            timeout: Duration::from_secs(10),
            queue_capacity: 8,
            headers: BTreeMap::new(),
            resource_attributes,
        }
    }
}

/// OTLP exporter 错误。
///
/// 错误码占用 poem-telemetry OTLP exporter 子范围 0xP0013021–0xP0013025；
/// `error_code()` 返回稳定字符串。
#[derive(Debug, thiserror::Error)]
pub enum OtlpExporterError {
    #[error("[0xP0013021] invalid OTLP endpoint: {0}")]
    InvalidEndpoint(String),
    #[error("[0xP0013022] invalid OTLP exporter configuration: {0}")]
    InvalidConfig(String),
    #[error("[0xP0013023] OTLP export trigger queue is full")]
    QueueFull,
    #[error("[0xP0013024] OTLP exporter is stopped")]
    Stopped,
    #[error("[0xP0013025] failed to spawn OTLP exporter: {0}")]
    Spawn(#[source] std::io::Error),
}

impl OtlpExporterError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidEndpoint(_) => "0xP0013021",
            Self::InvalidConfig(_) => "0xP0013022",
            Self::QueueFull => "0xP0013023",
            Self::Stopped => "0xP0013024",
            Self::Spawn(_) => "0xP0013025",
        }
    }
}

/// 导出器运行统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtlpExporterStats {
    pub successful_exports: u64,
    pub failed_exports: u64,
    pub dropped_triggers: u64,
    pub last_error: Option<String>,
}

enum Command {
    Export,
    Shutdown,
}

struct SharedStats {
    successful: AtomicU64,
    failed: AtomicU64,
    dropped: AtomicU64,
    last_error: Mutex<Option<String>>,
}

/// 有界、周期刷新且失败隔离的 OTLP/HTTP exporter。
pub struct OtlpMetricsExporter {
    sender: SyncSender<Command>,
    stats: Arc<SharedStats>,
    worker: Option<JoinHandle<()>>,
}

impl OtlpMetricsExporter {
    pub fn start(config: OtlpExporterConfig) -> Result<Self, OtlpExporterError> {
        validate_config(&config)?;
        let client = reqwest::blocking::Client::builder()
            .timeout(config.timeout)
            .build()
            .map_err(|error| OtlpExporterError::InvalidConfig(error.to_string()))?;
        let (sender, receiver) = sync_channel(config.queue_capacity);
        let stats = Arc::new(SharedStats {
            successful: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            last_error: Mutex::new(None),
        });
        let worker_stats = Arc::clone(&stats);
        let worker = std::thread::Builder::new()
            .name("poem-otlp-metrics".to_string())
            .spawn(move || run_worker(config, client, receiver, worker_stats))
            .map_err(OtlpExporterError::Spawn)?;
        Ok(Self {
            sender,
            stats,
            worker: Some(worker),
        })
    }

    pub fn request_export(&self) -> Result<(), OtlpExporterError> {
        match self.sender.try_send(Command::Export) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.stats.dropped.fetch_add(1, Ordering::Relaxed);
                Err(OtlpExporterError::QueueFull)
            }
            Err(TrySendError::Disconnected(_)) => Err(OtlpExporterError::Stopped),
        }
    }

    pub fn stats(&self) -> OtlpExporterStats {
        OtlpExporterStats {
            successful_exports: self.stats.successful.load(Ordering::Relaxed),
            failed_exports: self.stats.failed.load(Ordering::Relaxed),
            dropped_triggers: self.stats.dropped.load(Ordering::Relaxed),
            last_error: self
                .stats
                .last_error
                .lock()
                .ok()
                .and_then(|value| value.clone()),
        }
    }
}

impl Drop for OtlpMetricsExporter {
    fn drop(&mut self) {
        let _ = self.sender.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn validate_config(config: &OtlpExporterConfig) -> Result<(), OtlpExporterError> {
    let url = reqwest::Url::parse(&config.endpoint)
        .map_err(|error| OtlpExporterError::InvalidEndpoint(error.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(OtlpExporterError::InvalidEndpoint(
            "only http and https are supported".to_string(),
        ));
    }
    if config.queue_capacity == 0 || config.interval.is_zero() || config.timeout.is_zero() {
        return Err(OtlpExporterError::InvalidConfig(
            "capacity, interval and timeout must be positive".to_string(),
        ));
    }
    for (key, value) in &config.resource_attributes {
        if key.is_empty() || key.len() > 128 || value.len() > 1024 {
            return Err(OtlpExporterError::InvalidConfig(
                "resource attribute exceeds limits".to_string(),
            ));
        }
    }
    Ok(())
}

fn run_worker(
    config: OtlpExporterConfig,
    client: reqwest::blocking::Client,
    receiver: Receiver<Command>,
    stats: Arc<SharedStats>,
) {
    loop {
        match receiver.recv_timeout(config.interval) {
            Ok(Command::Shutdown) => break,
            Ok(Command::Export) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                export(&config, &client, &stats)
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn export(config: &OtlpExporterConfig, client: &reqwest::blocking::Client, stats: &SharedStats) {
    let payload = build_payload(
        runtime_metrics().snapshot_samples(),
        &config.resource_attributes,
    );
    let mut request = client
        .post(&config.endpoint)
        .header("content-type", "application/json")
        .json(&payload);
    for (key, value) in &config.headers {
        request = request.header(key, value);
    }
    let result = request
        .send()
        .and_then(|response| response.error_for_status());
    match result {
        Ok(_) => {
            stats.successful.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut error) = stats.last_error.lock() {
                *error = None;
            }
        }
        Err(error) => {
            stats.failed.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut last) = stats.last_error.lock() {
                *last = Some(error.to_string());
            }
        }
    }
}

fn build_payload(
    samples: Vec<MetricSample>,
    resource_attributes: &BTreeMap<String, String>,
) -> Value {
    let mut grouped: BTreeMap<String, (u8, Vec<Value>)> = BTreeMap::new();
    for sample in samples {
        let attributes = attributes(sample.labels.iter());
        let time = (sample.timestamp.max(0) as u64 * 1_000_000).to_string();
        let (kind, point) = match sample.value {
            MetricValue::Counter(value) => (
                0,
                json!({"attributes": attributes, "timeUnixNano": time, "asInt": value.to_string()}),
            ),
            MetricValue::Gauge(value) => (
                1,
                json!({"attributes": attributes, "timeUnixNano": time, "asDouble": value}),
            ),
            MetricValue::Histogram(value) => {
                let mut previous = 0_u64;
                let bucket_counts = value
                    .counts
                    .into_iter()
                    .map(|count| {
                        let delta = count.saturating_sub(previous);
                        previous = count;
                        delta.to_string()
                    })
                    .collect::<Vec<_>>();
                (
                    2,
                    json!({"attributes": attributes, "timeUnixNano": time, "count": value.count.to_string(), "sum": value.sum, "explicitBounds": value.buckets, "bucketCounts": bucket_counts}),
                )
            }
            MetricValue::Summary(_) => continue,
        };
        grouped
            .entry(sample.name.0)
            .or_insert_with(|| (kind, Vec::new()))
            .1
            .push(point);
    }
    let metrics = grouped.into_iter().map(|(name, (kind, points))| match kind {
        0 => json!({"name": name, "sum": {"aggregationTemporality": 2, "isMonotonic": true, "dataPoints": points}}),
        1 => json!({"name": name, "gauge": {"dataPoints": points}}),
        _ => json!({"name": name, "histogram": {"aggregationTemporality": 2, "dataPoints": points}}),
    }).collect::<Vec<_>>();
    json!({"resourceMetrics": [{"resource": {"attributes": attributes(resource_attributes.iter())}, "scopeMetrics": [{"scope": {"name": "poem-telemetry", "version": env!("CARGO_PKG_VERSION")}, "metrics": metrics}]}]})
}

fn attributes<'a>(labels: impl Iterator<Item = (&'a String, &'a String)>) -> Vec<Value> {
    let mut entries = labels.collect::<Vec<_>>();
    entries.sort_by(|left, right| left.0.cmp(right.0));
    entries
        .into_iter()
        .map(|(key, value)| json!({"key": key, "value": {"stringValue": value}}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn payload_is_standard_otlp_json_shape() {
        let payload = build_payload(
            runtime_metrics().snapshot_samples(),
            &OtlpExporterConfig::new("http://127.0.0.1:4318/v1/metrics").resource_attributes,
        );
        assert!(
            payload["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|metric| metric["name"] == "poem_query_total")
        );
    }

    #[test]
    fn rejects_invalid_queue_capacity() {
        let mut config = OtlpExporterConfig::new("http://127.0.0.1:4318/v1/metrics");
        config.queue_capacity = 0;
        assert!(matches!(
            OtlpMetricsExporter::start(config),
            Err(OtlpExporterError::InvalidConfig(_))
        ));
    }

    #[test]
    fn exports_otlp_json_to_loopback_collector() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // A single TCP read is not guaranteed to contain the HTTP body. Read the
            // complete request according to Content-Length before validating the OTLP
            // payload; this keeps the collector test deterministic on Windows/CI.
            let mut request_bytes = Vec::with_capacity(64 * 1024);
            let mut chunk = [0_u8; 8 * 1024];
            let body_end = loop {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break request_bytes.len();
                }
                request_bytes.extend_from_slice(&chunk[..read]);
                let Some(header_end) = request_bytes
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .map(|position| position + 4)
                else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&request_bytes[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        line.split_once(':').and_then(|(name, value)| {
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                    })
                    .unwrap_or(0);
                if request_bytes.len() >= header_end + content_length {
                    break header_end + content_length;
                }
            };
            let request = String::from_utf8_lossy(&request_bytes[..body_end]);
            assert!(request.starts_with("POST /v1/metrics HTTP/1.1"));
            assert!(request.contains("resourceMetrics"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        let mut config = OtlpExporterConfig::new(format!("http://{address}/v1/metrics"));
        config.interval = Duration::from_secs(60);
        let exporter = OtlpMetricsExporter::start(config).unwrap();
        exporter.request_export().unwrap();
        for _ in 0..100 {
            if exporter.stats().successful_exports == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(exporter.stats().successful_exports, 1);
        server.join().unwrap();
    }
}
