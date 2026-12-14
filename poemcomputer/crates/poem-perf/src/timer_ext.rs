//! 扩展计时器模块。
//!
//! 提供更多计时功能：分段计时、累计计时、异步计时。

use poem_i18n::t_with_params;
use std::time::{Duration, Instant};

/// 分段计时器。
///
/// 支持多个分段的计时。
pub struct SegmentTimer {
    /// 计时器名称。
    name: String,
    /// 分段名称和耗时。
    segments: Vec<(String, Duration)>,
    /// 当前分段开始时间。
    current_start: Instant,
    /// 当前分段名称。
    current_segment: Option<String>,
    /// 总开始时间。
    total_start: Instant,
}

impl SegmentTimer {
    /// 创建分段计时器。
    ///
    /// `name` 是计时器名称。
    pub fn new(name: impl Into<String>) -> Self {
        let now = Instant::now();
        Self {
            name: name.into(),
            segments: Vec::new(),
            current_start: now,
            current_segment: None,
            total_start: now,
        }
    }

    /// 开始新分段。
    ///
    /// `segment_name` 是分段名称。
    pub fn start_segment(&mut self, segment_name: impl Into<String>) {
        // 结束当前分段
        if let Some(name) = self.current_segment.take() {
            let elapsed = self.current_start.elapsed();
            self.segments.push((name, elapsed));
        }
        self.current_segment = Some(segment_name.into());
        self.current_start = Instant::now();
    }

    /// 结束当前分段。
    pub fn end_segment(&mut self) {
        if let Some(name) = self.current_segment.take() {
            let elapsed = self.current_start.elapsed();
            self.segments.push((name, elapsed));
        }
    }

    /// 获取总耗时。
    pub fn total_elapsed(&self) -> Duration {
        self.total_start.elapsed()
    }

    /// 获取所有分段。
    pub fn segments(&self) -> &[(String, Duration)] {
        &self.segments
    }

    /// 渲染分段计时报告。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push(t_with_params("perf.timerName", &[("name", &self.name)]));
        let total = self.total_elapsed();
        lines.push(t_with_params(
            "perf.totalDuration",
            &[("duration", &format!("{:?}", total))],
        ));
        for (name, duration) in &self.segments {
            let percent = if total.as_nanos() > 0 {
                duration.as_nanos() as f64 / total.as_nanos() as f64 * 100.0
            } else {
                0.0
            };
            lines.push(format!("  {}: {:?} ({:.1}%)", name, duration, percent));
        }
        lines.join("\n")
    }
}

/// 累计计时器。
///
/// 支持多次计时的累计。
pub struct CumulativeTimer {
    /// 计时器名称。
    name: String,
    /// 累计耗时。
    total_duration: Duration,
    /// 调用次数。
    call_count: u64,
    /// 最小耗时。
    min_duration: Duration,
    /// 最大耗时。
    max_duration: Duration,
}

impl CumulativeTimer {
    /// 创建累计计时器。
    ///
    /// `name` 是计时器名称。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            total_duration: Duration::ZERO,
            call_count: 0,
            min_duration: Duration::MAX,
            max_duration: Duration::ZERO,
        }
    }

    /// 记录一次耗时。
    ///
    /// `duration` 是本次耗时。
    pub fn record(&mut self, duration: Duration) {
        self.total_duration += duration;
        self.call_count += 1;
        if duration < self.min_duration {
            self.min_duration = duration;
        }
        if duration > self.max_duration {
            self.max_duration = duration;
        }
    }

    /// 获取平均耗时。
    pub fn average(&self) -> Duration {
        if self.call_count > 0 {
            self.total_duration / self.call_count as u32
        } else {
            Duration::ZERO
        }
    }

    /// 获取调用次数。
    pub fn call_count(&self) -> u64 {
        self.call_count
    }

    /// 获取总耗时。
    pub fn total(&self) -> Duration {
        self.total_duration
    }

    /// 渲染累计计时报告。
    pub fn render(&self) -> String {
        format!(
            "{}: total={:?} calls={} avg={:?} min={:?} max={:?}",
            self.name,
            self.total_duration,
            self.call_count,
            self.average(),
            if self.call_count > 0 {
                self.min_duration
            } else {
                Duration::ZERO
            },
            self.max_duration
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验分段计时器。
    #[test]
    fn segment_timer() {
        let mut timer = SegmentTimer::new("test");
        timer.start_segment("init");
        std::thread::sleep(Duration::from_millis(10));
        timer.start_segment("process");
        std::thread::sleep(Duration::from_millis(10));
        timer.end_segment();
        assert_eq!(timer.segments().len(), 2);
        assert!(timer.total_elapsed() >= Duration::from_millis(20));
    }

    /// 校验累计计时器。
    #[test]
    fn cumulative_timer() {
        let mut timer = CumulativeTimer::new("test");
        timer.record(Duration::from_millis(10));
        timer.record(Duration::from_millis(20));
        timer.record(Duration::from_millis(30));
        assert_eq!(timer.call_count(), 3);
        assert_eq!(timer.total(), Duration::from_millis(60));
        assert_eq!(timer.average(), Duration::from_millis(20));
    }

    /// 校验分段计时器渲染。
    #[test]
    fn segment_timer_render() {
        let mut timer = SegmentTimer::new("test");
        timer.start_segment("a");
        timer.end_segment();
        let rendered = timer.render();
        assert!(rendered.contains("test"));
        assert!(rendered.contains("a:"));
    }

    /// 校验累计计时器渲染。
    #[test]
    fn cumulative_timer_render() {
        let mut timer = CumulativeTimer::new("test");
        timer.record(Duration::from_millis(10));
        let rendered = timer.render();
        assert!(rendered.contains("test:"));
        assert!(rendered.contains("calls=1"));
    }
}
