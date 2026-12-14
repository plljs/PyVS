//! PoemAI 性能基准与优化边界。
//!
//! 本 crate 覆盖 startup、first token、grep、tui frame、memory 的基准测试、
//! 计时工具、回归检测和性能报告生成。
//!
//! ## 模块概述
//!
//! - [`benchmark`] - 基准测试框架
//! - [`timer_ext`] - 扩展计时器

pub mod benchmark;
pub mod timer_ext;

use std::time::{Duration, Instant};

/// 性能指标名称。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PerfMetric {
    /// 启动耗时。
    Startup,
    /// 首 token 耗时。
    FirstToken,
    /// Grep 耗时。
    Grep,
    /// TUI 帧耗时。
    TuiFrame,
    /// 内存占用（字节）。
    Memory,
    /// 工具执行耗时。
    ToolExecution,
    /// 会话加载耗时。
    SessionLoad,
    /// 配置解析耗时。
    ConfigParse,
}

impl PerfMetric {
    /// 返回指标名称。
    pub fn name(&self) -> &'static str {
        match self {
            PerfMetric::Startup => "startup",
            PerfMetric::FirstToken => "first_token",
            PerfMetric::Grep => "grep",
            PerfMetric::TuiFrame => "tui_frame",
            PerfMetric::Memory => "memory",
            PerfMetric::ToolExecution => "tool_execution",
            PerfMetric::SessionLoad => "session_load",
            PerfMetric::ConfigParse => "config_parse",
        }
    }

    /// 返回默认预算。
    pub fn default_budget(&self) -> Duration {
        match self {
            PerfMetric::Startup => Duration::from_millis(500),
            PerfMetric::FirstToken => Duration::from_millis(2000),
            PerfMetric::Grep => Duration::from_millis(100),
            PerfMetric::TuiFrame => Duration::from_millis(16),
            PerfMetric::Memory => Duration::from_millis(0), // 特殊处理
            PerfMetric::ToolExecution => Duration::from_millis(5000),
            PerfMetric::SessionLoad => Duration::from_millis(200),
            PerfMetric::ConfigParse => Duration::from_millis(50),
        }
    }
}

/// 性能样本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerfSample {
    /// 指标。
    pub metric: PerfMetric,
    /// 实际耗时。
    pub elapsed: Duration,
    /// 预算耗时。
    pub budget: Duration,
    /// 迭代次数。
    pub iterations: u32,
}

impl PerfSample {
    /// 创建性能样本。
    ///
    /// `metric` 是指标；`elapsed` 是实际值；`budget` 是预算。
    pub fn new(metric: PerfMetric, elapsed: Duration, budget: Duration) -> Self {
        Self {
            metric,
            elapsed,
            budget,
            iterations: 1,
        }
    }

    /// 创建多次迭代的性能样本。
    ///
    /// `metric` 是指标；`elapsed` 是总耗时；`iterations` 是迭代次数；`budget` 是单次预算。
    pub fn with_iterations(
        metric: PerfMetric,
        elapsed: Duration,
        iterations: u32,
        budget: Duration,
    ) -> Self {
        Self {
            metric,
            elapsed,
            budget,
            iterations,
        }
    }

    /// 判断是否满足预算。
    pub fn within_budget(&self) -> bool {
        if self.iterations > 1 {
            let avg = self.elapsed / self.iterations;
            avg <= self.budget
        } else {
            self.elapsed <= self.budget
        }
    }

    /// 获取平均耗时。
    pub fn average(&self) -> Duration {
        if self.iterations > 0 {
            self.elapsed / self.iterations
        } else {
            Duration::ZERO
        }
    }

    /// 获取预算使用百分比。
    pub fn budget_usage_percent(&self) -> f64 {
        if self.budget.is_zero() {
            return 0.0;
        }
        let avg = self.average();
        avg.as_secs_f64() / self.budget.as_secs_f64() * 100.0
    }
}

/// 性能回归检测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegressionResult {
    /// 指标名称。
    pub metric: PerfMetric,
    /// 基线耗时。
    pub baseline: Duration,
    /// 当前耗时。
    pub current: Duration,
    /// 回归百分比。
    pub regression_percent: i64,
    /// 是否回归。
    pub is_regression: bool,
}

/// 性能报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerfReport {
    /// 样本集合。
    pub samples: Vec<PerfSample>,
}

impl PerfReport {
    /// 创建性能报告。
    pub fn new(samples: Vec<PerfSample>) -> Self {
        Self { samples }
    }

    /// 判断全部样本是否通过。
    pub fn passed(&self) -> bool {
        self.samples.iter().all(PerfSample::within_budget)
    }

    /// 获取失败的样本。
    pub fn failures(&self) -> Vec<&PerfSample> {
        self.samples.iter().filter(|s| !s.within_budget()).collect()
    }

    /// 检测回归。
    ///
    /// `baselines` 是基线耗时映射；`threshold_percent` 是回归阈值百分比。
    /// 返回回归检测结果。
    pub fn detect_regressions(
        &self,
        baselines: &[(PerfMetric, Duration)],
        threshold_percent: i64,
    ) -> Vec<RegressionResult> {
        let mut results = Vec::new();
        for (metric, baseline) in baselines {
            if let Some(sample) = self.samples.iter().find(|s| s.metric == *metric) {
                let current = sample.average();
                let baseline_ns = baseline.as_nanos() as i64;
                let current_ns = current.as_nanos() as i64;
                let regression_percent = if baseline_ns > 0 {
                    ((current_ns - baseline_ns) * 100) / baseline_ns
                } else {
                    0
                };
                results.push(RegressionResult {
                    metric: *metric,
                    baseline: *baseline,
                    current,
                    regression_percent,
                    is_regression: regression_percent > threshold_percent,
                });
            }
        }
        results
    }

    /// 渲染稳定摘要。
    pub fn render_summary(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "Performance Report ({} samples)",
            self.samples.len()
        ));
        lines.push(String::new());
        for sample in &self.samples {
            let status = if sample.within_budget() { "ok" } else { "slow" };
            let avg = sample.average();
            lines.push(format!(
                "  {}: {:?} / {:?} ({:.1}%) [{}]",
                sample.metric.name(),
                avg,
                sample.budget,
                sample.budget_usage_percent(),
                status,
            ));
        }
        if !self.passed() {
            lines.push(String::new());
            lines.push(format!("FAILURES: {}", self.failures().len()));
        }
        lines.join("\n")
    }
}

/// 计时器。
///
/// 用于测量代码块的执行时间。
pub struct Timer {
    start: Instant,
    _name: String,
}

impl Timer {
    /// 创建并启动计时器。
    ///
    /// `name` 是计时器名称。
    pub fn start(name: impl Into<String>) -> Self {
        Self {
            start: Instant::now(),
            _name: name.into(),
        }
    }

    /// 停止计时器并返回耗时。
    pub fn stop(self) -> Duration {
        self.start.elapsed()
    }

    /// 获取当前已耗时。
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

/// 内存使用统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryStats {
    /// 堆分配估算（字节）。
    pub heap_estimate: u64,
    /// 栈使用估算（字节）。
    pub stack_estimate: u64,
}

impl MemoryStats {
    /// 创建内存统计。
    ///
    /// `heap_estimate` 是堆分配估算；`stack_estimate` 是栈使用估算。
    pub fn new(heap_estimate: u64, stack_estimate: u64) -> Self {
        Self {
            heap_estimate,
            stack_estimate,
        }
    }

    /// 总内存使用。
    pub fn total(&self) -> u64 {
        self.heap_estimate + self.stack_estimate
    }

    /// 渲染为人类可读字符串。
    pub fn render(&self) -> String {
        format!(
            "heap={}KB, stack={}KB, total={}KB",
            self.heap_estimate / 1024,
            self.stack_estimate / 1024,
            self.total() / 1024,
        )
    }
}

/// 运行基准测试。
///
/// `metric` 是指标；`iterations` 是迭代次数；`f` 是被测函数。
/// 返回性能样本。
pub fn benchmark<F: FnMut()>(metric: PerfMetric, iterations: u32, mut f: F) -> PerfSample {
    let start = Instant::now();
    for _ in 0..iterations {
        f();
    }
    let elapsed = start.elapsed();
    PerfSample::with_iterations(metric, elapsed, iterations, metric.default_budget())
}

/// 性能预算配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerfBudgets {
    /// 各指标的预算。
    budgets: Vec<(PerfMetric, Duration)>,
}

impl PerfBudgets {
    /// 创建默认预算配置。
    pub fn default_budgets() -> Self {
        Self {
            budgets: vec![
                (PerfMetric::Startup, PerfMetric::Startup.default_budget()),
                (
                    PerfMetric::FirstToken,
                    PerfMetric::FirstToken.default_budget(),
                ),
                (PerfMetric::Grep, PerfMetric::Grep.default_budget()),
                (PerfMetric::TuiFrame, PerfMetric::TuiFrame.default_budget()),
                (
                    PerfMetric::ToolExecution,
                    PerfMetric::ToolExecution.default_budget(),
                ),
                (
                    PerfMetric::SessionLoad,
                    PerfMetric::SessionLoad.default_budget(),
                ),
                (
                    PerfMetric::ConfigParse,
                    PerfMetric::ConfigParse.default_budget(),
                ),
            ],
        }
    }

    /// 获取指定指标的预算。
    pub fn get(&self, metric: PerfMetric) -> Option<Duration> {
        self.budgets
            .iter()
            .find(|(m, _)| *m == metric)
            .map(|(_, d)| *d)
    }

    /// 设置指定指标的预算。
    pub fn set(&mut self, metric: PerfMetric, budget: Duration) {
        if let Some(entry) = self.budgets.iter_mut().find(|(m, _)| *m == metric) {
            entry.1 = budget;
        } else {
            self.budgets.push((metric, budget));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验性能预算成功和失败。
    #[test]
    fn perf_report_checks_budget() {
        let ok = PerfSample::new(
            PerfMetric::Startup,
            Duration::from_millis(10),
            Duration::from_millis(20),
        );
        let slow = PerfSample::new(
            PerfMetric::Startup,
            Duration::from_millis(30),
            Duration::from_millis(20),
        );
        let report = PerfReport::new(vec![ok, slow]);
        assert!(!report.passed());
        assert_eq!(report.failures().len(), 1);
    }

    /// 校验渲染摘要包含关键信息。
    #[test]
    fn render_summary_contains_info() {
        let sample = PerfSample::new(
            PerfMetric::Grep,
            Duration::from_millis(50),
            Duration::from_millis(100),
        );
        let report = PerfReport::new(vec![sample]);
        let summary = report.render_summary();
        assert!(summary.contains("grep"));
        assert!(summary.contains("ok"));
    }

    /// 校验计时器功能。
    #[test]
    fn timer_measures_elapsed() {
        let timer = Timer::start("test");
        std::thread::sleep(Duration::from_millis(10));
        let elapsed = timer.stop();
        assert!(elapsed >= Duration::from_millis(10));
    }

    /// 校验基准测试。
    #[test]
    fn benchmark_measures_iterations() {
        let sample = benchmark(PerfMetric::Grep, 10, || {
            std::thread::sleep(Duration::from_millis(1));
        });
        assert_eq!(sample.iterations, 10);
        assert!(sample.elapsed >= Duration::from_millis(10));
    }

    /// 校验回归检测。
    #[test]
    fn regression_detection() {
        let sample = PerfSample::new(
            PerfMetric::Startup,
            Duration::from_millis(200),
            Duration::from_millis(500),
        );
        let report = PerfReport::new(vec![sample]);
        let baselines = vec![(PerfMetric::Startup, Duration::from_millis(100))];
        let regressions = report.detect_regressions(&baselines, 50);
        assert_eq!(regressions.len(), 1);
        assert!(regressions[0].is_regression);
        assert_eq!(regressions[0].regression_percent, 100);
    }

    /// 校验内存统计。
    #[test]
    fn memory_stats_total() {
        let stats = MemoryStats::new(1024 * 1024, 512 * 1024);
        assert_eq!(stats.total(), 1024 * 1024 + 512 * 1024);
        assert!(stats.render().contains("KB"));
    }

    /// 校验默认预算。
    #[test]
    fn default_budgets_cover_metrics() {
        let budgets = PerfBudgets::default_budgets();
        assert!(budgets.get(PerfMetric::Startup).is_some());
        assert!(budgets.get(PerfMetric::FirstToken).is_some());
        assert!(budgets.get(PerfMetric::Grep).is_some());
    }

    /// 校验指标名称。
    #[test]
    fn metric_names() {
        assert_eq!(PerfMetric::Startup.name(), "startup");
        assert_eq!(PerfMetric::FirstToken.name(), "first_token");
        assert_eq!(PerfMetric::Grep.name(), "grep");
    }

    /// 校验多次迭代样本的平均值。
    #[test]
    fn sample_average_with_iterations() {
        let sample = PerfSample::with_iterations(
            PerfMetric::Grep,
            Duration::from_millis(100),
            10,
            Duration::from_millis(20),
        );
        assert_eq!(sample.average(), Duration::from_millis(10));
        assert!(sample.within_budget());
    }

    /// 校验预算使用百分比。
    #[test]
    fn budget_usage_percent() {
        let sample = PerfSample::new(
            PerfMetric::Startup,
            Duration::from_millis(250),
            Duration::from_millis(500),
        );
        let pct = sample.budget_usage_percent();
        assert!((pct - 50.0).abs() < 1.0);
    }
}
