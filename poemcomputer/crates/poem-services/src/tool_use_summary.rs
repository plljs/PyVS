//! 工具使用摘要服务。
//!
//! 本模块对齐 TS `services/toolUseSummary/`，提供工具使用摘要功能。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 时间范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeRange {
    /// 最近 1 小时。
    LastHour,
    /// 最近 24 小时。
    LastDay,
    /// 最近 7 天。
    LastWeek,
    /// 全部。
    All,
}

/// 趋势方向。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrendDirection {
    /// 上升。
    Rising,
    /// 下降。
    Falling,
    /// 稳定。
    Stable,
}

/// 趋势分析。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrendAnalysis {
    /// 工具名称。
    pub tool_name: String,
    /// 趋势方向。
    pub direction: TrendDirection,
    /// 变化率（百分比）。
    pub change_rate: f64,
    /// 平均执行时间变化。
    pub duration_trend: TrendDirection,
}

/// 工具使用统计。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolUseStats {
    /// 工具名称。
    pub tool_name: String,
    /// 调用次数。
    pub call_count: usize,
    /// 成功次数。
    pub success_count: usize,
    /// 失败次数。
    pub failure_count: usize,
    /// 总执行时间（毫秒）。
    pub total_duration_ms: u64,
    /// 最小执行时间（毫秒）。
    pub min_duration_ms: u64,
    /// 最大执行时间（毫秒）。
    pub max_duration_ms: u64,
    /// 最后调用时间。
    pub last_called: Option<chrono::DateTime<chrono::Utc>>,
}

impl ToolUseStats {
    /// 成功率。
    pub fn success_rate(&self) -> f64 {
        if self.call_count == 0 {
            0.0
        } else {
            self.success_count as f64 / self.call_count as f64
        }
    }

    /// 平均执行时间。
    pub fn avg_duration_ms(&self) -> u64 {
        if self.call_count == 0 {
            0
        } else {
            self.total_duration_ms / self.call_count as u64
        }
    }
}

/// 工具使用摘要。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolUseSummary {
    /// 总调用次数。
    pub total_calls: usize,
    /// 各工具统计。
    pub tool_stats: HashMap<String, ToolUseStats>,
    /// 总执行时间（毫秒）。
    pub total_duration_ms: u64,
    /// 最常用的工具。
    pub most_used: Option<String>,
    /// 成功率最低的工具。
    pub least_reliable: Option<String>,
}

/// 调用记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallRecord {
    /// 工具名称。
    pub tool_name: String,
    /// 是否成功。
    pub success: bool,
    /// 执行时间（毫秒）。
    pub duration_ms: u64,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// 错误信息。
    pub error: Option<String>,
}

/// 工具使用摘要配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolUseSummaryConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 最大工具数。
    pub max_tools: usize,
    /// 是否保留调用记录。
    pub keep_records: bool,
    /// 最大记录数。
    pub max_records: usize,
}

impl Default for ToolUseSummaryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_tools: 100,
            keep_records: true,
            max_records: 1000,
        }
    }
}

/// 工具使用摘要服务。
#[derive(Debug)]
pub struct ToolUseSummaryService {
    /// 配置。
    config: ToolUseSummaryConfig,
    /// 工具统计。
    stats: HashMap<String, ToolUseStats>,
    /// 调用记录。
    records: Vec<CallRecord>,
}

impl ToolUseSummaryService {
    /// 创建工具使用摘要服务。
    pub fn new(config: ToolUseSummaryConfig) -> Self {
        Self {
            config,
            stats: HashMap::new(),
            records: Vec::new(),
        }
    }

    /// 获取配置。
    pub fn config(&self) -> &ToolUseSummaryConfig {
        &self.config
    }

    /// 记录工具调用。
    pub fn record_call(&mut self, tool_name: &str, success: bool, duration_ms: u64) {
        let now = chrono::Utc::now();
        let stats = self
            .stats
            .entry(tool_name.to_string())
            .or_insert(ToolUseStats {
                tool_name: tool_name.to_string(),
                call_count: 0,
                success_count: 0,
                failure_count: 0,
                total_duration_ms: 0,
                min_duration_ms: u64::MAX,
                max_duration_ms: 0,
                last_called: None,
            });
        stats.call_count += 1;
        if success {
            stats.success_count += 1;
        } else {
            stats.failure_count += 1;
        }
        stats.total_duration_ms += duration_ms;
        stats.min_duration_ms = stats.min_duration_ms.min(duration_ms);
        stats.max_duration_ms = stats.max_duration_ms.max(duration_ms);
        stats.last_called = Some(now);

        if self.config.keep_records {
            self.records.push(CallRecord {
                tool_name: tool_name.to_string(),
                success,
                duration_ms,
                timestamp: now,
                error: None,
            });
            // 限制记录数
            if self.records.len() > self.config.max_records {
                self.records.remove(0);
            }
        }
    }

    /// 获取摘要。
    pub fn summary(&self) -> ToolUseSummary {
        let total_calls = self.stats.values().map(|s| s.call_count).sum();
        let total_duration_ms = self.stats.values().map(|s| s.total_duration_ms).sum();

        let most_used = self
            .stats
            .values()
            .max_by_key(|s| s.call_count)
            .map(|s| s.tool_name.clone());

        let least_reliable = self
            .stats
            .values()
            .filter(|s| s.call_count >= 5) // 至少 5 次调用才统计
            .min_by(|a, b| {
                a.success_rate()
                    .partial_cmp(&b.success_rate())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|s| s.tool_name.clone());

        ToolUseSummary {
            total_calls,
            tool_stats: self.stats.clone(),
            total_duration_ms,
            most_used,
            least_reliable,
        }
    }

    /// 获取工具统计。
    pub fn get_stats(&self, tool_name: &str) -> Option<&ToolUseStats> {
        self.stats.get(tool_name)
    }

    /// 获取趋势分析。
    ///
    /// 基于时间窗口对比分析工具使用趋势：
    /// - 将记录按最近 1 小时和之前的时间分为两个窗口
    /// - 对比两个窗口的调用频率计算变化率
    /// - 对比两个窗口的平均执行时间判断性能趋势
    pub fn analyze_trends(&self) -> Vec<TrendAnalysis> {
        let now = chrono::Utc::now();
        let one_hour_ago = now - chrono::Duration::hours(1);

        self.stats
            .values()
            .map(|stats| {
                // 按时间窗口分割记录
                let recent: Vec<&CallRecord> = self
                    .records
                    .iter()
                    .filter(|r| r.tool_name == stats.tool_name && r.timestamp >= one_hour_ago)
                    .collect();
                let older: Vec<&CallRecord> = self
                    .records
                    .iter()
                    .filter(|r| r.tool_name == stats.tool_name && r.timestamp < one_hour_ago)
                    .collect();

                // 计算调用频率变化率
                let recent_count = recent.len().max(1) as f64;
                let older_count = older.len().max(1) as f64;
                let change_rate =
                    ((recent_count - older_count) / older_count * 100.0).clamp(-100.0, 1000.0);

                // 判断调用趋势
                let direction = if change_rate > 20.0 {
                    TrendDirection::Rising
                } else if change_rate < -20.0 {
                    TrendDirection::Falling
                } else {
                    TrendDirection::Stable
                };

                // 计算执行时间趋势
                let recent_avg = if recent.is_empty() {
                    stats.avg_duration_ms()
                } else {
                    recent.iter().map(|r| r.duration_ms).sum::<u64>() / recent.len() as u64
                };
                let older_avg = if older.is_empty() {
                    stats.avg_duration_ms()
                } else {
                    older.iter().map(|r| r.duration_ms).sum::<u64>() / older.len() as u64
                };

                let duration_trend = if recent_avg > older_avg * 120 / 100 {
                    TrendDirection::Rising // 执行变慢
                } else if recent_avg < older_avg * 80 / 100 {
                    TrendDirection::Falling // 执行变快
                } else {
                    TrendDirection::Stable
                };

                TrendAnalysis {
                    tool_name: stats.tool_name.clone(),
                    direction,
                    change_rate,
                    duration_trend,
                }
            })
            .collect()
    }

    /// 按时间范围过滤记录。
    pub fn records_in_range(&self, range: &TimeRange) -> Vec<&CallRecord> {
        let now = chrono::Utc::now();
        self.records
            .iter()
            .filter(|r| match range {
                TimeRange::LastHour => now.signed_duration_since(r.timestamp).num_hours() < 1,
                TimeRange::LastDay => now.signed_duration_since(r.timestamp).num_hours() < 24,
                TimeRange::LastWeek => now.signed_duration_since(r.timestamp).num_days() < 7,
                TimeRange::All => true,
            })
            .collect()
    }

    /// 导出为 JSON。
    pub fn export_json(&self) -> String {
        let summary = self.summary();
        serde_json::to_string_pretty(&summary).unwrap_or_default()
    }

    /// 获取调用记录。
    pub fn records(&self) -> &[CallRecord] {
        &self.records
    }

    /// 获取工具数量。
    pub fn tool_count(&self) -> usize {
        self.stats.len()
    }

    /// 获取最常用的工具列表（按调用次数排序）。
    pub fn top_tools(&self, limit: usize) -> Vec<(&str, usize)> {
        let mut tools: Vec<(&str, usize)> = self
            .stats
            .values()
            .map(|s| (s.tool_name.as_str(), s.call_count))
            .collect();
        tools.sort_by(|a, b| b.1.cmp(&a.1));
        tools.into_iter().take(limit).collect()
    }

    /// 清空统计。
    pub fn clear(&mut self) {
        self.stats.clear();
        self.records.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_use_summary_service() {
        let config = ToolUseSummaryConfig::default();
        let mut service = ToolUseSummaryService::new(config);
        service.record_call("Read", true, 100);
        service.record_call("Read", true, 150);
        service.record_call("Write", false, 200);
        let summary = service.summary();
        assert_eq!(summary.total_calls, 3);
        let read_stats = service.get_stats("Read").unwrap();
        assert_eq!(read_stats.success_count, 2);
    }

    #[test]
    fn tool_use_stats_success_rate() {
        let stats = ToolUseStats {
            tool_name: "Read".to_string(),
            call_count: 10,
            success_count: 8,
            failure_count: 2,
            total_duration_ms: 1000,
            min_duration_ms: 50,
            max_duration_ms: 200,
            last_called: None,
        };
        assert_eq!(stats.success_rate(), 0.8);
        assert_eq!(stats.avg_duration_ms(), 100);
    }

    #[test]
    fn tool_use_trend_analysis() {
        let config = ToolUseSummaryConfig::default();
        let mut service = ToolUseSummaryService::new(config);
        for _ in 0..15 {
            service.record_call("Read", true, 100);
        }
        let trends = service.analyze_trends();
        assert_eq!(trends.len(), 1);
        assert_eq!(trends[0].direction, TrendDirection::Rising);
    }

    #[test]
    fn tool_use_records_filter() {
        let config = ToolUseSummaryConfig {
            keep_records: true,
            ..Default::default()
        };
        let mut service = ToolUseSummaryService::new(config);
        service.record_call("Read", true, 100);
        service.record_call("Write", true, 200);
        let all = service.records_in_range(&TimeRange::All);
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn tool_use_top_tools() {
        let config = ToolUseSummaryConfig::default();
        let mut service = ToolUseSummaryService::new(config);
        for _ in 0..10 {
            service.record_call("Read", true, 100);
        }
        for _ in 0..5 {
            service.record_call("Write", true, 100);
        }
        service.record_call("Grep", true, 100);
        let top = service.top_tools(2);
        assert_eq!(top[0].0, "Read");
        assert_eq!(top[0].1, 10);
        assert_eq!(top[1].0, "Write");
    }

    #[test]
    fn tool_use_most_used() {
        let config = ToolUseSummaryConfig::default();
        let mut service = ToolUseSummaryService::new(config);
        service.record_call("Read", true, 100);
        service.record_call("Write", true, 100);
        service.record_call("Read", true, 100);
        let summary = service.summary();
        assert_eq!(summary.most_used, Some("Read".to_string()));
    }
}
