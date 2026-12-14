use crate::{
    Task, TaskError, TaskGraph, TaskId, TaskKind, TaskOutput, TaskPriority, TaskProgress,
    TaskStatus, TaskTag,
};
use poem_i18n::{t, t_with_params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

/// 旧版任务 notified 标志在 Rust metadata 中的兼容键。
pub const TASK_METADATA_NOTIFIED_KEY: &str = "notified";

/// 任务管理器。
#[derive(Debug, Clone, Default)]
pub struct TaskManager {
    tasks: BTreeMap<TaskId, Task>,
    /// 总任务数计数器。
    total_created: u64,
    /// 总完成数。
    total_completed: u64,
    /// 总失败数。
    total_failed: u64,
    pub(crate) persistence: crate::snapshot_persistence::SnapshotPersistence,
}

impl TaskManager {
    fn ensure_unique(&self, id: &TaskId) -> Result<(), TaskError> {
        if self.tasks.contains_key(id) {
            return Err(TaskError::InvalidInput {
                reason: t_with_params("task.manager.duplicateId", &[("id", id.as_str())]),
            });
        }
        Ok(())
    }

    /// 创建任务。
    pub fn create(
        &mut self,
        id: TaskId,
        title: impl Into<String>,
        kind: TaskKind,
        cancelled: bool,
    ) -> Result<(), TaskError> {
        self.create_detailed(id, title, "", None, None, kind, cancelled)
    }

    /// 创建带详细字段的任务。
    #[allow(clippy::too_many_arguments)]
    pub fn create_detailed(
        &mut self,
        id: TaskId,
        title: impl Into<String>,
        description: impl Into<String>,
        active_form: Option<String>,
        owner: Option<String>,
        kind: TaskKind,
        cancelled: bool,
    ) -> Result<(), TaskError> {
        if cancelled {
            return Err(TaskError::Cancelled);
        }
        self.ensure_unique(&id)?;
        let title = title.into();
        let description = description.into();
        self.total_created = self.total_created.saturating_add(1);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.tasks.insert(
            id.clone(),
            Task {
                id,
                title,
                description,
                active_form,
                owner,
                kind,
                status: TaskStatus::Pending,
                is_background: false,
                depends_on: Vec::new(),
                blocks: Vec::new(),
                output: TaskOutput::default(),
                log: Vec::new(),
                priority: TaskPriority::Normal,
                progress: None,
                tags: Vec::new(),
                metadata: HashMap::new(),
                retry_count: 0,
                max_retries: 0,
                created_at_ms: now_ms,
                started_at_ms: None,
                finished_at_ms: None,
            },
        );
        Ok(())
    }

    /// 创建后台任务。
    pub fn create_background(
        &mut self,
        id: TaskId,
        title: impl Into<String>,
        kind: TaskKind,
        depends_on: Vec<TaskId>,
    ) -> Result<(), TaskError> {
        self.ensure_unique(&id)?;
        if depends_on.iter().any(|dependency| dependency == &id) {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.cannotBlockSelf"),
            });
        }
        // 在持久化任务之前验证预期的图。缺失的依赖项仍然可以
        // 表示用于恢复/审计（它们是一种独特的等待状态），
        // 而已知任务之间的任何循环都会被拒绝。
        let title = title.into();
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let prospective_task = Task {
            id: id.clone(),
            title: title.clone(),
            description: String::new(),
            active_form: None,
            owner: None,
            kind: kind.clone(),
            status: TaskStatus::Pending,
            is_background: true,
            depends_on: depends_on.clone(),
            blocks: Vec::new(),
            output: TaskOutput::default(),
            log: Vec::new(),
            priority: TaskPriority::Normal,
            progress: None,
            tags: Vec::new(),
            metadata: HashMap::new(),
            retry_count: 0,
            max_retries: 0,
            created_at_ms: now_ms,
            started_at_ms: None,
            finished_at_ms: None,
        };
        let mut prospective = self.tasks.values().cloned().collect::<Vec<_>>();
        prospective.push(prospective_task.clone());
        if TaskGraph::from_tasks(&prospective).has_cycle() {
            return Err(TaskError::InvalidInput {
                reason: t("task.error.cycleDetected"),
            });
        }
        self.total_created = self.total_created.saturating_add(1);
        self.tasks.insert(id, prospective_task);
        Ok(())
    }

    /// 按旧版 `registerAsyncAgent`/`registerAgentForeground` 语义创建 local agent 任务。
    ///
    /// TS 的 `LocalAgentTaskState` 在注册时保存 `prompt`，后台注册会立即进入
    /// `running`。Rust 用 metadata 承载这些 TS 专属字段，供 TaskOutput 等兼容层读取。
    pub fn create_local_agent_for_lifecycle(
        &mut self,
        id: TaskId,
        description: impl Into<String>,
        prompt: impl Into<String>,
        is_backgrounded: bool,
        running: bool,
    ) -> Result<(), TaskError> {
        let description = description.into();
        let prompt = prompt.into();
        self.create_detailed(
            id.clone(),
            description.clone(),
            description,
            None,
            None,
            TaskKind::Agent,
            false,
        )?;
        let task = self.tasks.get_mut(&id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.is_background = is_backgrounded;
        task.metadata
            .insert("prompt".to_string(), Value::String(prompt));
        task.metadata
            .insert("isBackgrounded".to_string(), Value::Bool(is_backgrounded));
        task.metadata
            .insert("retrieved".to_string(), Value::Bool(false));
        if running {
            task.status = TaskStatus::Running;
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            task.started_at_ms = Some(now_ms);
            task.log.push("agent_lifecycle:registered".to_string());
        }
        Ok(())
    }

    /// 按旧版 `registerRemoteAgentTask(...)` 语义创建 remote agent 任务。
    ///
    /// TS 的 `RemoteAgentTaskState` 把 CCR session 身份、原始 command 和若干
    /// 任务标志保存在任务状态上。Rust 通用任务模型用 metadata 承载这些
    /// remote 专属字段，供 TaskOutput、TaskStop 和恢复/通知规划层读取。
    #[allow(clippy::too_many_arguments)]
    pub fn create_remote_agent_for_lifecycle(
        &mut self,
        id: TaskId,
        remote_task_type: impl Into<String>,
        session_id: impl Into<String>,
        title: impl Into<String>,
        command: impl Into<String>,
        tool_use_id: Option<String>,
        is_remote_review: Option<bool>,
        is_ultraplan: Option<bool>,
        is_long_running: Option<bool>,
        remote_task_metadata: Option<Value>,
        running: bool,
    ) -> Result<(), TaskError> {
        let remote_task_type = remote_task_type.into();
        let session_id = session_id.into();
        let title = title.into();
        let command = command.into();
        self.create_detailed(
            id.clone(),
            title.clone(),
            title.clone(),
            None,
            None,
            TaskKind::RemoteAgent,
            false,
        )?;
        let task = self.tasks.get_mut(&id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.is_background = true;
        task.metadata.insert(
            "remoteTaskType".to_string(),
            Value::String(remote_task_type),
        );
        task.metadata
            .insert("sessionId".to_string(), Value::String(session_id));
        task.metadata
            .insert("command".to_string(), Value::String(command));
        task.metadata
            .insert("title".to_string(), Value::String(title));
        task.metadata
            .insert(TASK_METADATA_NOTIFIED_KEY.to_string(), Value::Bool(false));
        if let Some(tool_use_id) = tool_use_id.filter(|value| !value.is_empty()) {
            task.metadata
                .insert("toolUseId".to_string(), Value::String(tool_use_id));
        }
        if let Some(is_remote_review) = is_remote_review {
            task.metadata
                .insert("isRemoteReview".to_string(), Value::Bool(is_remote_review));
        }
        if let Some(is_ultraplan) = is_ultraplan {
            task.metadata
                .insert("isUltraplan".to_string(), Value::Bool(is_ultraplan));
        }
        if let Some(is_long_running) = is_long_running {
            task.metadata
                .insert("isLongRunning".to_string(), Value::Bool(is_long_running));
        }
        if let Some(remote_task_metadata) = remote_task_metadata {
            task.metadata
                .insert("remoteTaskMetadata".to_string(), remote_task_metadata);
        }
        if running {
            task.status = TaskStatus::Running;
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            task.started_at_ms = Some(now_ms);
            task.log
                .push("remote_agent_lifecycle:registered".to_string());
        }
        Ok(())
    }

    /// 创建带优先级的任务。
    pub fn create_with_priority(
        &mut self,
        id: TaskId,
        title: impl Into<String>,
        kind: TaskKind,
        priority: TaskPriority,
    ) -> Result<(), TaskError> {
        self.ensure_unique(&id)?;
        let title = title.into();
        self.total_created = self.total_created.saturating_add(1);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.tasks.insert(
            id.clone(),
            Task {
                id,
                title,
                description: String::new(),
                active_form: None,
                owner: None,
                kind,
                status: TaskStatus::Pending,
                is_background: false,
                depends_on: Vec::new(),
                blocks: Vec::new(),
                output: TaskOutput::default(),
                log: Vec::new(),
                priority,
                progress: None,
                tags: Vec::new(),
                metadata: HashMap::new(),
                retry_count: 0,
                max_retries: 0,
                created_at_ms: now_ms,
                started_at_ms: None,
                finished_at_ms: None,
            },
        );
        Ok(())
    }

    /// 启动任务（如果依赖已满足）。
    pub fn start(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let completed: Vec<TaskId> = self
            .tasks
            .values()
            .filter(|t| matches!(t.status, TaskStatus::Finished))
            .map(|t| t.id.clone())
            .collect();

        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;

        if !matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled) {
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.manager.startStateError",
                    &[("status", task.status.as_legacy_str())],
                ),
            });
        }

        if !task.can_start(&completed) {
            return Err(TaskError::DependencyNotMet);
        }

        task.status = TaskStatus::Running;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.started_at_ms = Some(now_ms);
        task.log.push("started".to_string());
        Ok(())
    }

    /// 按旧版 TaskUpdateTool 语义直接标记任务为进行中。
    ///
    /// 旧 TypeScript `updateTask` 只是把 `status` 字段写入任务文件，不会在
    /// `status: "in_progress"` 时重新校验 `blockedBy` 依赖是否已完成。该方法只供
    /// TaskUpdateTool 的协议兼容路径使用；真实调度启动仍应使用 `start`。
    pub fn mark_in_progress_for_update(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.status = TaskStatus::Running;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.started_at_ms = Some(now_ms);
        task.log.push("status_updated:in_progress".to_string());
        Ok(())
    }

    /// 按旧版 TaskUpdateTool 语义直接标记任务为完成。
    ///
    /// 旧 TypeScript `updateTask` 对 `status: "completed"` 只是写入任务文件，不要求
    /// 任务已处于运行中。该方法只供 TaskUpdateTool 的协议兼容路径使用；真实调度完成
    /// 仍应使用 `finish`，以保留运行态约束。
    pub fn mark_completed_for_update(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let was_finished = task.status == TaskStatus::Finished;
        task.status = TaskStatus::Finished;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        task.log.push("status_updated:completed".to_string());
        if !was_finished {
            self.total_completed = self.total_completed.saturating_add(1);
        }
        Ok(())
    }

    /// 按旧版 LocalAgentTask 生命周期语义标记 agent 任务完成。
    ///
    /// TS `completeAgentTask` 本质上是 AppState 状态写入：后台 AgentTool 在
    /// `finalizeAgentTool` 后必须先把任务切到终态，让 `TaskOutput(block=true)`
    /// 立即解除等待；后续 handoff classifier、worktree cleanup 和 notification
    /// 都不能阻塞这个终态转换。该方法只供 AgentTool/LocalAgentTask 兼容路径使用，
    /// 不放宽真实调度器的 `finish` 运行态约束。
    ///
    /// 返回值表示本次是否实际改变了任务状态；已处于任何终态时按 TS no-op 处理。
    pub fn mark_agent_completed_for_lifecycle(&mut self, id: &TaskId) -> Result<bool, TaskError> {
        self.mark_agent_completed_with_result_for_lifecycle(id, None)
    }

    /// 按旧版 `completeAgentTask(result)` 语义完成 agent，并保存 TaskOutput 需要的
    /// clean result。`result` 为空时只执行旧的终态转换。
    pub fn mark_agent_completed_with_result_for_lifecycle(
        &mut self,
        id: &TaskId,
        result: Option<String>,
    ) -> Result<bool, TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.kind != TaskKind::Agent {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.agentLifecycleCompleteOnly"),
            });
        }
        if task.is_terminal() {
            return Ok(false);
        }
        task.status = TaskStatus::Finished;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        if let Some(result) = result.filter(|value| !value.is_empty()) {
            task.metadata
                .insert("result".to_string(), Value::String(result));
        }
        task.log.push("agent_lifecycle:completed".to_string());
        self.total_completed = self.total_completed.saturating_add(1);
        Ok(true)
    }

    /// 将已完成（Finished）的 agent 后台任务重新打开为 Running，用于 GUI 追加消息后
    /// 复活同一个 worker。只接受 `Finished`；清除 `finished_at_ms` 并保留
    /// `is_background`。其它状态（失败、停止、运行中等）一律拒绝。
    pub fn reopen_agent_for_lifecycle(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.kind != TaskKind::Agent {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.agentLifecycleCompleteOnly"),
            });
        }
        if task.status != TaskStatus::Finished {
            return Err(TaskError::InvalidInput {
                reason: format!(
                    "only completed agent tasks can be reopened: {}",
                    task.status.as_legacy_str()
                ),
            });
        }
        task.status = TaskStatus::Running;
        task.finished_at_ms = None;
        task.log.push("agent_lifecycle:reopened".to_string());
        self.total_completed = self.total_completed.saturating_sub(1);
        Ok(())
    }

    /// 按旧版 LocalAgentTask 生命周期语义标记 agent 任务失败。
    ///
    /// 已处于终态时 no-op，避免后台 catch/finally 或用户停止路径重复覆盖状态。
    pub fn mark_agent_failed_for_lifecycle(
        &mut self,
        id: &TaskId,
        reason: impl Into<String>,
    ) -> Result<bool, TaskError> {
        self.mark_agent_failed_with_error_for_lifecycle(id, reason.into())
    }

    /// 按旧版 `failAgentTask(taskId, error)` 语义失败 agent，并保存 error 字段。
    pub fn mark_agent_failed_with_error_for_lifecycle(
        &mut self,
        id: &TaskId,
        error: impl Into<String>,
    ) -> Result<bool, TaskError> {
        let error = error.into();
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.kind != TaskKind::Agent {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.agentLifecycleFailOnly"),
            });
        }
        if task.is_terminal() {
            return Ok(false);
        }
        task.status = TaskStatus::Failed;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        if !error.is_empty() {
            task.metadata
                .insert("error".to_string(), Value::String(error.clone()));
        }
        task.log.push(format!("agent_lifecycle:failed: {error}"));
        self.total_failed = self.total_failed.saturating_add(1);
        Ok(true)
    }

    /// 按旧版 LocalAgentTask `killAsyncAgent` 语义标记 agent 任务停止。
    ///
    /// 已完成、失败或已停止时 no-op；这样 TaskStop 先设置 killed 后，AgentTool
    /// catch handler 仍可继续生成通知而不会再次改写任务状态。
    pub fn mark_agent_stopped_for_lifecycle(&mut self, id: &TaskId) -> Result<bool, TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.kind != TaskKind::Agent {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.agentLifecycleStopOnly"),
            });
        }
        if task.is_terminal() {
            return Ok(false);
        }
        task.status = TaskStatus::Stopped;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        task.log.push("agent_lifecycle:stopped".to_string());
        Ok(true)
    }

    /// 按旧版 RemoteAgentTask 生命周期语义完成远程 agent。
    ///
    /// `result` 会写入 metadata["result"]，供 TaskOutput/通知层读取。已处于终态时
    /// no-op，避免轮询器重复收到完成事件后覆盖首次结果。
    pub fn mark_remote_agent_completed_for_lifecycle(
        &mut self,
        id: &TaskId,
        result: Option<String>,
    ) -> Result<bool, TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.kind != TaskKind::RemoteAgent {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.remoteAgentLifecycleCompleteOnly"),
            });
        }
        if task.is_terminal() {
            return Ok(false);
        }
        task.status = TaskStatus::Finished;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        if let Some(result) = result.filter(|value| !value.is_empty()) {
            task.metadata
                .insert("result".to_string(), Value::String(result));
        }
        task.log
            .push("remote_agent_lifecycle:completed".to_string());
        self.total_completed = self.total_completed.saturating_add(1);
        Ok(true)
    }

    /// 按旧版 RemoteAgentTask 生命周期语义标记远程 agent 失败。
    pub fn mark_remote_agent_failed_for_lifecycle(
        &mut self,
        id: &TaskId,
        error: impl Into<String>,
    ) -> Result<bool, TaskError> {
        let error = error.into();
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.kind != TaskKind::RemoteAgent {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.remoteAgentLifecycleFailOnly"),
            });
        }
        if task.is_terminal() {
            return Ok(false);
        }
        task.status = TaskStatus::Failed;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        if !error.is_empty() {
            task.metadata
                .insert("error".to_string(), Value::String(error.clone()));
        }
        task.log
            .push(format!("remote_agent_lifecycle:failed: {error}"));
        self.total_failed = self.total_failed.saturating_add(1);
        Ok(true)
    }

    /// 按旧版 RemoteAgentTask 生命周期语义标记远程 agent 停止。
    pub fn mark_remote_agent_stopped_for_lifecycle(
        &mut self,
        id: &TaskId,
    ) -> Result<bool, TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.kind != TaskKind::RemoteAgent {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.remoteAgentLifecycleStopOnly"),
            });
        }
        if task.is_terminal() {
            return Ok(false);
        }
        task.status = TaskStatus::Stopped;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        task.log.push("remote_agent_lifecycle:stopped".to_string());
        Ok(true)
    }

    /// 完成任务。
    pub fn finish(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.status != TaskStatus::Running {
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.manager.finishStateError",
                    &[("status", task.status.as_legacy_str())],
                ),
            });
        }
        task.status = TaskStatus::Finished;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        task.log.push("finished".to_string());
        self.total_completed = self.total_completed.saturating_add(1);
        Ok(())
    }

    /// 标记任务为待处理。
    ///
    /// `id` 是任务 ID；函数会清理运行/结束时间并记录日志。
    pub fn mark_pending(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.status = TaskStatus::Pending;
        task.started_at_ms = None;
        task.finished_at_ms = None;
        task.log.push("pending".to_string());
        Ok(())
    }

    /// 标记任务失败。
    pub fn fail(&mut self, id: &TaskId, reason: impl Into<String>) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if !matches!(task.status, TaskStatus::Running | TaskStatus::Paused) {
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.manager.failStateError",
                    &[("status", task.status.as_legacy_str())],
                ),
            });
        }
        task.status = TaskStatus::Failed;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        task.log.push(format!("failed: {}", reason.into()));
        self.total_failed = self.total_failed.saturating_add(1);
        Ok(())
    }

    /// 重试失败的任务。
    pub fn retry(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if !task.can_retry() {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.cannotRetry"),
            });
        }
        task.retry_count += 1;
        task.status = TaskStatus::Pending;
        task.finished_at_ms = None;
        task.log.push(format!("retry #{}", task.retry_count));
        Ok(())
    }

    /// 暂停任务。
    pub fn pause(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.status != TaskStatus::Running {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.pauseRunningOnly"),
            });
        }
        task.status = TaskStatus::Paused;
        task.log.push("paused".to_string());
        Ok(())
    }

    /// 恢复任务。
    pub fn resume(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task.status != TaskStatus::Paused {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.resumePausedOnly"),
            });
        }
        task.status = TaskStatus::Running;
        task.log.push("resumed".to_string());
        Ok(())
    }

    /// 追加任务输出。
    pub fn append_output(
        &mut self,
        id: &TaskId,
        stdout: &str,
        stderr: &str,
    ) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.output.push_stdout(stdout);
        task.output.push_stderr(stderr);
        Ok(())
    }

    /// 更新任务进度。
    pub fn update_progress(
        &mut self,
        id: &TaskId,
        current: usize,
        total: usize,
        description: impl Into<String>,
    ) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.progress = Some(TaskProgress {
            current,
            total,
            description: description.into(),
        });
        Ok(())
    }

    /// 添加任务标签。
    pub fn add_tag(&mut self, id: &TaskId, tag: impl Into<String>) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let tag = TaskTag(tag.into());
        if !task.tags.contains(&tag) {
            task.tags.push(tag);
        }
        Ok(())
    }

    /// 设置任务元数据。
    pub fn set_metadata(
        &mut self,
        id: &TaskId,
        key: impl Into<String>,
        value: impl Into<Value>,
    ) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.metadata.insert(key.into(), value.into());
        Ok(())
    }

    /// 合并旧版 TaskSchema metadata。
    ///
    /// 值为 JSON null 时删除对应键，其它任意 JSON 值会被保存。
    pub fn merge_metadata(
        &mut self,
        id: &TaskId,
        metadata: serde_json::Map<String, Value>,
    ) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        for (key, value) in metadata {
            if value.is_null() {
                task.metadata.remove(&key);
            } else {
                task.metadata.insert(key, value);
            }
        }
        task.log.push("metadata_merged".to_string());
        Ok(())
    }

    /// 按旧版任务通知语义原子标记任务已通知。
    ///
    /// TS 的 LocalAgentTask、LocalShellTask、LocalMainSessionTask 和
    /// RemoteAgentTask 都使用 `notified` 字段做 check-and-set：首次调用把
    /// `notified` 置为 true 并允许 enqueue，之后调用只返回 false 以跳过重复通知。
    /// Rust 当前任务模型没有独立字段，因此把兼容状态持久化到
    /// `metadata["notified"]`；只有布尔 true 会被视为已通知，其它旧/异常值会被
    /// 覆盖为 true。
    pub fn mark_notified_for_lifecycle(&mut self, id: &TaskId) -> Result<bool, TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if task
            .metadata
            .get(TASK_METADATA_NOTIFIED_KEY)
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(false);
        }
        task.metadata
            .insert(TASK_METADATA_NOTIFIED_KEY.to_string(), Value::Bool(true));
        task.log.push("notified".to_string());
        Ok(true)
    }

    /// 设置最大重试次数。
    pub fn set_max_retries(&mut self, id: &TaskId, max_retries: u32) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.max_retries = max_retries;
        Ok(())
    }

    /// 更新任务标题。
    ///
    /// `id` 是任务 ID；`title` 是新的任务标题。
    /// 函数只修改内存任务状态，不执行任务。
    pub fn update_title(&mut self, id: &TaskId, title: impl Into<String>) -> Result<(), TaskError> {
        let title = title.into();
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.title = title;
        task.log.push("title_updated".to_string());
        Ok(())
    }

    /// 更新任务描述。
    ///
    /// `id` 是任务 ID；`description` 是新的详细描述。
    pub fn update_description(
        &mut self,
        id: &TaskId,
        description: impl Into<String>,
    ) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.description = description.into();
        task.log.push("description_updated".to_string());
        Ok(())
    }

    /// 更新任务进行中文案。
    ///
    /// `id` 是任务 ID；`active_form` 是新的展示文本，`None` 表示清除。
    pub fn update_active_form(
        &mut self,
        id: &TaskId,
        active_form: Option<String>,
    ) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.active_form = active_form;
        task.log.push("active_form_updated".to_string());
        Ok(())
    }

    /// 更新任务所有者。
    ///
    /// `id` 是任务 ID；`owner` 是新的所有者，`None` 表示清除。
    pub fn update_owner(&mut self, id: &TaskId, owner: Option<String>) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        task.owner = owner;
        task.log.push("owner_updated".to_string());
        Ok(())
    }

    /// 记录 `from_id` 阻塞 `to_id` 的双向任务关系。
    ///
    /// 源任务的 `blocks` 会包含目标任务；目标任务的 `depends_on` 表示旧版
    /// TaskSchema 中的 `blockedBy`。
    pub fn block_task(&mut self, from_id: &TaskId, to_id: &TaskId) -> Result<bool, TaskError> {
        if from_id == to_id {
            return Err(TaskError::InvalidInput {
                reason: t("task.manager.cannotBlockSelf"),
            });
        }
        if !self.tasks.contains_key(from_id) {
            return Err(TaskError::NotFound {
                id: from_id.as_str().to_string(),
            });
        }
        if !self.tasks.contains_key(to_id) {
            return Err(TaskError::NotFound {
                id: to_id.as_str().to_string(),
            });
        }

        // 在修改双向边的任一侧之前拒绝循环。否则 `start` 会永远等待，
        // 因为循环中的每个任务都有未完成的依赖项，而图 API 只会在
        // 无效状态已被持久化后才报告问题。
        let mut prospective = self.tasks.values().cloned().collect::<Vec<_>>();
        if let Some(from) = prospective.iter_mut().find(|task| task.id == *from_id) {
            if !from.blocks.contains(to_id) {
                from.blocks.push(to_id.clone());
            }
        }
        if let Some(to) = prospective.iter_mut().find(|task| task.id == *to_id) {
            if !to.depends_on.contains(from_id) {
                to.depends_on.push(from_id.clone());
            }
        }
        if TaskGraph::from_tasks(&prospective).has_cycle() {
            return Err(TaskError::InvalidInput {
                reason: t("task.error.cycleDetected"),
            });
        }

        let mut changed = false;
        {
            let from_task = self
                .tasks
                .get_mut(from_id)
                .ok_or_else(|| TaskError::NotFound {
                    id: from_id.as_str().to_string(),
                })?;
            if !from_task.blocks.contains(to_id) {
                from_task.blocks.push(to_id.clone());
                from_task
                    .log
                    .push(format!("blocks_added:{}", to_id.as_str()));
                changed = true;
            }
        }
        {
            let to_task = self
                .tasks
                .get_mut(to_id)
                .ok_or_else(|| TaskError::NotFound {
                    id: to_id.as_str().to_string(),
                })?;
            if !to_task.depends_on.contains(from_id) {
                to_task.depends_on.push(from_id.clone());
                to_task
                    .log
                    .push(format!("blocked_by_added:{}", from_id.as_str()));
                changed = true;
            }
        }

        Ok(changed)
    }

    /// 删除任务。
    ///
    /// `id` 是任务 ID；删除成功返回 `Ok(())`，任务不存在时返回 `TaskError::NotFound`。
    pub fn delete(&mut self, id: &TaskId) -> Result<(), TaskError> {
        self.tasks.remove(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        for task in self.tasks.values_mut() {
            let old_blocks_len = task.blocks.len();
            let old_depends_len = task.depends_on.len();
            task.blocks.retain(|blocked_id| blocked_id != id);
            task.depends_on.retain(|blocked_by_id| blocked_by_id != id);
            if task.blocks.len() != old_blocks_len || task.depends_on.len() != old_depends_len {
                task.log
                    .push(format!("task_reference_removed:{}", id.as_str()));
            }
        }
        Ok(())
    }

    /// 读取任务输出。
    pub fn read_output(&self, id: &TaskId) -> Result<&TaskOutput, TaskError> {
        let task = self.tasks.get(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        Ok(&task.output)
    }

    /// 列出所有任务。
    pub fn list(&self) -> Vec<Task> {
        self.tasks.values().cloned().collect()
    }

    /// 按状态筛选任务。
    pub fn list_by_status(&self, status: TaskStatus) -> Vec<Task> {
        self.tasks
            .values()
            .filter(|t| t.status == status)
            .cloned()
            .collect()
    }

    /// 按标签筛选任务。
    pub fn list_by_tag(&self, tag: &str) -> Vec<Task> {
        self.tasks
            .values()
            .filter(|t| t.has_tag(tag))
            .cloned()
            .collect()
    }

    /// 列出后台运行中的任务。
    pub fn list_background_running(&self) -> Vec<Task> {
        self.tasks
            .values()
            .filter(|t| t.is_background_running())
            .cloned()
            .collect()
    }

    /// 生成任务恢复审计报告。
    ///
    /// 报告只读取内存任务状态，不启动任务、不修改状态。它用于 CLI 重启或远程接管时判断
    /// 哪些后台任务可以恢复展示，哪些任务需要等待依赖，哪些任务引用了缺失依赖。
    pub fn recovery_audit(&self) -> TaskRecoveryAudit {
        let completed: Vec<TaskId> = self
            .tasks
            .values()
            .filter(|task| task.status == TaskStatus::Finished)
            .map(|task| task.id.clone())
            .collect();
        let mut items = Vec::new();
        let mut resumable_background = 0;
        let mut waiting_dependencies = 0;
        let mut missing_dependencies = 0;
        let mut terminal_background = 0;
        let mut paused_background = 0;
        let mut recoverable_output_bytes = 0;

        for task in self.tasks.values().filter(|task| task.is_background) {
            let missing = task
                .depends_on
                .iter()
                .filter(|dependency| !self.tasks.contains_key(*dependency))
                .cloned()
                .collect::<Vec<_>>();
            let unmet = task
                .depends_on
                .iter()
                .filter(|dependency| {
                    self.tasks.contains_key(*dependency) && !completed.contains(*dependency)
                })
                .cloned()
                .collect::<Vec<_>>();
            let output_bytes = task.output.total_bytes();
            recoverable_output_bytes += output_bytes;
            let recovery_status = if task.is_terminal() {
                terminal_background += 1;
                TaskRecoveryStatus::Terminal
            } else if task.status == TaskStatus::Paused {
                paused_background += 1;
                TaskRecoveryStatus::Paused
            } else if !missing.is_empty() {
                missing_dependencies += 1;
                TaskRecoveryStatus::MissingDependencies
            } else if !unmet.is_empty() {
                waiting_dependencies += 1;
                TaskRecoveryStatus::WaitingDependencies
            } else {
                resumable_background += 1;
                TaskRecoveryStatus::Resumable
            };
            items.push(TaskRecoveryItem {
                id: task.id.clone(),
                status: task.status,
                recovery_status,
                missing_dependencies: missing,
                unmet_dependencies: unmet,
                output_bytes,
            });
        }

        TaskRecoveryAudit {
            background_total: items.len(),
            resumable_background,
            waiting_dependencies,
            missing_dependencies,
            terminal_background,
            paused_background,
            recoverable_output_bytes,
            items,
        }
    }

    /// 获取 pill 标签。
    pub fn pill_label(&self) -> String {
        let running: Vec<&Task> = self
            .tasks
            .values()
            .filter(|t| t.is_background_running())
            .collect();
        if running.is_empty() {
            return String::new();
        }
        let n = running.len();
        let kinds: Vec<&str> = running.iter().map(|t| t.kind.name()).collect();
        let all_same = kinds.windows(2).all(|w| w[0] == w[1]);
        if all_same && !kinds.is_empty() {
            let kind = kinds[0];
            match n {
                1 => format!("1 {kind}"),
                _ => format!("{n} {kind}s"),
            }
        } else {
            match n {
                1 => "1 background task".to_string(),
                _ => format!("{n} background tasks"),
            }
        }
    }

    /// 提交任务已停止的状态。
    ///
    /// 此类型只持久化任务数据，不拥有进程或 worker 句柄。调用方必须先通过对应的
    /// runtime controller 取消并终止真实执行，再调用本方法提交终态。`timeout` 保留
    /// 用于 API 兼容；等待和超时必须由拥有运行句柄的 controller 实现。
    pub fn stop(&mut self, id: &TaskId, timeout: Duration) -> Result<(), TaskError> {
        let _ = timeout;
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if !matches!(task.status, TaskStatus::Running | TaskStatus::Paused) {
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.manager.stopStateError",
                    &[("status", task.status.as_legacy_str())],
                ),
            });
        }
        task.status = TaskStatus::Stopped;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        task.log.push("stopped".to_string());
        Ok(())
    }

    /// 取消尚未开始的排队任务。
    ///
    /// 与 [`Self::stop`] 的运行态终止分开，避免把取消 pending/scheduled 任务伪装成
    /// 曾经启动过。已运行任务仍必须由拥有进程/worker 句柄的 controller 先终止。
    pub fn cancel_queued(&mut self, id: &TaskId) -> Result<(), TaskError> {
        let task = self.tasks.get_mut(id).ok_or_else(|| TaskError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if !matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled) {
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.manager.stopStateError",
                    &[("status", task.status.as_legacy_str())],
                ),
            });
        }
        task.status = TaskStatus::Stopped;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        task.finished_at_ms = Some(now_ms);
        task.log.push("cancelled_before_start".to_string());
        Ok(())
    }

    /// 获取任务。
    pub fn get(&self, id: &TaskId) -> Option<&Task> {
        self.tasks.get(id)
    }

    /// 获取可执行的下一个任务（按优先级）。
    pub fn next_scheduled(&mut self) -> Option<TaskId> {
        let completed: Vec<TaskId> = self
            .tasks
            .values()
            .filter(|t| t.status == TaskStatus::Finished)
            .map(|t| t.id.clone())
            .collect();

        let mut candidates: Vec<&Task> = self
            .tasks
            .values()
            .filter(|t| t.status == TaskStatus::Pending && t.can_start(&completed))
            .collect();

        candidates.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                .then_with(|| a.id.cmp(&b.id))
        });
        candidates.first().map(|t| t.id.clone())
    }

    /// 获取任务图。
    pub fn graph(&self) -> TaskGraph {
        let tasks: Vec<Task> = self.tasks.values().cloned().collect();
        TaskGraph::from_tasks(&tasks)
    }

    /// 统计信息。
    pub fn stats(&self) -> TaskStats {
        let tasks: Vec<&Task> = self.tasks.values().collect();
        let pending = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Pending)
            .count();
        let running = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Running)
            .count();
        let finished = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Finished)
            .count();
        let failed = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Failed)
            .count();
        let paused = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Paused)
            .count();

        TaskStats {
            total: tasks.len(),
            pending,
            running,
            finished,
            failed,
            paused,
            total_created: self.total_created,
            total_completed: self.total_completed,
            total_failed: self.total_failed,
        }
    }

    /// 导出任务管理器快照。
    ///
    /// 快照包含任务状态、后台标记、依赖、输出、日志、进度和统计计数，可用于
    /// CLI 重启后恢复后台任务列表与输出展示。
    pub fn snapshot(&self) -> TaskManagerSnapshot {
        TaskManagerSnapshot {
            version: 1,
            tasks: self.tasks.values().cloned().collect(),
            total_created: self.total_created,
            total_completed: self.total_completed,
            total_failed: self.total_failed,
        }
    }

    /// 从快照恢复任务管理器。
    ///
    /// 重复任务 ID 会保留快照中最后出现的任务，兼容旧任务文件被追加写入的情况。
    pub fn from_snapshot(snapshot: TaskManagerSnapshot) -> Result<Self, TaskError> {
        if snapshot.version != 1 {
            return Err(TaskError::InvalidInput {
                reason: t_with_params(
                    "task.manager.unsupportedSnapshotVersion",
                    &[("version", &snapshot.version.to_string())],
                ),
            });
        }
        let mut tasks = BTreeMap::new();
        for task in snapshot.tasks {
            if task.id.as_str().trim().is_empty() {
                return Err(TaskError::InvalidInput {
                    reason: t("task.manager.snapshotEmptyTaskId"),
                });
            }
            tasks.insert(task.id.clone(), task);
        }
        Ok(Self {
            tasks,
            total_created: snapshot.total_created,
            total_completed: snapshot.total_completed,
            total_failed: snapshot.total_failed,
            persistence: Default::default(),
        })
    }

    /// Restore a failed in-memory mutation while retaining the latest known
    /// publication baseline. A subsequent compensating save must compare with
    /// our committed write, rather than the older clone's disk state.
    pub fn restore_memory(&mut self, mut previous: Self) {
        previous.persistence = std::mem::take(&mut self.persistence);
        *self = previous;
    }

    /// Refresh foreign committed changes without dropping unpublished local
    /// changes. A same-task conflict remains visible and leaves memory intact.
    pub fn refresh_snapshot(&mut self, path: &Path) -> Result<(), TaskError> {
        let merged = self.persistence.refresh(path, self.snapshot())?;
        self.tasks = merged
            .tasks
            .into_iter()
            .map(|task| (task.id.clone(), task))
            .collect();
        self.total_created = merged.total_created;
        self.total_completed = merged.total_completed;
        self.total_failed = merged.total_failed;
        Ok(())
    }

    /// 将任务快照保存到文件。
    pub fn save_snapshot(&self, path: &Path) -> Result<(), TaskError> {
        self.persistence.save(path, self.snapshot())
    }

    /// 从文件加载任务快照。
    pub fn load_snapshot(path: &Path) -> Result<Self, TaskError> {
        crate::snapshot_persistence::load(path)
    }
}

/// 任务管理器持久化快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskManagerSnapshot {
    /// 快照格式版本。
    pub version: u32,
    /// 任务列表。
    pub tasks: Vec<Task>,
    /// 历史创建总数。
    pub total_created: u64,
    /// 历史完成总数。
    pub total_completed: u64,
    /// 历史失败总数。
    pub total_failed: u64,
}

/// 任务恢复审计报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecoveryAudit {
    /// 后台任务总数。
    pub background_total: usize,
    /// 可恢复展示或接管的后台任务数。
    pub resumable_background: usize,
    /// 等待已有依赖完成的后台任务数。
    pub waiting_dependencies: usize,
    /// 依赖任务缺失的后台任务数。
    pub missing_dependencies: usize,
    /// 已处于终态的后台任务数。
    pub terminal_background: usize,
    /// 暂停中的后台任务数。
    pub paused_background: usize,
    /// 可恢复输出总字节数。
    pub recoverable_output_bytes: usize,
    /// 每个后台任务的恢复状态。
    pub items: Vec<TaskRecoveryItem>,
}

/// 单个后台任务恢复审计项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecoveryItem {
    /// 任务 ID。
    pub id: TaskId,
    /// 快照中的任务状态。
    pub status: TaskStatus,
    /// 恢复处置状态。
    pub recovery_status: TaskRecoveryStatus,
    /// 快照中不存在的依赖。
    pub missing_dependencies: Vec<TaskId>,
    /// 仍未完成的已有依赖。
    pub unmet_dependencies: Vec<TaskId>,
    /// 已持久化且可恢复展示的输出字节数。
    pub output_bytes: usize,
}

/// 后台任务恢复处置状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskRecoveryStatus {
    /// 可恢复展示或由后续执行器接管。
    Resumable,
    /// 等待已有依赖完成。
    WaitingDependencies,
    /// 依赖任务在快照中缺失。
    MissingDependencies,
    /// 已暂停，需要显式恢复。
    Paused,
    /// 已完成、失败或停止。
    Terminal,
}

/// 任务统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskStats {
    /// 当前任务数。
    pub total: usize,
    /// 等待中。
    pub pending: usize,
    /// 运行中。
    pub running: usize,
    /// 已完成。
    pub finished: usize,
    /// 失败。
    pub failed: usize,
    /// 暂停。
    pub paused: usize,
    /// 历史创建总数。
    pub total_created: u64,
    /// 历史完成总数。
    pub total_completed: u64,
    /// 历史失败总数。
    pub total_failed: u64,
}
