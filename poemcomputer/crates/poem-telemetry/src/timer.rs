//! RAII Timer 模块。
//!
//! 借鉴 Codex 的 OpenTelemetry Timer 实现。
//! 计时器在离开作用域时自动记录耗时，无需手动调用 stop。

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::metrics::MetricsCollector;

/// RAII 计时器。
///
/// 在创建时开始计时，在 Drop 时自动记录耗时。
/// 借鉴 Codex 的 OpenTelemetry Timer 模式。
pub struct Timer {
    /// 指标名称。
    name: String,
    /// 标签。
    tags: Vec<(String, String)>,
    /// 开始时间。
    start: Instant,
    /// 指标收集器引用。
    collector: Arc<MetricsCollector>,
    /// 是否已记录。
    recorded: bool,
    /// 额外标签（在记录时添加）。
    extra_tags: Vec<(String, String)>,
}

impl Timer {
    /// 创建并启动计时器。
    ///
    /// `collector` 是指标收集器；`name` 是指标名称；`tags` 是标签。
    pub fn start(
        collector: Arc<MetricsCollector>,
        name: impl Into<String>,
        tags: Vec<(String, String)>,
    ) -> Self {
        Self {
            name: name.into(),
            tags,
            start: Instant::now(),
            collector,
            recorded: false,
            extra_tags: Vec::new(),
        }
    }

    /// 创建无标签的计时器。
    pub fn start_simple(collector: Arc<MetricsCollector>, name: impl Into<String>) -> Self {
        Self::start(collector, name, Vec::new())
    }

    /// 记录耗时。
    ///
    /// `extra_tags` 是额外标签，将合并到原有标签。
    pub fn record(&mut self, extra_tags: &[(String, String)]) {
        if self.recorded {
            return;
        }
        self.recorded = true;
        let elapsed = self.start.elapsed();

        // 合并标签
        let all_tags: Vec<(String, String)> = self
            .tags
            .iter()
            .chain(self.extra_tags.iter())
            .chain(extra_tags.iter())
            .cloned()
            .collect();

        // 记录到收集器
        self.collector
            .record_timer_with_tags(&self.name, elapsed, all_tags);
    }

    /// 获取当前耗时（不记录）。
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    /// 添加额外标签。
    pub fn add_tag(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.extra_tags.push((key.into(), value.into()));
    }

    /// 获取计时器名称。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 手动停止并返回耗时（会触发记录）。
    pub fn stop(mut self) -> Duration {
        let elapsed = self.start.elapsed();
        self.record(&[]);
        elapsed
    }

    /// 停止但不记录。
    pub fn stop_without_recording(self) -> Duration {
        self.start.elapsed()
    }
}

impl Drop for Timer {
    /// 离开作用域时自动记录。
    fn drop(&mut self) {
        self.record(&[]);
    }
}

/// 计时器构建器。
///
/// 用于逐步构建计时器配置。
pub struct TimerBuilder {
    /// 指标名称。
    name: String,
    /// 标签。
    tags: Vec<(String, String)>,
    /// 指标收集器。
    collector: Arc<MetricsCollector>,
}

impl TimerBuilder {
    /// 创建构建器。
    pub fn new(collector: Arc<MetricsCollector>, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            tags: Vec::new(),
            collector,
        }
    }

    /// 添加标签。
    pub fn with_tag(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.tags.push((key.into(), value.into()));
        self
    }

    /// 添加多个标签。
    pub fn with_tags(mut self, tags: Vec<(String, String)>) -> Self {
        self.tags.extend(tags);
        self
    }

    /// 构建计时器。
    pub fn build(self) -> Timer {
        Timer::start(self.collector, self.name, self.tags)
    }
}

/// 全局计时器辅助函数。
///
/// 用于在没有 MetricsCollector 引用时快速计时。
pub struct ScopedTimer {
    /// 名称。
    name: String,
    /// 开始时间。
    start: Instant,
    /// 回调函数。
    callback: Option<Box<dyn FnOnce(&str, Duration)>>,
}

impl ScopedTimer {
    /// 创建简单的 scoped 计时器。
    ///
    /// `name` 是计时器名称；离开作用域时会打印日志。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            start: Instant::now(),
            callback: None,
        }
    }

    /// 创建带回调的 scoped 计时器。
    pub fn with_callback(
        name: impl Into<String>,
        callback: impl FnOnce(&str, Duration) + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            start: Instant::now(),
            callback: Some(Box::new(callback)),
        }
    }

    /// 获取当前耗时。
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

impl Drop for ScopedTimer {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed();
        if let Some(callback) = self.callback.take() {
            callback(&self.name, elapsed);
        } else {
            tracing::debug!("Timer {} completed in {:?}", self.name, elapsed);
        }
    }
}

/// 计时统计。
///
/// 用于多次计时的统计分析。
#[derive(Debug, Clone, Default)]
pub struct TimingStats {
    /// 总耗时。
    total: Duration,
    /// 计数。
    count: u64,
    /// 最小耗时。
    min: Option<Duration>,
    /// 最大耗时。
    max: Option<Duration>,
}

impl TimingStats {
    /// 创建空的统计。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次耗时。
    pub fn record(&mut self, duration: Duration) {
        self.total += duration;
        self.count += 1;

        self.min = Some(match self.min {
            Some(min) => min.min(duration),
            None => duration,
        });

        self.max = Some(match self.max {
            Some(max) => max.max(duration),
            None => duration,
        });
    }

    /// 获取平均耗时。
    pub fn average(&self) -> Duration {
        if self.count == 0 {
            Duration::ZERO
        } else {
            self.total / self.count as u32
        }
    }

    /// 获取总耗时。
    pub fn total(&self) -> Duration {
        self.total
    }

    /// 获取计数。
    pub fn count(&self) -> u64 {
        self.count
    }

    /// 获取最小耗时。
    pub fn min(&self) -> Option<Duration> {
        self.min
    }

    /// 获取最大耗时。
    pub fn max(&self) -> Option<Duration> {
        self.max
    }

    /// 渲染统计摘要。
    pub fn render(&self) -> String {
        format!(
            "total={:?} count={} avg={:?} min={:?} max={:?}",
            self.total,
            self.count,
            self.average(),
            self.min.unwrap_or(Duration::ZERO),
            self.max.unwrap_or(Duration::ZERO)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 Timer 自动记录。
    #[test]
    fn timer_auto_records_on_drop() {
        let collector = Arc::new(MetricsCollector::new());
        {
            let _timer = Timer::start_simple(collector.clone(), "test");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Timer 应该已经记录
        let sample = collector.get("test");
        assert!(sample.is_some());
        assert!(sample.unwrap().value >= 10_000); // >= 10ms in microseconds
    }

    /// 校验 Timer 手动停止。
    #[test]
    fn timer_manual_stop() {
        let collector = Arc::new(MetricsCollector::new());
        let timer = Timer::start_simple(collector.clone(), "manual");
        std::thread::sleep(Duration::from_millis(10));
        let elapsed = timer.stop();
        assert!(elapsed >= Duration::from_millis(10));
    }

    /// 校验 TimerBuilder。
    #[test]
    fn timer_builder() {
        let collector = Arc::new(MetricsCollector::new());
        let timer = TimerBuilder::new(collector.clone(), "builder")
            .with_tag("key1", "value1")
            .with_tag("key2", "value2")
            .build();
        assert_eq!(timer.name(), "builder");
        timer.stop();
    }

    /// 校验 ScopedTimer。
    #[test]
    fn scoped_timer() {
        let elapsed_capture = Arc::new(parking_lot::Mutex::new(Duration::ZERO));
        let capture = elapsed_capture.clone();

        {
            let _timer = ScopedTimer::with_callback("scoped", move |name, elapsed| {
                assert_eq!(name, "scoped");
                *capture.lock() = elapsed;
            });
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(*elapsed_capture.lock() >= Duration::from_millis(10));
    }

    /// 校验 TimingStats。
    #[test]
    fn timing_stats() {
        let mut stats = TimingStats::new();
        stats.record(Duration::from_millis(10));
        stats.record(Duration::from_millis(20));
        stats.record(Duration::from_millis(30));

        assert_eq!(stats.count(), 3);
        assert_eq!(stats.total(), Duration::from_millis(60));
        assert_eq!(stats.average(), Duration::from_millis(20));
        assert_eq!(stats.min(), Some(Duration::from_millis(10)));
        assert_eq!(stats.max(), Some(Duration::from_millis(30)));
    }

    /// 校验 Timer 添加标签。
    #[test]
    fn timer_add_tags() {
        let collector = Arc::new(MetricsCollector::new());
        let mut timer = Timer::start_simple(collector.clone(), "tags");
        timer.add_tag("extra", "value");
        timer.stop();
    }
}
