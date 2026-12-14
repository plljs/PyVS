//! Task Manager 实现。
//!
//! 学习 OpenDev 的 task_manager，管理后台任务生命周期。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use tokio::sync::mpsc;

fn read_tasks<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    // 读锁中毒时恢复内部数据，避免后台任务管理器因线程异常整体不可用。
    lock.read().unwrap_or_else(|poisoned| {
        tracing::error!("recovering poisoned background task manager read lock");
        poisoned.into_inner()
    })
}

fn write_tasks<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    // 写锁中毒同样取回数据，以便后续操作继续进行并记录恢复事件。
    lock.write().unwrap_or_else(|poisoned| {
        tracing::error!("recovering poisoned background task manager write lock");
        poisoned.into_inner()
    })
}

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    /// 等待执行。
    Pending,
    /// 正在执行。
    Running,
    /// 已完成。
    Completed,
    /// 失败。
    Failed,
    /// 被杀死。
    Killed,
}

impl TaskState {
    /// 是否为终态。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Killed)
    }
}

/// 工具活动记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolActivity {
    /// 工具名称。
    pub tool_name: String,
    /// 活动描述。
    pub activity_description: String,
    /// 是否为搜索。
    pub is_search: bool,
    /// 是否为读取。
    pub is_read: bool,
}

/// 待处理消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingMessage {
    /// 消息内容。
    pub content: String,
    /// 发送者（可选）。
    pub from: Option<String>,
    /// 消息类型。
    pub msg_type: String,
    /// 时间戳。
    pub timestamp_ms: u64,
}

/// 任务信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskInfo {
    /// 任务 ID。
    pub task_id: String,
    /// Agent 类型。
    pub agent_type: String,
    /// 任务描述。
    pub description: String,
    /// 查询/提示词。
    pub query: String,
    /// Session ID。
    pub session_id: String,
    /// 任务状态。
    pub state: TaskState,
    /// 是否后台化。
    pub is_backgrounded: bool,
    /// 是否异步启动。
    pub was_async_spawn: bool,
    /// 工具调用次数。
    pub tool_call_count: usize,
    /// 输入 Token 数。
    pub input_tokens: u64,
    /// 输出 Token 数。
    pub output_tokens: u64,
    /// 当前工具（可选）。
    pub current_tool: Option<String>,
    /// 结果摘要（可选）。
    pub result_summary: Option<String>,
    /// 完整结果（可选）。
    pub full_result: Option<String>,
    /// 父任务 ID（可选）。
    pub parent_task_id: Option<String>,
    /// 团队 ID（可选）。
    pub team_id: Option<String>,
    /// 待处理消息列表。
    pub pending_messages: Vec<PendingMessage>,
    /// 最近活动列表。
    pub recent_activities: Vec<ToolActivity>,
    /// 创建时间。
    pub created_at: DateTime<Utc>,
    /// 开始时间（可选）。
    pub started_at: Option<DateTime<Utc>>,
    /// 完成时间（可选）。
    pub completed_at: Option<DateTime<Utc>>,
    /// 执行时长（毫秒）。
    pub duration_ms: Option<u64>,
}

impl TaskInfo {
    /// 创建新的任务信息。
    pub fn new(
        task_id: String,
        agent_type: String,
        description: String,
        query: String,
        session_id: String,
    ) -> Self {
        Self {
            task_id,
            agent_type,
            description,
            query,
            session_id,
            state: TaskState::Pending,
            is_backgrounded: false,
            was_async_spawn: false,
            tool_call_count: 0,
            input_tokens: 0,
            output_tokens: 0,
            current_tool: None,
            result_summary: None,
            full_result: None,
            parent_task_id: None,
            team_id: None,
            pending_messages: Vec::new(),
            recent_activities: Vec::new(),
            created_at: Utc::now(),
            started_at: None,
            completed_at: None,
            duration_ms: None,
        }
    }

    /// 是否正在运行。
    pub fn is_running(&self) -> bool {
        self.state == TaskState::Running
    }

    /// 是否已完成。
    pub fn is_completed(&self) -> bool {
        self.state == TaskState::Completed
    }

    /// 是否失败。
    pub fn is_failed(&self) -> bool {
        self.state == TaskState::Failed
    }

    /// 进度百分比（基于 tool_call_count）。
    pub fn progress_percent(&self) -> Option<u32> {
        // 工具调用数只能提供粗略进度估计，超过估计总量后封顶为 100%。
        let estimated_total = 10;
        if self.tool_call_count > 0 {
            Some(std::cmp::min(
                100,
                self.tool_call_count as u32 * 100 / estimated_total,
            ))
        } else {
            None
        }
    }
}

/// Task Manager 事件。
#[derive(Debug, Clone)]
pub enum TaskManagerEvent {
    /// 任务创建。
    TaskCreated { task_id: String },
    /// 任务开始。
    TaskStarted { task_id: String },
    /// 任务完成。
    TaskCompleted { task_id: String, success: bool },
    /// 任务失败。
    TaskFailed { task_id: String, error: String },
    /// 任务被杀。
    TaskKilled { task_id: String },
    /// 任务后台化。
    TaskBackgrounded { task_id: String },
    /// 进度更新。
    ProgressUpdated { task_id: String },
}

/// Task Manager。
///
/// 管理后台任务的生命周期，支持：
/// - 任务创建/启动/完成/失败/杀死
/// - 后台化任务
/// - 进度更新
/// - 消息队列
/// - 并发限制
pub struct TaskManager {
    /// 任务存储。
    tasks: RwLock<HashMap<String, TaskInfo>>,
    /// 最大并发数。
    pub max_concurrent: usize,
    /// 事件发送器（可选）。
    event_tx: Option<mpsc::UnboundedSender<TaskManagerEvent>>,
}

impl TaskManager {
    /// 创建新的 Task Manager。
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            tasks: RwLock::new(HashMap::new()),
            max_concurrent,
            event_tx: None,
        }
    }

    /// 创建默认并发数（4）的 Task Manager。
    pub fn default_concurrent() -> Self {
        Self::new(4)
    }

    /// 设置事件通道。
    pub fn with_event_channel(mut self, tx: mpsc::UnboundedSender<TaskManagerEvent>) -> Self {
        self.event_tx = Some(tx);
        self
    }

    /// 发送事件。
    fn emit_event(&self, event: TaskManagerEvent) {
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(event);
        }
    }

    /// 创建新任务。
    pub fn create_task(&self, info: TaskInfo) -> Result<String, String> {
        let task_id = info.task_id.clone();
        {
            let mut tasks = write_tasks(&self.tasks);
            if tasks.contains_key(&task_id) {
                return Err(format!("Task already exists: {task_id}"));
            }
            tasks.insert(task_id.clone(), info);
        }
        self.emit_event(TaskManagerEvent::TaskCreated {
            task_id: task_id.clone(),
        });
        Ok(task_id)
    }

    /// 启动任务。
    pub fn start_task(&self, task_id: &str) -> Result<(), String> {
        let mut tasks = write_tasks(&self.tasks);
        let state = tasks
            .get(task_id)
            .map(|task| task.state)
            .ok_or_else(|| format!("Task not found: {task_id}"))?;
        if state == TaskState::Running {
            return Ok(());
        }
        if state.is_terminal() {
            // 终态任务不可重启，避免重复执行或覆盖最终结果。
            return Err(format!("Cannot restart terminal task: {task_id}"));
        }
        let running = tasks
            .values()
            .filter(|task| task.state == TaskState::Running)
            .count();
        if running >= self.max_concurrent {
            return Err(format!(
                "Maximum concurrent task limit reached: {}",
                self.max_concurrent
            ));
        }
        let task = tasks
            .get_mut(task_id)
            .ok_or_else(|| format!("Task disappeared while starting: {task_id}"))?;
        task.state = TaskState::Running;
        task.started_at = Some(Utc::now());
        drop(tasks);
        self.emit_event(TaskManagerEvent::TaskStarted {
            task_id: task_id.to_string(),
        });
        Ok(())
    }

    /// 完成任务。
    pub fn complete_task(
        &self,
        task_id: &str,
        success: bool,
        summary: &str,
        full_result: &str,
    ) -> Result<(), String> {
        let mut tasks = write_tasks(&self.tasks);
        match tasks.get_mut(task_id) {
            Some(task) => {
                if task.state != TaskState::Running {
                    return Err(format!(
                        "Cannot complete task {task_id} from state {:?}",
                        task.state
                    ));
                }
                task.state = if success {
                    TaskState::Completed
                } else {
                    TaskState::Failed
                };
                task.result_summary = Some(summary.to_string());
                task.full_result = Some(full_result.to_string());
                task.completed_at = Some(Utc::now());
                if let Some(started) = task.started_at {
                    task.duration_ms = Some(
                        (Utc::now() - started)
                            .num_milliseconds()
                            .max(0)
                            .try_into()
                            .unwrap_or(u64::MAX),
                    );
                }
            }
            None => return Err(format!("Task not found: {}", task_id)),
        }
        self.emit_event(TaskManagerEvent::TaskCompleted {
            task_id: task_id.to_string(),
            success,
        });
        Ok(())
    }

    /// 杀死任务。
    pub fn kill_task(&self, task_id: &str) -> Result<(), String> {
        let mut tasks = write_tasks(&self.tasks);
        match tasks.get_mut(task_id) {
            Some(task) => {
                if task.state.is_terminal() {
                    // 终态任务无需重复杀死，调用保持幂等。
                    return Ok(()); // 已经是终态
                }
                task.state = TaskState::Killed;
                task.completed_at = Some(Utc::now());
            }
            None => return Err(format!("Task not found: {}", task_id)),
        }
        self.emit_event(TaskManagerEvent::TaskKilled {
            task_id: task_id.to_string(),
        });
        Ok(())
    }

    /// 后台化任务。
    pub fn background_task(&self, task_id: &str) -> Result<bool, String> {
        let mut tasks = write_tasks(&self.tasks);
        match tasks.get_mut(task_id) {
            Some(task) => {
                if task.is_backgrounded {
                    return Ok(false); // 已经后台化
                }
                task.is_backgrounded = true;
            }
            None => return Err(format!("Task not found: {}", task_id)),
        }
        self.emit_event(TaskManagerEvent::TaskBackgrounded {
            task_id: task_id.to_string(),
        });
        Ok(true)
    }

    /// 更新进度。
    pub fn update_progress(
        &self,
        task_id: &str,
        tool_name: &str,
        activity: Option<ToolActivity>,
        input_tokens: u64,
        output_tokens: u64,
    ) -> Result<(), String> {
        let mut tasks = write_tasks(&self.tasks);
        match tasks.get_mut(task_id) {
            Some(task) => {
                task.current_tool = Some(tool_name.to_string());
                task.tool_call_count = task.tool_call_count.saturating_add(1);
                task.input_tokens = task.input_tokens.saturating_add(input_tokens);
                task.output_tokens = task.output_tokens.saturating_add(output_tokens);
                if let Some(activity) = activity {
                    task.recent_activities.push(activity);
                    // 仅保留最近五条活动，避免长任务无限增长内存占用。
                    if task.recent_activities.len() > 5 {
                        task.recent_activities.remove(0);
                    }
                }
            }
            None => return Err(format!("Task not found: {}", task_id)),
        }
        self.emit_event(TaskManagerEvent::ProgressUpdated {
            task_id: task_id.to_string(),
        });
        Ok(())
    }

    /// 队列消息。
    pub fn queue_message(&self, task_id: &str, msg: PendingMessage) -> Result<(), String> {
        let mut tasks = write_tasks(&self.tasks);
        match tasks.get_mut(task_id) {
            Some(task) => {
                task.pending_messages.push(msg);
            }
            None => return Err(format!("Task not found: {}", task_id)),
        }
        Ok(())
    }

    /// 取出消息。
    pub fn drain_messages(&self, task_id: &str) -> Result<Vec<PendingMessage>, String> {
        let mut tasks = write_tasks(&self.tasks);
        match tasks.get_mut(task_id) {
            Some(task) => Ok(std::mem::take(&mut task.pending_messages)),
            None => Err(format!("Task not found: {}", task_id)),
        }
    }

    /// 是否可以接受新任务。
    pub fn can_accept(&self) -> bool {
        self.running_count() < self.max_concurrent
    }

    /// 获取运行中的任务数。
    pub fn running_count(&self) -> usize {
        let tasks = read_tasks(&self.tasks);
        tasks
            .values()
            .filter(|t| t.state == TaskState::Running)
            .count()
    }

    /// 获取所有任务数。
    pub fn len(&self) -> usize {
        read_tasks(&self.tasks).len()
    }

    /// 检查是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 获取任务信息。
    pub fn get_task(&self, task_id: &str) -> Option<TaskInfo> {
        read_tasks(&self.tasks).get(task_id).cloned()
    }

    /// 获取所有任务。
    pub fn all_tasks(&self) -> Vec<TaskInfo> {
        read_tasks(&self.tasks).values().cloned().collect()
    }

    /// 获取运行中的任务。
    pub fn running_tasks(&self) -> Vec<TaskInfo> {
        read_tasks(&self.tasks)
            .values()
            .filter(|t| t.state == TaskState::Running)
            .cloned()
            .collect()
    }

    /// 清理已完成的任务。
    pub fn cleanup_completed(&self) -> usize {
        let mut tasks = write_tasks(&self.tasks);
        let before = tasks.len();
        tasks.retain(|_, t| !t.state.is_terminal());
        before - tasks.len()
    }
}

impl Default for TaskManager {
    fn default() -> Self {
        Self::default_concurrent()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn task_state_is_terminal() {
        assert!(TaskState::Completed.is_terminal());
        assert!(TaskState::Failed.is_terminal());
        assert!(TaskState::Killed.is_terminal());
        assert!(!TaskState::Pending.is_terminal());
        assert!(!TaskState::Running.is_terminal());
    }

    #[test]
    fn task_info_new() {
        let info = TaskInfo::new(
            "task-1".to_string(),
            "Explore".to_string(),
            "Test task".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        assert_eq!(info.task_id, "task-1");
        assert_eq!(info.state, TaskState::Pending);
        assert!(!info.is_backgrounded);
    }

    #[test]
    fn task_manager_create_and_start() {
        let manager = TaskManager::default_concurrent();
        let info = TaskInfo::new(
            "task-1".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        let task_id = manager.create_task(info).unwrap();

        manager.start_task(&task_id).unwrap();
        let task = manager.get_task(&task_id).unwrap();
        assert_eq!(task.state, TaskState::Running);
    }

    #[test]
    fn task_manager_complete() {
        let manager = TaskManager::default_concurrent();
        let info = TaskInfo::new(
            "task-1".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        let task_id = manager.create_task(info).unwrap();
        manager.start_task(&task_id).unwrap();

        manager
            .complete_task(&task_id, true, "Done", "Full result")
            .unwrap();
        let task = manager.get_task(&task_id).unwrap();
        assert_eq!(task.state, TaskState::Completed);
        assert!(task.is_completed());
    }

    #[test]
    fn task_manager_background() {
        let manager = TaskManager::default_concurrent();
        let info = TaskInfo::new(
            "task-1".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        let task_id = manager.create_task(info).unwrap();

        let first = manager.background_task(&task_id).unwrap();
        assert!(first);

        let second = manager.background_task(&task_id).unwrap();
        assert!(!second); // 已经后台化
    }

    #[test]
    fn task_manager_queue_and_drain_messages() {
        let manager = TaskManager::default_concurrent();
        let info = TaskInfo::new(
            "task-1".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        let task_id = manager.create_task(info).unwrap();

        let msg = PendingMessage {
            content: "Test message".to_string(),
            from: Some("parent".to_string()),
            msg_type: "task_assignment".to_string(),
            timestamp_ms: 1000,
        };
        manager.queue_message(&task_id, msg).unwrap();

        let drained = manager.drain_messages(&task_id).unwrap();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].content, "Test message");

        // 再次 drain 应该为空
        let drained2 = manager.drain_messages(&task_id).unwrap();
        assert!(drained2.is_empty());
    }

    #[test]
    fn task_manager_max_concurrent() {
        let manager = TaskManager::new(2);

        let info1 = TaskInfo::new(
            "task-1".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        let info2 = TaskInfo::new(
            "task-2".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        let info3 = TaskInfo::new(
            "task-3".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );

        manager.create_task(info1).unwrap();
        manager.create_task(info2).unwrap();

        manager.start_task("task-1").unwrap();
        manager.start_task("task-2").unwrap();

        assert!(!manager.can_accept()); // 已达上限

        manager.create_task(info3).unwrap();
        assert!(!manager.can_accept()); // 运行中已达上限
    }

    #[test]
    fn task_manager_cleanup() {
        let manager = TaskManager::default_concurrent();
        let info1 = TaskInfo::new(
            "task-1".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );
        let info2 = TaskInfo::new(
            "task-2".to_string(),
            "Explore".to_string(),
            "Test".to_string(),
            "query".to_string(),
            "session-1".to_string(),
        );

        manager.create_task(info1).unwrap();
        manager.create_task(info2).unwrap();
        manager.start_task("task-1").unwrap();
        manager
            .complete_task("task-1", true, "Done", "Result")
            .unwrap();

        assert_eq!(manager.len(), 2);

        let cleaned = manager.cleanup_completed();
        assert_eq!(cleaned, 1);
        assert_eq!(manager.len(), 1);
    }

    #[test]
    fn start_task_atomically_enforces_limit_and_terminal_state() {
        let manager = TaskManager::new(1);
        for id in ["task-1", "task-2"] {
            manager
                .create_task(TaskInfo::new(
                    id.into(),
                    "Explore".into(),
                    "Test".into(),
                    "query".into(),
                    "session-1".into(),
                ))
                .unwrap();
        }

        manager.start_task("task-1").unwrap();
        assert!(manager.start_task("task-2").is_err());
        manager
            .complete_task("task-1", true, "Done", "Result")
            .unwrap();
        assert!(manager.start_task("task-1").is_err());
        manager.start_task("task-2").unwrap();
        assert_eq!(manager.running_count(), 1);
    }

    #[test]
    fn duplicate_ids_and_invalid_completion_transitions_are_rejected() {
        let manager = TaskManager::default_concurrent();
        let task = || {
            TaskInfo::new(
                "same-id".into(),
                "Explore".into(),
                "Test".into(),
                "query".into(),
                "session-1".into(),
            )
        };
        manager.create_task(task()).unwrap();
        assert!(manager.create_task(task()).is_err());
        assert!(
            manager
                .complete_task("same-id", true, "Done", "Result")
                .is_err()
        );
        manager.start_task("same-id").unwrap();
        manager
            .complete_task("same-id", true, "Done", "Result")
            .unwrap();
        assert!(
            manager
                .complete_task("same-id", false, "rewrite", "rewrite")
                .is_err()
        );
        assert!(manager.get_task("same-id").unwrap().is_completed());
    }

    #[test]
    fn manager_recovers_poisoned_task_lock() {
        let manager = TaskManager::default_concurrent();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _tasks = manager.tasks.write().expect("initial task lock");
            panic!("poison task lock");
        }));

        manager
            .create_task(TaskInfo::new(
                "task-1".into(),
                "Explore".into(),
                "Test".into(),
                "query".into(),
                "session-1".into(),
            ))
            .unwrap();
        manager.start_task("task-1").unwrap();
        assert_eq!(manager.running_count(), 1);
        assert_eq!(manager.all_tasks().len(), 1);
    }

    #[test]
    fn progress_counters_saturate_and_clock_rollback_does_not_wrap_duration() {
        let manager = TaskManager::default_concurrent();
        let mut info = TaskInfo::new(
            "task-1".into(),
            "Explore".into(),
            "Test".into(),
            "query".into(),
            "session-1".into(),
        );
        info.state = TaskState::Running;
        info.tool_call_count = usize::MAX;
        info.input_tokens = u64::MAX;
        info.output_tokens = u64::MAX;
        info.started_at = Some(Utc::now() + chrono::Duration::seconds(10));
        manager.create_task(info).unwrap();

        manager
            .update_progress("task-1", "Read", None, u64::MAX, u64::MAX)
            .unwrap();
        manager
            .complete_task("task-1", true, "Done", "Result")
            .unwrap();
        let task = manager.get_task("task-1").unwrap();
        assert_eq!(task.tool_call_count, usize::MAX);
        assert_eq!(task.input_tokens, u64::MAX);
        assert_eq!(task.output_tokens, u64::MAX);
        assert_eq!(task.duration_ms, Some(0));
    }
}
