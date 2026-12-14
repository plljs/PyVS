//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：activity.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 会话活动追踪。
//!
//! 本模块复刻 TS `sessionActivity.ts`，追踪会话的活动时间戳，
//! 用于空闲检测和后台化决策。

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 空闲阈值（毫秒）。超过此时间无活动视为空闲。
pub const IDLE_THRESHOLD_MS: u64 = 60_000; // 1 分钟

/// 会话活动追踪器。
#[derive(Debug, Clone, Default)]
pub struct SessionActivityTracker {
    /// 会话 ID 到活动记录的映射。
    records: HashMap<String, SessionActivityRecord>,
}

/// 单个会话的活动记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionActivityRecord {
    /// 最后活动时间（毫秒时间戳）。
    pub last_activity_ms: u64,
    /// 创建时间（毫秒时间戳）。
    pub created_ms: u64,
    /// 是否被后台化。
    pub is_backgrounded: bool,
}

impl SessionActivityTracker {
    /// 创建空的活动追踪器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册新会话。
    ///
    /// `session_id` 是会话 ID；`now` 是当前时间。
    pub fn register(&mut self, session_id: &str, now: SystemTime) {
        let timestamp_ms = system_time_to_millis(now);
        self.records.insert(
            session_id.to_string(),
            SessionActivityRecord {
                last_activity_ms: timestamp_ms,
                created_ms: timestamp_ms,
                is_backgrounded: false,
            },
        );
    }

    /// 更新会话活动时间。
    ///
    /// `session_id` 是会话 ID；`now` 是当前时间。
    /// 如果会话不存在，自动注册。
    pub fn update_activity(&mut self, session_id: &str, now: SystemTime) {
        let timestamp_ms = system_time_to_millis(now);
        self.records
            .entry(session_id.to_string())
            .and_modify(|record| {
                record.last_activity_ms = timestamp_ms;
            })
            .or_insert(SessionActivityRecord {
                last_activity_ms: timestamp_ms,
                created_ms: timestamp_ms,
                is_backgrounded: false,
            });
    }

    /// 检查会话是否空闲。
    ///
    /// `session_id` 是会话 ID；`now` 是当前时间。
    /// 返回 `true` 表示会话空闲（超过阈值未活动）。
    pub fn is_idle(&self, session_id: &str, now: SystemTime) -> bool {
        let Some(record) = self.records.get(session_id) else {
            return true; // 不存在的会话视为空闲
        };
        let now_ms = system_time_to_millis(now);
        let idle_ms = now_ms.saturating_sub(record.last_activity_ms);
        idle_ms >= IDLE_THRESHOLD_MS
    }

    /// 获取会话空闲时间。
    ///
    /// `session_id` 是会话 ID；`now` 是当前时间。
    /// 返回自最后一次活动以来的时间间隔。
    pub fn get_idle_time(&self, session_id: &str, now: SystemTime) -> Option<Duration> {
        let record = self.records.get(session_id)?;
        let now_ms = system_time_to_millis(now);
        let idle_ms = now_ms.saturating_sub(record.last_activity_ms);
        Some(Duration::from_millis(idle_ms))
    }

    /// 标记会话为后台化。
    pub fn set_backgrounded(&mut self, session_id: &str, backgrounded: bool) {
        if let Some(record) = self.records.get_mut(session_id) {
            record.is_backgrounded = backgrounded;
        }
    }

    /// 检查会话是否被后台化。
    pub fn is_backgrounded(&self, session_id: &str) -> bool {
        self.records
            .get(session_id)
            .map(|record| record.is_backgrounded)
            .unwrap_or(false)
    }

    /// 获取活动记录。
    pub fn get_record(&self, session_id: &str) -> Option<&SessionActivityRecord> {
        self.records.get(session_id)
    }

    /// 移除会话记录。
    pub fn remove(&mut self, session_id: &str) -> Option<SessionActivityRecord> {
        self.records.remove(session_id)
    }

    /// 获取所有会话 ID。
    pub fn session_ids(&self) -> impl Iterator<Item = &String> {
        self.records.keys()
    }

    /// 获取活跃会话数量。
    pub fn active_count(&self, now: SystemTime) -> usize {
        self.records
            .iter()
            .filter(|(_, record)| {
                let now_ms = system_time_to_millis(now);
                let idle_ms = now_ms.saturating_sub(record.last_activity_ms);
                idle_ms < IDLE_THRESHOLD_MS
            })
            .count()
    }

    /// 获取空闲会话列表（按空闲时间降序）。
    pub fn get_idle_sessions(&self, now: SystemTime) -> Vec<IdleSession> {
        let now_ms = system_time_to_millis(now);
        let mut idle_sessions: Vec<IdleSession> = self
            .records
            .iter()
            .filter(|(_, record)| {
                let idle_ms = now_ms.saturating_sub(record.last_activity_ms);
                idle_ms >= IDLE_THRESHOLD_MS
            })
            .map(|(id, record)| {
                let idle_ms = now_ms.saturating_sub(record.last_activity_ms);
                IdleSession {
                    session_id: id.clone(),
                    idle_duration: Duration::from_millis(idle_ms),
                    is_backgrounded: record.is_backgrounded,
                }
            })
            .collect();

        idle_sessions.sort_by(|a, b| b.idle_duration.cmp(&a.idle_duration));
        idle_sessions
    }

    /// 清除所有记录。
    pub fn clear(&mut self) {
        self.records.clear();
    }
}

/// 空闲会话信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdleSession {
    /// 会话 ID。
    pub session_id: String,
    /// 空闲时间。
    pub idle_duration: Duration,
    /// 是否被后台化。
    pub is_backgrounded: bool,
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
    fn register_creates_record() {
        let mut tracker = SessionActivityTracker::new();
        let now = SystemTime::now();

        tracker.register("sess-1", now);

        let record = tracker.get_record("sess-1").unwrap();
        assert!(!record.is_backgrounded);
    }

    #[test]
    fn update_activity_refreshes_timestamp() {
        let mut tracker = SessionActivityTracker::new();
        let earlier = SystemTime::now() - Duration::from_secs(30);
        let now = SystemTime::now();

        tracker.register("sess-1", earlier);
        tracker.update_activity("sess-1", now);

        let idle_time = tracker.get_idle_time("sess-1", now).unwrap();
        assert!(idle_time.as_secs() < 5);
    }

    #[test]
    fn is_idle_returns_true_after_threshold() {
        let mut tracker = SessionActivityTracker::new();
        let now = SystemTime::now();
        let earlier = now - Duration::from_millis(IDLE_THRESHOLD_MS + 1000);

        tracker.register("sess-1", earlier);

        assert!(tracker.is_idle("sess-1", now));
    }

    #[test]
    fn is_idle_returns_false_before_threshold() {
        let mut tracker = SessionActivityTracker::new();
        let now = SystemTime::now();

        tracker.register("sess-1", now - Duration::from_secs(30));

        assert!(!tracker.is_idle("sess-1", now));
    }

    #[test]
    fn set_backgrounded_updates_flag() {
        let mut tracker = SessionActivityTracker::new();
        tracker.register("sess-1", SystemTime::now());

        tracker.set_backgrounded("sess-1", true);

        assert!(tracker.is_backgrounded("sess-1"));

        tracker.set_backgrounded("sess-1", false);

        assert!(!tracker.is_backgrounded("sess-1"));
    }

    #[test]
    fn get_idle_sessions_returns_sorted_list() {
        let mut tracker = SessionActivityTracker::new();
        let now = SystemTime::now();

        tracker.register("sess-1", now - Duration::from_secs(120));
        tracker.register("sess-2", now - Duration::from_secs(180));
        tracker.register("sess-3", now - Duration::from_secs(30)); // 活跃
        tracker.set_backgrounded("sess-2", true);

        let idle_sessions = tracker.get_idle_sessions(now);

        assert_eq!(idle_sessions.len(), 2); // sess-1 和 sess-2 空闲
        assert_eq!(idle_sessions[0].session_id, "sess-2"); // 最长空闲
        assert!(idle_sessions[1].idle_duration > Duration::from_secs(60));
    }

    #[test]
    fn active_count_excludes_idle_sessions() {
        let mut tracker = SessionActivityTracker::new();
        let now = SystemTime::now();

        tracker.register("sess-1", now);
        tracker.register("sess-2", now - Duration::from_secs(120));
        tracker.register("sess-3", now);

        assert_eq!(tracker.active_count(now), 2);
    }

    #[test]
    fn remove_clears_session_record() {
        let mut tracker = SessionActivityTracker::new();
        tracker.register("sess-1", SystemTime::now());

        let removed = tracker.remove("sess-1");

        assert!(removed.is_some());
        assert!(tracker.get_record("sess-1").is_none());
    }
}
