//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：concurrent.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 并发会话管理。
//!
//! 本模块复刻 TS `concurrentSessions.ts`，管理同时运行的会话数量，
//! 当超过上限时自动后台化低优先级会话。

use crate::activity::SessionActivityTracker;
use std::time::SystemTime;

/// 默认最大并发会话数。
pub const DEFAULT_MAX_CONCURRENT_SESSIONS: usize = 3;

/// 并发会话管理器。
#[derive(Debug, Clone)]
pub struct ConcurrentSessionManager {
    /// 最大并发会话数。
    max_concurrent: usize,
    /// 活动追踪器。
    activity_tracker: SessionActivityTracker,
}

impl ConcurrentSessionManager {
    /// 创建并发会话管理器。
    ///
    /// `max_concurrent` 是最大并发会话数。
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            max_concurrent: if max_concurrent == 0 {
                DEFAULT_MAX_CONCURRENT_SESSIONS
            } else {
                max_concurrent
            },
            activity_tracker: SessionActivityTracker::new(),
        }
    }

    /// 使用默认配置创建管理器。
    pub fn default_manager() -> Self {
        Self::new(DEFAULT_MAX_CONCURRENT_SESSIONS)
    }

    /// 注册新会话。
    pub fn register_session(&mut self, session_id: &str, now: SystemTime) {
        self.activity_tracker.register(session_id, now);
    }

    /// 更新会话活动。
    pub fn update_activity(&mut self, session_id: &str, now: SystemTime) {
        self.activity_tracker.update_activity(session_id, now);
    }

    /// 检查是否可以启动新会话。
    ///
    /// 返回 `true` 表示当前活跃会话数未达到上限。
    pub fn can_start_session(&self, now: SystemTime) -> bool {
        self.activity_tracker.active_count(now) < self.max_concurrent
    }

    /// 强制执行并发限制。
    ///
    /// 当活跃会话数超过上限时，自动后台化最空闲的会话。
    /// 返回需要被后台化的会话 ID 列表。
    ///
    /// 策略（对齐 TS `concurrentSessions.ts`）：
    /// 1. 优先后台化已经空闲的会话
    /// 2. 按空闲时间降序排列，最长的先后台化
    /// 3. 已后台化的会话不计入活跃数
    pub fn enforce_limit(&mut self, now: SystemTime) -> Vec<String> {
        let mut to_background = Vec::new();
        let active_count = self.activity_tracker.active_count(now);

        if active_count <= self.max_concurrent {
            return to_background;
        }

        let idle_sessions = self.activity_tracker.get_idle_sessions(now);
        let excess = active_count - self.max_concurrent;

        for idle_session in idle_sessions.iter().take(excess) {
            self.activity_tracker
                .set_backgrounded(&idle_session.session_id, true);
            to_background.push(idle_session.session_id.clone());
        }

        to_background
    }

    /// 获取当前活跃会话数量。
    pub fn active_session_count(&self, now: SystemTime) -> usize {
        self.activity_tracker.active_count(now)
    }

    /// 移除会话。
    pub fn remove_session(&mut self, session_id: &str) {
        self.activity_tracker.remove(session_id);
    }

    /// 检查会话是否被后台化。
    pub fn is_backgrounded(&self, session_id: &str) -> bool {
        self.activity_tracker.is_backgrounded(session_id)
    }

    /// 获取最大并发数。
    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn can_start_session_under_limit() {
        let mut mgr = ConcurrentSessionManager::new(3);
        let now = SystemTime::now();

        mgr.register_session("sess-1", now);
        assert!(mgr.can_start_session(now));
    }

    #[test]
    fn cannot_start_session_at_limit() {
        let mut mgr = ConcurrentSessionManager::new(2);
        let now = SystemTime::now();

        mgr.register_session("sess-1", now);
        mgr.register_session("sess-2", now);

        assert!(!mgr.can_start_session(now));
    }

    #[test]
    fn enforce_limit_backgrounds_idle_sessions() {
        let mut mgr = ConcurrentSessionManager::new(2);
        let now = SystemTime::now();

        // 注册 4 个会话：3 个活跃 + 1 个空闲 = 超出限制
        mgr.register_session("sess-1", now - Duration::from_secs(120));
        mgr.register_session("sess-2", now);
        mgr.register_session("sess-3", now);
        mgr.register_session("sess-4", now);

        let to_background = mgr.enforce_limit(now);

        // 应该后台化最空闲的会话
        assert!(!to_background.is_empty());
        assert!(mgr.is_backgrounded("sess-1"));
        // sess-4 应该仍然活跃
        assert!(!mgr.is_backgrounded("sess-4"));
    }

    #[test]
    fn enforce_limit_no_action_under_limit() {
        let mut mgr = ConcurrentSessionManager::new(3);
        let now = SystemTime::now();

        mgr.register_session("sess-1", now);
        mgr.register_session("sess-2", now);

        let to_background = mgr.enforce_limit(now);
        assert!(to_background.is_empty());
    }

    #[test]
    fn remove_session_decrements_count() {
        let mut mgr = ConcurrentSessionManager::new(2);
        let now = SystemTime::now();

        mgr.register_session("sess-1", now);
        mgr.register_session("sess-2", now);

        assert!(!mgr.can_start_session(now));

        mgr.remove_session("sess-1");

        assert!(mgr.can_start_session(now));
    }

    #[test]
    fn zero_max_concurrent_uses_default() {
        let mgr = ConcurrentSessionManager::new(0);
        assert_eq!(mgr.max_concurrent(), DEFAULT_MAX_CONCURRENT_SESSIONS);
    }

    #[test]
    fn active_session_count_tracks_active() {
        let mut mgr = ConcurrentSessionManager::new(5);
        let now = SystemTime::now();

        mgr.register_session("sess-1", now);
        mgr.register_session("sess-2", now - Duration::from_secs(120));
        mgr.register_session("sess-3", now);

        // sess-2 是空闲的，活跃会话 = 2
        assert_eq!(mgr.active_session_count(now), 2);
    }
}
