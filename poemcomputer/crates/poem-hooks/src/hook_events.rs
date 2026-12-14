//! 钩子执行事件系统。
//!
//! 对齐 TS `utils/hooks/hookEvents.ts`，提供钩子执行事件的广播和处理。
//! 事件系统独立于主消息流，处理器可以注册接收事件并决定如何处理。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// 钩子执行事件类型。
#[derive(Debug, Clone)]
pub enum HookExecutionEvent {
    /// 钩子开始执行。
    Started {
        /// 钩子 ID。
        hook_id: String,
        /// 钩子名称。
        hook_name: String,
        /// 钩子事件类型。
        hook_event: String,
    },
    /// 钩子执行进度。
    Progress {
        /// 钩子 ID。
        hook_id: String,
        /// 钩子名称。
        hook_name: String,
        /// 钩子事件类型。
        hook_event: String,
        /// 标准输出。
        stdout: String,
        /// 标准错误。
        stderr: String,
        /// 合并输出。
        output: String,
    },
    /// 钩子执行完成。
    Response {
        /// 钩子 ID。
        hook_id: String,
        /// 钩子名称。
        hook_name: String,
        /// 钩子事件类型。
        hook_event: String,
        /// 输出。
        output: String,
        /// 标准输出。
        stdout: String,
        /// 标准错误。
        stderr: String,
        /// 退出码。
        exit_code: Option<i32>,
        /// 执行结果。
        outcome: HookExecutionOutcome,
    },
}

/// 钩子执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookExecutionOutcome {
    /// 成功。
    Success,
    /// 错误。
    Error,
    /// 取消。
    Cancelled,
}

/// 钩子事件处理器类型。
pub type HookEventHandler = Arc<dyn Fn(&HookExecutionEvent) + Send + Sync>;

/// 钩子事件管理器。
///
/// 管理钩子执行事件的广播和处理。
pub struct HookEventManager {
    /// 事件处理器。
    handler: Option<HookEventHandler>,
    /// 待处理事件队列。
    pending_events: VecDeque<HookExecutionEvent>,
    /// 最大待处理事件数。
    max_pending_events: usize,
    /// 是否启用所有钩子事件。
    all_hook_events_enabled: bool,
}

impl std::fmt::Debug for HookEventManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookEventManager")
            .field("has_handler", &self.handler.is_some())
            .field("pending_count", &self.pending_events.len())
            .field("max_pending_events", &self.max_pending_events)
            .field("all_hook_events_enabled", &self.all_hook_events_enabled)
            .finish()
    }
}

impl HookEventManager {
    /// 创建新的事件管理器。
    pub fn new() -> Self {
        Self {
            handler: None,
            pending_events: VecDeque::new(),
            max_pending_events: 100,
            all_hook_events_enabled: false,
        }
    }

    /// 注册事件处理器。
    ///
    /// 如果有待处理事件，会立即发送给新处理器。
    pub fn register_handler(&mut self, handler: Option<HookEventHandler>) {
        self.handler = handler;
        if let Some(ref h) = self.handler {
            while let Some(event) = self.pending_events.pop_front() {
                h(&event);
            }
        }
    }

    /// 启用所有钩子事件。
    pub fn enable_all_hook_events(&mut self) {
        self.all_hook_events_enabled = true;
    }

    /// 发射事件。
    pub fn emit(&mut self, event: HookExecutionEvent) {
        if let Some(ref handler) = self.handler {
            handler(&event);
        } else {
            self.pending_events.push_back(event);
            if self.pending_events.len() > self.max_pending_events {
                self.pending_events.pop_front();
            }
        }
    }

    /// 发射钩子开始事件。
    pub fn emit_started(&mut self, hook_id: &str, hook_name: &str, hook_event: &str) {
        if !self.should_emit(hook_event) {
            return;
        }
        self.emit(HookExecutionEvent::Started {
            hook_id: hook_id.to_string(),
            hook_name: hook_name.to_string(),
            hook_event: hook_event.to_string(),
        });
    }

    /// 发射钩子进度事件。
    pub fn emit_progress(
        &mut self,
        hook_id: &str,
        hook_name: &str,
        hook_event: &str,
        stdout: &str,
        stderr: &str,
        output: &str,
    ) {
        if !self.should_emit(hook_event) {
            return;
        }
        self.emit(HookExecutionEvent::Progress {
            hook_id: hook_id.to_string(),
            hook_name: hook_name.to_string(),
            hook_event: hook_event.to_string(),
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            output: output.to_string(),
        });
    }

    /// 发射钩子完成事件。
    #[allow(clippy::too_many_arguments)]
    pub fn emit_response(
        &mut self,
        hook_id: &str,
        hook_name: &str,
        hook_event: &str,
        output: &str,
        stdout: &str,
        stderr: &str,
        exit_code: Option<i32>,
        outcome: HookExecutionOutcome,
    ) {
        if !self.should_emit(hook_event) {
            return;
        }
        self.emit(HookExecutionEvent::Response {
            hook_id: hook_id.to_string(),
            hook_name: hook_name.to_string(),
            hook_event: hook_event.to_string(),
            output: output.to_string(),
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            exit_code,
            outcome,
        });
    }

    /// 判断是否应该发射事件。
    fn should_emit(&self, hook_event: &str) -> bool {
        // 始终发射的事件
        const ALWAYS_EMITTED: &[&str] = &["SessionStart", "Setup"];
        if ALWAYS_EMITTED.contains(&hook_event) {
            return true;
        }
        self.all_hook_events_enabled
    }

    /// 获取待处理事件数量。
    pub fn pending_count(&self) -> usize {
        self.pending_events.len()
    }

    /// 清除待处理事件。
    pub fn clear_pending(&mut self) {
        self.pending_events.clear();
    }
}

impl Default for HookEventManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 全局钩子事件管理器。
static GLOBAL_HOOK_EVENT_MANAGER: Mutex<Option<HookEventManager>> = Mutex::new(None);

/// 获取全局钩子事件管理器。
pub fn global_hook_event_manager() -> std::sync::MutexGuard<'static, Option<HookEventManager>> {
    GLOBAL_HOOK_EVENT_MANAGER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// 初始化全局钩子事件管理器。
pub fn init_global_hook_event_manager() {
    let mut manager = global_hook_event_manager();
    *manager = Some(HookEventManager::new());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn hook_event_manager_emit_and_handle() {
        let mut manager = HookEventManager::new();
        manager.enable_all_hook_events();
        let count = Arc::new(AtomicUsize::new(0));
        let count_clone = count.clone();

        manager.register_handler(Some(Arc::new(move |_event| {
            count_clone.fetch_add(1, Ordering::SeqCst);
        })));

        manager.emit_started("hook-1", "test", "PreToolUse");
        manager.emit_started("hook-2", "test2", "PostToolUse");

        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn hook_event_manager_pending_events() {
        let mut manager = HookEventManager::new();
        manager.enable_all_hook_events();

        // 没有处理器时，事件应该缓存
        manager.emit_started("hook-1", "test", "PreToolUse");
        assert_eq!(manager.pending_count(), 1);

        // 注册处理器后，待处理事件应该被发送
        let count = Arc::new(AtomicUsize::new(0));
        let count_clone = count.clone();
        manager.register_handler(Some(Arc::new(move |_event| {
            count_clone.fetch_add(1, Ordering::SeqCst);
        })));

        assert_eq!(manager.pending_count(), 0);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn hook_event_manager_always_emitted() {
        let mut manager = HookEventManager::new();
        let count = Arc::new(AtomicUsize::new(0));
        let count_clone = count.clone();

        manager.register_handler(Some(Arc::new(move |_event| {
            count_clone.fetch_add(1, Ordering::SeqCst);
        })));

        // SessionStart 应该始终发射
        manager.emit_started("hook-1", "test", "SessionStart");
        assert_eq!(count.load(Ordering::SeqCst), 1);

        // PreToolUse 默认不发射
        manager.emit_started("hook-2", "test", "PreToolUse");
        assert_eq!(count.load(Ordering::SeqCst), 1);

        // 启用所有事件后，PreToolUse 应该发射
        manager.enable_all_hook_events();
        manager.emit_started("hook-3", "test", "PreToolUse");
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }
}
