//! Task 管理命令。
//!
//! **接入状态：** 前端当前没有 `invoke` `create_task` / `update_task` /
//! `delete_task` / `clear_tasks` / `get_session_work_graph` / `get_agent_events` /
//! `get_agent_mailboxes`。保留给宿主或插件 API；确定不用时可整模块删除。
//!
//! GUI 使用与查询/Agent 相同的 session 级 `TaskManager`，并把变更保存到
//! workspace `.poemai/tasks/tasks.json`。这里不通过渲染函数修改任务，也不构造
//! 伪造成功快照。

use crate::GuiState;
use crate::error::GuiError;
use poem_i18n::t_with_params;
use poem_protocol::SessionId;
use poem_task::{TaskId, TaskKind, TaskManager, generate_task_id_like_ts};
use serde::{Deserialize, Serialize};
use tauri::State;

/// Task 信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    /// Task ID。
    pub id: String,
    /// 标题。
    pub title: String,
    /// 描述。
    pub description: String,
    /// 状态。
    pub status: String,
    /// 进度。
    pub progress: u8,
    /// 分配的 Agent。
    pub assigned_agent: String,
    /// 创建时间。
    pub created_at: String,
    /// 更新时间。
    pub updated_at: String,
}

/// 获取 Task 列表。
#[tauri::command]
pub fn list_tasks(state: State<'_, GuiState>) -> Result<Vec<Task>, GuiError> {
    read_core_tasks(&state)
        .map_err(|error| GuiError::coded("gui.task.loadFailed", "gui.task.loadFailed", error))
}

pub(crate) fn list_tasks_for_session(
    state: &State<'_, GuiState>,
    session_id: Option<&str>,
) -> Result<Vec<Task>, GuiError> {
    let session_id = session_id.ok_or_else(|| {
        GuiError::coded(
            "gui.task.noCurrentSession",
            "gui.task.noCurrentSession",
            "missing parent session",
        )
    })?;
    let context = cli_context_for_session(state, session_id)
        .map_err(|error| GuiError::coded("gui.task.loadFailed", "gui.task.loadFailed", error))?;
    poem_cli::tasks::load_tasks_list_snapshot(&context)
        .map(|snapshot| snapshot.tasks.into_iter().map(Task::from).collect())
        .map_err(|error| {
            GuiError::coded(
                "gui.task.loadFailed",
                "gui.task.loadFailed",
                error.to_string(),
            )
        })
}

#[tauri::command]
pub fn get_session_work_graph(
    state: State<'_, GuiState>,
) -> Result<poem_cli::session_agent_state::SessionWorkGraphSnapshot, GuiError> {
    let session = state
        .runtime
        .session_handler
        .get_current_session()
        .ok_or_else(|| {
            GuiError::coded(
                "gui.task.noCurrentSession",
                "gui.task.noCurrentSession",
                "no current session",
            )
        })?;
    let session_id = SessionId::new(session.id).map_err(|error| {
        GuiError::coded(
            "gui.task.invalidSession",
            "gui.task.invalidSession",
            error.to_string(),
        )
    })?;
    let context = cli_context_for_session(&state, session_id.as_str()).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    Ok(
        poem_cli::runtime::session_work_graph_snapshot(&context, &session_id).map_err(|error| {
            GuiError::coded(
                "gui.task.workGraphFailed",
                "gui.task.workGraphFailed",
                error.to_string(),
            )
        })?,
    )
}

#[tauri::command]
pub fn get_agent_events(
    cursor: Option<u64>,
    limit: Option<usize>,
    state: State<'_, GuiState>,
) -> Result<poem_agent::AgentLifecycleEventPage, GuiError> {
    let session = state
        .runtime
        .session_handler
        .get_current_session()
        .ok_or_else(|| {
            GuiError::coded(
                "gui.task.noCurrentSession",
                "gui.task.noCurrentSession",
                "no current session",
            )
        })?;
    let session_id = SessionId::new(session.id).map_err(|error| {
        GuiError::coded(
            "gui.task.invalidSession",
            "gui.task.invalidSession",
            error.to_string(),
        )
    })?;
    let context = cli_context_for_session(&state, session_id.as_str()).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    Ok(poem_cli::runtime::session_agent_event_page(
        &context,
        &session_id,
        cursor.unwrap_or(0),
        limit.unwrap_or(100),
    )
    .map_err(|error| {
        GuiError::coded(
            "gui.task.eventsFailed",
            "gui.task.eventsFailed",
            error.to_string(),
        )
    })?)
}

#[tauri::command]
pub fn get_agent_mailboxes(
    state: State<'_, GuiState>,
) -> Result<Vec<poem_agent::AgentMailboxSnapshot>, GuiError> {
    let session = state
        .runtime
        .session_handler
        .get_current_session()
        .ok_or_else(|| {
            GuiError::coded(
                "gui.task.noCurrentSession",
                "gui.task.noCurrentSession",
                "no current session",
            )
        })?;
    let session_id = SessionId::new(session.id).map_err(|error| {
        GuiError::coded(
            "gui.task.invalidSession",
            "gui.task.invalidSession",
            error.to_string(),
        )
    })?;
    let context = cli_context_for_session(&state, session_id.as_str()).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    Ok(
        poem_cli::runtime::session_agent_mailboxes(&context, &session_id).map_err(|error| {
            GuiError::coded(
                "gui.task.mailboxesFailed",
                "gui.task.mailboxesFailed",
                error.to_string(),
            )
        })?,
    )
}

#[tauri::command]
pub fn get_subagent_transcript(
    agent_id: String,
    parent_session_id: String,
    state: State<'_, GuiState>,
) -> Result<poem_cli::agent_runtime::SubagentTranscriptSnapshot, GuiError> {
    let context = cli_context_for_session(&state, &parent_session_id).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    Ok(
        poem_cli::agent_runtime::load_subagent_transcript_snapshot(&context, &agent_id).map_err(
            |error| {
                GuiError::coded(
                    "gui.task.transcriptFailed",
                    "gui.task.transcriptFailed",
                    error.to_string(),
                )
            },
        )?,
    )
}

#[tauri::command]
pub fn claim_legacy_subagent_history(
    agent_id: String,
    parent_session_id: String,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    let context = cli_context_for_session(&state, &parent_session_id).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    poem_cli::agent_runtime::claim_legacy_subagent_history(&context, &agent_id).map_err(|error| {
        GuiError::coded(
            "gui.task.transcriptFailed",
            "gui.task.transcriptFailed",
            error.to_string(),
        )
    })
}

/// 创建 Task。
///
/// 与 TUI/CLI 保持一致：没有真实 background runner 时 fail-closed，不写入伪快照。
#[tauri::command]
pub fn create_task(
    title: String,
    description: String,
    status: String,
    progress: u8,
    assigned_agent: String,
    state: State<'_, GuiState>,
) -> Result<Task, GuiError> {
    let context = cli_context_for_tasks(&state).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    let handles = task_handles_for_context(&context).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;

    let kind = TaskKind::Workflow;
    let task_id = generate_task_id_like_ts(kind).map_err(|error| {
        GuiError::coded(
            "gui.task.createFailed",
            "gui.task.createFailed",
            error.to_string(),
        )
    })?;
    let requested_status = normalize_status(&status).map_err(|error| {
        GuiError::coded("gui.task.invalidStatus", "gui.task.invalidStatus", error)
    })?;
    Ok(mutate_task_manager(&handles, move |manager| {
        manager
            .create_detailed(
                task_id.clone(),
                title,
                description,
                None,
                non_empty(assigned_agent),
                kind,
                false,
            )
            .map_err(|error| error.to_string())?;
        apply_status(manager, &task_id, requested_status)?;
        if progress > 0 {
            manager
                .update_progress(
                    &task_id,
                    progress as usize,
                    100,
                    poem_i18n::t("gui.text.9966149974da"),
                )
                .map_err(|error| error.to_string())?;
        }
        manager
            .get(&task_id)
            .cloned()
            .map(Task::from)
            .ok_or_else(|| t_with_params("gui.taskNotFoundAfterCreation", &[]))
    })
    .map_err(|error| {
        GuiError::coded("gui.task.mutationFailed", "gui.task.mutationFailed", error)
    })?)
}

/// 更新 Task 状态。
///
/// TUI/CLI 只有 stop 入口；其他 GUI 旧状态编辑不再对应核心 runtime 能力。
#[tauri::command]
pub fn update_task(
    task_id: String,
    status: Option<String>,
    progress: Option<u8>,
    state: State<'_, GuiState>,
) -> Result<Task, GuiError> {
    let context = cli_context_for_tasks(&state).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    let handles = task_handles_for_context(&context).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;

    let id = TaskId::new(task_id).map_err(|error| {
        GuiError::coded(
            "gui.task.invalidId",
            "gui.task.invalidId",
            error.to_string(),
        )
    })?;
    let requested_status = status
        .as_deref()
        .map(normalize_status)
        .transpose()
        .map_err(|error| {
            GuiError::coded("gui.task.invalidStatus", "gui.task.invalidStatus", error)
        })?;
    if matches!(requested_status, Some(RequestedStatus::Stopped)) {
        let stopped =
            poem_cli::tasks::stop_session_task(&context, id.as_str()).map_err(|error| {
                GuiError::coded(
                    "gui.task.mutationFailed",
                    "gui.task.mutationFailed",
                    error.to_string(),
                )
            })?;
        if let Some(progress) = progress {
            return mutate_task_manager(&handles, move |manager| {
                manager
                    .update_progress(
                        &id,
                        progress as usize,
                        100,
                        poem_i18n::t("gui.text.9966149974da"),
                    )
                    .map_err(|error| error.to_string())?;
                manager
                    .get(&id)
                    .cloned()
                    .map(Task::from)
                    .ok_or_else(|| t_with_params("gui.taskNotFound", &[]))
            })
            .map_err(|error| {
                GuiError::coded("gui.task.mutationFailed", "gui.task.mutationFailed", error)
            });
        }
        return Ok(Task::from(stopped));
    }
    Ok(mutate_task_manager(&handles, move |manager| {
        if let Some(status) = requested_status {
            apply_status(manager, &id, status)?;
        }
        if let Some(progress) = progress {
            manager
                .update_progress(
                    &id,
                    progress as usize,
                    100,
                    poem_i18n::t("gui.text.9966149974da"),
                )
                .map_err(|error| error.to_string())?;
        }
        manager
            .get(&id)
            .cloned()
            .map(Task::from)
            .ok_or_else(|| t_with_params("gui.taskNotFound", &[]))
    })
    .map_err(|error| {
        GuiError::coded("gui.task.mutationFailed", "gui.task.mutationFailed", error)
    })?)
}

/// 删除 Task。
///
/// TUI/CLI 没有离线删除核心任务状态的命令，GUI 不再绕过核心模型删除快照。
#[tauri::command]
pub fn delete_task(task_id: String, state: State<'_, GuiState>) -> Result<(), GuiError> {
    let context = cli_context_for_tasks(&state).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    let handles = task_handles_for_context(&context).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;

    let id = TaskId::new(task_id).map_err(|error| {
        GuiError::coded(
            "gui.task.invalidId",
            "gui.task.invalidId",
            error.to_string(),
        )
    })?;
    stop_background_task_before_removal(&context, &handles, &id)?;
    mutate_task_manager(&handles, move |manager| {
        manager.delete(&id).map_err(|error| error.to_string())
    })
    .map_err(|error| GuiError::coded("gui.task.deleteFailed", "gui.task.deleteFailed", error))
}

/// 清空所有 Tasks。
#[tauri::command]
pub fn clear_tasks(state: State<'_, GuiState>) -> Result<(), GuiError> {
    let context = cli_context_for_tasks(&state).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;
    let handles = task_handles_for_context(&context).map_err(|error| {
        GuiError::coded("gui.task.contextFailed", "gui.task.contextFailed", error)
    })?;

    let background_ids = {
        let manager = handles.task_manager.lock().map_err(|_| {
            GuiError::coded(
                "gui.task.clearFailed",
                "gui.task.clearFailed",
                "task manager lock poisoned",
            )
        })?;
        manager
            .list()
            .into_iter()
            .filter(|task| {
                task.is_background
                    && matches!(
                        task.status,
                        poem_task::TaskStatus::Running | poem_task::TaskStatus::Paused
                    )
            })
            .map(|task| task.id)
            .collect::<Vec<_>>()
    };
    for id in background_ids {
        stop_background_task_before_removal(&context, &handles, &id)?;
    }
    mutate_task_manager(&handles, |manager| {
        let ids = manager
            .list()
            .into_iter()
            .map(|task| task.id)
            .collect::<Vec<_>>();
        for id in ids {
            manager.delete(&id).map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .map_err(|error| GuiError::coded("gui.task.clearFailed", "gui.task.clearFailed", error))
}

fn stop_background_task_before_removal(
    context: &poem_cli::CliContext,
    handles: &poem_cli::session_agent_state::SessionAgentHandles,
    id: &TaskId,
) -> Result<(), GuiError> {
    let must_stop = handles
        .task_manager
        .lock()
        .map_err(|_| {
            GuiError::coded(
                "gui.task.mutationFailed",
                "gui.task.mutationFailed",
                "task manager lock poisoned",
            )
        })?
        .get(id)
        .is_some_and(|task| {
            task.is_background
                && matches!(
                    task.status,
                    poem_task::TaskStatus::Running | poem_task::TaskStatus::Paused
                )
        });
    if must_stop {
        poem_cli::tasks::stop_session_task(&context, id.as_str()).map_err(|error| {
            GuiError::coded(
                "gui.task.mutationFailed",
                "gui.task.mutationFailed",
                error.to_string(),
            )
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum RequestedStatus {
    Pending,
    Running,
    Finished,
    Failed,
    Stopped,
    Paused,
}

fn normalize_status(value: &str) -> Result<RequestedStatus, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "pending" | "scheduled" => Ok(RequestedStatus::Pending),
        "running" | "in_progress" => Ok(RequestedStatus::Running),
        "completed" | "finished" => Ok(RequestedStatus::Finished),
        "failed" | "error" => Ok(RequestedStatus::Failed),
        "stopped" | "stop" | "killed" => Ok(RequestedStatus::Stopped),
        "paused" => Ok(RequestedStatus::Paused),
        other => Err(t_with_params(
            "gui.unsupportedTaskStatus",
            &[("status", other)],
        )),
    }
}

fn apply_status(
    manager: &mut TaskManager,
    id: &TaskId,
    status: RequestedStatus,
) -> Result<(), String> {
    let current = manager
        .get(id)
        .map(|task| task.status)
        .ok_or_else(|| t_with_params("gui.taskNotFound", &[]))?;
    let task = manager
        .get(id)
        .cloned()
        .ok_or_else(|| t_with_params("gui.taskNotFound", &[]))?;
    let background_runtime_error = || {
        format!(
            "Task {} is a live background {} task; this status requires its runtime controller",
            id.as_str(),
            task.kind.name()
        )
    };
    match status {
        RequestedStatus::Pending => {
            if current == poem_task::TaskStatus::Pending {
                Ok(())
            } else if current == poem_task::TaskStatus::Scheduled {
                manager.mark_pending(id).map_err(|error| error.to_string())
            } else {
                Err(format!(
                    "Task {} cannot transition from {} to pending",
                    id.as_str(),
                    current.as_legacy_str()
                ))
            }
        }
        RequestedStatus::Running => match current {
            poem_task::TaskStatus::Running => Ok(()),
            poem_task::TaskStatus::Paused if task.is_background => Err(background_runtime_error()),
            poem_task::TaskStatus::Paused => manager.resume(id).map_err(|error| error.to_string()),
            poem_task::TaskStatus::Pending | poem_task::TaskStatus::Scheduled => {
                manager.start(id).map_err(|error| error.to_string())
            }
            _ => Err(format!(
                "Task {} cannot transition from {} to running",
                id.as_str(),
                current.as_legacy_str()
            )),
        },
        RequestedStatus::Finished => {
            if current == poem_task::TaskStatus::Finished {
                return Ok(());
            }
            if task.is_background {
                return Err(background_runtime_error());
            }
            manager.finish(id).map_err(|error| error.to_string())
        }
        RequestedStatus::Failed => {
            if current == poem_task::TaskStatus::Failed {
                return Ok(());
            }
            if task.is_background {
                return Err(background_runtime_error());
            }
            manager
                .fail(id, poem_i18n::t("gui.text.fca6d3bf1bbb"))
                .map_err(|error| error.to_string())
        }
        RequestedStatus::Stopped => {
            if current == poem_task::TaskStatus::Stopped {
                return Ok(());
            }
            if task.is_background {
                if task.kind != TaskKind::Shell {
                    return Err(background_runtime_error());
                }
                let process = task
                    .metadata
                    .get("pid")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|pid| u32::try_from(pid).ok())
                    .zip(
                        task.metadata
                            .get("shellKind")
                            .and_then(serde_json::Value::as_str)
                            .and_then(|kind| match kind {
                                "bash" => Some(poem_shell::ShellKind::Bash),
                                "powershell" => Some(poem_shell::ShellKind::PowerShell),
                                "cmd" => Some(poem_shell::ShellKind::Cmd),
                                "system" => Some(poem_shell::ShellKind::System),
                                _ => None,
                            }),
                    );
                if !poem_tools::execution_tools::stop_background_shell_runtime(id, process)
                    .map_err(|error| error.to_string())?
                {
                    return Err(background_runtime_error());
                }
            }
            manager
                .stop(id, std::time::Duration::from_secs(1))
                .map_err(|error| error.to_string())
        }
        RequestedStatus::Paused => {
            if current == poem_task::TaskStatus::Paused {
                return Ok(());
            }
            if task.is_background {
                return Err(background_runtime_error());
            }
            manager.pause(id).map_err(|error| error.to_string())
        }
    }
}

fn non_empty(value: String) -> Option<String> {
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

fn mutate_task_manager<T>(
    handles: &poem_cli::session_agent_state::SessionAgentHandles,
    mutation: impl FnOnce(&mut TaskManager) -> Result<T, String>,
) -> Result<T, String> {
    let _session_io = poem_cli::session_agent_state::session_io_guard();
    if !handles.is_current() {
        return Err("session deleted".into());
    }
    let mut manager = handles
        .task_manager
        .lock()
        .map_err(|_| "task manager lock poisoned".to_string())?;
    let previous = manager.clone();
    let result = match mutation(&mut manager) {
        Ok(value) => value,
        Err(error) => {
            manager.restore_memory(previous);
            return Err(error);
        }
    };
    if let Err(error) = persist_task_manager(handles, &manager) {
        manager.restore_memory(previous);
        return Err(t_with_params(
            "gui.saveTaskSnapshotFailedMemoryRolledBack",
            &[("error", &error.to_string())],
        ));
    }
    Ok(result)
}

fn task_handles_for_context(
    context: &poem_cli::CliContext,
) -> Result<poem_cli::session_agent_state::SessionAgentHandles, String> {
    let session_id = SessionId::new(
        context
            .config
            .get("currentSessionId")
            .ok_or("missing session")?
            .clone(),
    )
    .map_err(|error| error.to_string())?;
    let output_root = poem_cli::runtime::session_agent_tasks_root(context, &session_id);
    context
        .session_agent_state
        .handles_for_session(&session_id, output_root)
}

fn persist_task_manager(
    handles: &poem_cli::session_agent_state::SessionAgentHandles,
    manager: &TaskManager,
) -> Result<(), String> {
    manager
        .save_snapshot(&handles.task_snapshot_path())
        .map_err(|error| error.to_string())
}

fn read_core_tasks(state: &State<'_, GuiState>) -> Result<Vec<Task>, String> {
    if state
        .runtime
        .session_handler
        .get_current_session()
        .is_none()
    {
        return Ok(Vec::new());
    }
    let context = cli_context_for_tasks(state)?;
    let snapshot =
        poem_cli::tasks::load_tasks_list_snapshot(&context).map_err(|error| error.to_string())?;
    Ok(snapshot.tasks.into_iter().map(Task::from).collect())
}

fn cli_context_for_tasks(state: &State<'_, GuiState>) -> Result<poem_cli::CliContext, String> {
    let session = state
        .runtime
        .session_handler
        .get_current_session()
        .ok_or_else(|| "no current session".to_string())?;
    cli_context_for_session(state, &session.id)
}

/// 从持久化的父会话元数据构建 CLI 上下文。Transcript
/// 文件位于创建父会话的工作区下，因此在此处使用当前 GUI 工作区
/// 会在会话切换或重启后静默读取错误的目录树。
fn cli_context_for_session(
    state: &State<'_, GuiState>,
    session_id: &str,
) -> Result<poem_cli::CliContext, String> {
    let session = state
        .runtime
        .session_handler
        .get_session(session_id)
        .ok_or_else(|| format!("session not found: {session_id}"))?;
    let workspace = state
        .runtime
        .session_handler
        .workspace_for_session(session_id)?;
    let mut context = poem_gui_core::query::load_cli_context_for_gui_workspace(&workspace)
        .map_err(|error| error.to_string())?;
    context.config.insert(
        "agentTranscriptSessionsRoot".into(),
        state
            .runtime
            .session_handler
            .storage_root_for_session(session_id)?
            .to_string_lossy()
            .into_owned(),
    );
    let tasks_root = state
        .runtime
        .session_handler
        .agent_tasks_root_for_session(session_id)?;
    context.config.insert(
        "sessionAgentTasksRoot".into(),
        tasks_root.to_string_lossy().into_owned(),
    );
    context
        .config
        .insert("sessionAgentTasksSessionId".into(), session_id.into());
    context.session_agent_state = state.runtime.session_agent_state.clone();
    context
        .config
        .insert("currentSessionId".to_string(), session.id.clone());
    context.config.insert("sessionId".to_string(), session.id);
    Ok(context)
}

impl From<poem_cli::tasks::TasksListItem> for Task {
    fn from(item: poem_cli::tasks::TasksListItem) -> Self {
        let progress = item
            .progress_percent
            .unwrap_or_else(|| if item.status == "finished" { 100 } else { 0 });
        let created_at = timestamp_ms_to_rfc3339(item.created_at_ms).unwrap_or_default();
        let updated_at = item
            .updated_at_ms
            .and_then(timestamp_ms_to_rfc3339)
            .unwrap_or_else(|| created_at.clone());
        Self {
            id: item.id,
            title: item.title,
            description: item.description,
            status: item.status,
            progress,
            assigned_agent: item.owner.unwrap_or_else(|| {
                if item.is_background {
                    "background"
                } else {
                    "unassigned"
                }
                .to_string()
            }),
            created_at,
            updated_at,
        }
    }
}

impl From<poem_task::Task> for Task {
    fn from(item: poem_task::Task) -> Self {
        let progress = item
            .progress
            .as_ref()
            .map(poem_task::TaskProgress::percent)
            .unwrap_or_else(|| {
                if item.status == poem_task::TaskStatus::Finished {
                    100
                } else {
                    0
                }
            });
        let created_at = timestamp_ms_to_rfc3339(item.created_at_ms).unwrap_or_default();
        let updated_at = item
            .finished_at_ms
            .or(item.started_at_ms)
            .and_then(timestamp_ms_to_rfc3339)
            .unwrap_or_else(|| created_at.clone());
        Self {
            id: item.id.as_str().to_string(),
            title: item.title,
            description: item.description,
            status: item.status.as_legacy_str().to_string(),
            progress,
            assigned_agent: item.owner.unwrap_or_else(|| {
                if item.is_background {
                    "background"
                } else {
                    "unassigned"
                }
                .to_string()
            }),
            created_at,
            updated_at,
        }
    }
}

fn timestamp_ms_to_rfc3339(value: u64) -> Option<String> {
    if value == 0 {
        return None;
    }
    chrono::DateTime::from_timestamp_millis(value as i64).map(|timestamp| timestamp.to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn task_status_normalization_accepts_legacy_and_gui_values() {
        assert!(matches!(
            normalize_status("in_progress"),
            Ok(RequestedStatus::Running)
        ));
        assert!(matches!(
            normalize_status("killed"),
            Ok(RequestedStatus::Stopped)
        ));
        assert!(normalize_status("unknown").is_err());
    }

    #[test]
    fn task_status_application_updates_real_manager_state() {
        let mut manager = TaskManager::default();
        let id = TaskId::new("a12345678").expect("valid task id");
        manager
            .create_detailed(
                id.clone(),
                "review",
                "review source",
                None,
                Some("reviewer".to_string()),
                TaskKind::Agent,
                false,
            )
            .expect("create task");

        apply_status(&mut manager, &id, RequestedStatus::Running).expect("start task");
        assert_eq!(
            manager.get(&id).expect("task exists").status,
            poem_task::TaskStatus::Running
        );
        apply_status(&mut manager, &id, RequestedStatus::Finished).expect("finish task");
        assert_eq!(
            manager.get(&id).expect("task exists").status,
            poem_task::TaskStatus::Finished
        );
    }

    #[test]
    fn corrupted_task_snapshot_is_reported_instead_of_treated_as_empty() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "poem-gui-corrupt-task-snapshot-{}-{unique}",
            std::process::id()
        ));
        let path = root.join("tasks.json");
        fs::create_dir_all(&root).expect("create test directory");
        fs::write(&path, "{not-json").expect("write corrupted snapshot");

        let error = TaskManager::load_snapshot(&path).expect_err("corruption must be visible");
        assert!(!error.to_string().trim().is_empty());

        fs::remove_dir_all(root).expect("clean test directory");
    }
}

#[cfg(test)]
mod scoped_mutation_regression {
    use super::*;
    #[test]
    fn mutation_keeps_original_scope_and_rolls_back_partial_errors() {
        let root = std::env::temp_dir().join(format!("poem-task-scope-{}", uuid::Uuid::new_v4()));
        let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
        let a = registry
            .handles_for_session(&SessionId::new("scope-a").unwrap(), root.join("a/tasks"))
            .unwrap();
        let b = registry
            .handles_for_session(&SessionId::new("scope-b").unwrap(), root.join("b/tasks"))
            .unwrap();
        let id = TaskId::new("scope-task").unwrap();
        mutate_task_manager(&a, |manager| {
            manager
                .create_detailed(id.clone(), "A", "A", None, None, TaskKind::Workflow, false)
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .unwrap();
        assert!(a.task_snapshot_path().is_file());
        assert!(!b.task_snapshot_path().exists());
        let previous = std::fs::read(a.task_snapshot_path()).unwrap();
        let result: Result<(), String> = mutate_task_manager(&a, |manager| {
            manager.delete(&id).map_err(|e| e.to_string())?;
            Err("reject partial mutation".into())
        });
        assert!(result.is_err());
        assert!(a.task_manager.lock().unwrap().get(&id).is_some());
        assert_eq!(std::fs::read(a.task_snapshot_path()).unwrap(), previous);
        drop(a);
        drop(b);
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
    }
}
