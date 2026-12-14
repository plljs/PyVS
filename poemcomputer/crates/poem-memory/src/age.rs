//! 记忆年龄追踪。
//!
//! 本模块追踪记忆被选中的时间，用于遥测和排序优先级。
//! 对齐 TS `memoryAge.ts`。

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 记忆年龄追踪器。
///
/// 追踪每条记忆最后一次被选中的时间，以及总选中次数。
#[derive(Debug, Clone, Default)]
pub struct MemoryAgeTracker {
    /// 记忆路径到年龄记录的映射。
    records: HashMap<String, MemoryAgeRecord>,
}

/// 单条记忆的年龄记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryAgeRecord {
    /// 最后一次被选中的时间（毫秒时间戳）。
    pub last_selected_ms: u64,
    /// 总被选中次数。
    pub selection_count: u64,
}

impl MemoryAgeTracker {
    /// 创建空的年龄追踪器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一条记忆被选中。
    ///
    /// `path` 是记忆文件路径；`now` 是当前时间。
    /// 如果路径已有记录，更新最后选中时间和选中计数。
    pub fn record_selection(&mut self, path: &str, now: SystemTime) {
        let timestamp_ms = system_time_to_millis(now);
        self.records
            .entry(path.to_string())
            .and_modify(|record| {
                record.last_selected_ms = timestamp_ms;
                record.selection_count += 1;
            })
            .or_insert(MemoryAgeRecord {
                last_selected_ms: timestamp_ms,
                selection_count: 1,
            });
    }

    /// 获取记忆的年龄。
    ///
    /// `path` 是记忆文件路径；`now` 是当前时间。
    /// 返回自最后一次选中以来的时间间隔；如果从未被选中，返回 `None`。
    pub fn get_age(&self, path: &str, now: SystemTime) -> Option<Duration> {
        let record = self.records.get(path)?;
        let now_ms = system_time_to_millis(now);
        let age_ms = now_ms.saturating_sub(record.last_selected_ms);
        Some(Duration::from_millis(age_ms))
    }

    /// 获取记忆的选中次数。
    ///
    /// `path` 是记忆文件路径。
    /// 返回被选中的次数；如果从未被选中，返回 0。
    pub fn get_selection_count(&self, path: &str) -> u64 {
        self.records
            .get(path)
            .map(|record| record.selection_count)
            .unwrap_or(0)
    }

    /// 获取记忆的年龄记录。
    ///
    /// `path` 是记忆文件路径。
    pub fn get_record(&self, path: &str) -> Option<&MemoryAgeRecord> {
        self.records.get(path)
    }

    /// 获取所有追踪的记忆数量。
    pub fn tracked_count(&self) -> usize {
        self.records.len()
    }

    /// 清除所有追踪记录。
    pub fn clear(&mut self) {
        self.records.clear();
    }

    /// 获取从未被选中的记忆。
    ///
    /// 返回所有已知路径中不在追踪记录中的路径。
    /// 这与 TS 中 "never ran" 对应，用于区分"跑过但没选中"和"从未跑过"。
    pub fn get_never_selected<'a>(&self, all_paths: &'a [String]) -> Vec<&'a str> {
        all_paths
            .iter()
            .filter(|path| !self.records.contains_key(path.as_str()))
            .map(String::as_str)
            .collect()
    }
}

/// 将 SystemTime 转换为毫秒时间戳。
fn system_time_to_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_selection_updates_timestamp_and_count() {
        let mut tracker = MemoryAgeTracker::new();
        let now = SystemTime::now();

        tracker.record_selection("mem/rust.md", now);

        let record = tracker.get_record("mem/rust.md").unwrap();
        assert_eq!(record.selection_count, 1);
        assert!(record.last_selected_ms > 0);
    }

    #[test]
    fn multiple_selections_increment_count() {
        let mut tracker = MemoryAgeTracker::new();
        let now = SystemTime::now();

        tracker.record_selection("mem/rust.md", now);
        tracker.record_selection("mem/rust.md", now);
        tracker.record_selection("mem/rust.md", now);

        let record = tracker.get_record("mem/rust.md").unwrap();
        assert_eq!(record.selection_count, 3);
    }

    #[test]
    fn get_age_returns_duration_since_last_selection() {
        let mut tracker = MemoryAgeTracker::new();
        let selected_time = SystemTime::now() - Duration::from_secs(60);

        tracker.record_selection("mem/rust.md", selected_time);

        let age = tracker.get_age("mem/rust.md", SystemTime::now()).unwrap();
        assert!(age.as_secs() >= 59 && age.as_secs() <= 62);
    }

    #[test]
    fn get_age_returns_none_for_never_selected() {
        let tracker = MemoryAgeTracker::new();
        assert!(
            tracker
                .get_age("mem/unknown.md", SystemTime::now())
                .is_none()
        );
    }

    #[test]
    fn get_selection_count_returns_zero_for_unknown() {
        let tracker = MemoryAgeTracker::new();
        assert_eq!(tracker.get_selection_count("mem/unknown.md"), 0);
    }

    #[test]
    fn get_never_selected_identifies_unselected_paths() {
        let mut tracker = MemoryAgeTracker::new();
        tracker.record_selection("mem/a.md", SystemTime::now());

        let all_paths = vec![
            "mem/a.md".to_string(),
            "mem/b.md".to_string(),
            "mem/c.md".to_string(),
        ];

        let never_selected = tracker.get_never_selected(&all_paths);
        assert_eq!(never_selected, vec!["mem/b.md", "mem/c.md"]);
    }

    #[test]
    fn clear_removes_all_records() {
        let mut tracker = MemoryAgeTracker::new();
        tracker.record_selection("mem/a.md", SystemTime::now());
        assert_eq!(tracker.tracked_count(), 1);

        tracker.clear();
        assert_eq!(tracker.tracked_count(), 0);
    }
}
