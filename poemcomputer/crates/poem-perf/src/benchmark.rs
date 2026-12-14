//! 基准测试框架模块。
//!
//! warmup、iterations、statistics（min/max/avg/p95/p99）。

use crate::PerfMetric;
use std::time::Instant;

/// 基准测试配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkConfig {
    /// 预热次数。
    pub warmup: u32,
    /// 迭代次数。
    pub iterations: u32,
    /// 指标名称。
    pub metric: PerfMetric,
}

impl BenchmarkConfig {
    /// 创建基准测试配置。
    ///
    /// `metric` 是指标名称；`iterations` 是迭代次数。
    pub fn new(metric: PerfMetric, iterations: u32) -> Self {
        Self {
            warmup: 3,
            iterations,
            metric,
        }
    }

    /// 设置预热次数。
    pub fn with_warmup(mut self, warmup: u32) -> Self {
        self.warmup = warmup;
        self
    }
}

/// 基准测试结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkResult {
    /// 指标名称。
    pub metric: PerfMetric,
    /// 所有样本（微秒）。
    pub samples: Vec<u64>,
    /// 最小值（微秒）。
    pub min: u64,
    /// 最大值（微秒）。
    pub max: u64,
    /// 平均值（微秒）。
    pub avg: u64,
    /// 中位数（微秒）。
    pub median: u64,
    /// P95（微秒）。
    pub p95: u64,
    /// P99（微秒）。
    pub p99: u64,
}

impl BenchmarkResult {
    /// 从样本创建结果。
    ///
    /// `metric` 是指标名称；`samples` 是样本列表（微秒）。
    pub fn from_samples(metric: PerfMetric, mut samples: Vec<u64>) -> Self {
        samples.sort_unstable();
        let len = samples.len();
        let min = samples.first().copied().unwrap_or(0);
        let max = samples.last().copied().unwrap_or(0);
        let avg = if len > 0 {
            samples.iter().sum::<u64>() / len as u64
        } else {
            0
        };
        let median = percentile(&samples, 50);
        let p95 = percentile(&samples, 95);
        let p99 = percentile(&samples, 99);

        Self {
            metric,
            samples,
            min,
            max,
            avg,
            median,
            p95,
            p99,
        }
    }

    /// 渲染统计摘要。
    pub fn render_summary(&self) -> String {
        format!(
            "{}: min={}us avg={}us median={}us p95={}us p99={}us max={}us ({} samples)",
            self.metric.name(),
            self.min,
            self.avg,
            self.median,
            self.p95,
            self.p99,
            self.max,
            self.samples.len()
        )
    }
}

/// 计算百分位数（nearest-rank 方法）。
fn percentile(sorted: &[u64], p: u32) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (p as f64 / 100.0 * sorted.len() as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[index]
}

/// 运行基准测试。
///
/// `config` 是配置；`f` 是被测函数；返回基准测试结果。
pub fn run_benchmark<F: FnMut()>(config: &BenchmarkConfig, mut f: F) -> BenchmarkResult {
    // 预热
    for _ in 0..config.warmup {
        f();
    }

    // 正式测试
    let mut samples = Vec::with_capacity(config.iterations as usize);
    for _ in 0..config.iterations {
        let start = Instant::now();
        f();
        let elapsed = start.elapsed();
        samples.push(elapsed.as_micros() as u64);
    }

    BenchmarkResult::from_samples(config.metric, samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// 校验基准测试配置。
    #[test]
    fn benchmark_config() {
        let config = BenchmarkConfig::new(PerfMetric::Startup, 100);
        assert_eq!(config.iterations, 100);
        assert_eq!(config.warmup, 3);
    }

    /// 校验基准测试结果。
    #[test]
    fn benchmark_result() {
        let samples = vec![100, 200, 300, 400, 500];
        let result = BenchmarkResult::from_samples(PerfMetric::Startup, samples);
        assert_eq!(result.min, 100);
        assert_eq!(result.max, 500);
        assert_eq!(result.avg, 300);
        assert_eq!(result.median, 300);
    }

    /// 校验百分位数计算。
    #[test]
    fn percentile_calculation() {
        let data = vec![10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
        assert_eq!(percentile(&data, 50), 50);
        assert_eq!(percentile(&data, 95), 100);
        assert_eq!(percentile(&data, 0), 10);
    }

    /// 校验基准测试执行。
    #[test]
    fn benchmark_execution() {
        let config = BenchmarkConfig::new(PerfMetric::Grep, 5).with_warmup(1);
        let result = run_benchmark(&config, || {
            std::thread::sleep(Duration::from_millis(1));
        });
        assert_eq!(result.samples.len(), 5);
        assert!(result.min > 0);
    }

    /// 校验结果摘要渲染。
    #[test]
    fn result_summary_render() {
        let samples = vec![100, 200, 300];
        let result = BenchmarkResult::from_samples(PerfMetric::Startup, samples);
        let summary = result.render_summary();
        assert!(summary.contains("startup"));
        assert!(summary.contains("min=100us"));
    }
}
