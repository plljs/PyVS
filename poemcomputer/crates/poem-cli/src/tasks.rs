use crate::{CliContext, CliError};
use poem_agent::AgentId;
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use poem_task::{TaskId, TaskKind, TaskManager, TaskStatus};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// 结构化任务列表快照，供 TUI 文本渲染和 GUI 可视化共用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksListSnapshot {
    pub recovery: TasksRecoverySnapshot,
    pub tasks: Vec<TasksListItem>,
}

/// 后台任务恢复审计摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksRecoverySnapshot {
    pub background_total: usize,
    pub resumable_background: usize,
    pub waiting_dependencies: usize,
    pub missing_dependencies: usize,
    pub paused_background: usize,
    pub terminal_background: usize,
    pub recoverable_output_bytes: usize,
}

/// 单个任务的结构化列表项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksListItem {
    pub id: String,
    pub status: String,
    pub title: String,
    pub description: String,
    pub owner: Option<String>,
    pub is_background: bool,
    pub output_bytes: usize,
    pub progress_percent: Option<u8>,
    pub progress_description: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: Option<u64>,
}

/// 渲染 tasks list 输出。
///
/// `context` 是 CLI 上下文；返回值列出当前 workspace 持久化任务。函数优先读取
/// `poem-task` JSON 快照，旧 TSV 文件仍会被兼容导入，避免迁移期间丢失已有任务。
///
/// 输出采用设计规范的树形层级文本 UI：● 标记任务，└ 标记子信息。
pub fn render_tasks_list(context: &CliContext) -> Result<String, CliError> {
    let snapshot = load_tasks_list_snapshot(context)?;
    if snapshot.tasks.is_empty() {
        return Ok(format!(
            "{}{}{} task: <empty>",
            crate::ui_render::ansi::DIM,
            "●",
            crate::ui_render::ansi::RESET
        ));
    }

    let renderer = crate::ui_render::TaskRenderer::new();
    let mut lines = Vec::new();

    // 恢复审计摘要：用 └ 子信息展示
    let recovery = &snapshot.recovery;
    lines.push(renderer.render_task_header(
        crate::ui_render::TaskKind::Text,
        &format!(
            "Tasks Recovery: background={} resumable={} waiting={} paused={} terminal={}",
            recovery.background_total,
            recovery.resumable_background,
            recovery.waiting_dependencies,
            recovery.paused_background,
            recovery.terminal_background
        ),
    ));

    // 按状态分组：pending/running → 完成 → 失败
    let mut pending = Vec::new();
    let mut running = Vec::new();
    let mut done = Vec::new();
    let mut failed = Vec::new();

    for task in snapshot.tasks {
        match task.status.as_str() {
            "running" => running.push(task),
            "pending" | "scheduled" | "paused" | "stopped" => pending.push(task),
            "finished" => done.push(task),
            "failed" => failed.push(task),
            _ => pending.push(task),
        }
    }

    // 渲染正在执行的任务
    if !running.is_empty() {
        lines.push(renderer.render_task_header(
            crate::ui_render::TaskKind::Todo,
            &t_with_params(
                "cli.tasks.inProgressHeader",
                &[("count", running.len().to_string().as_str())],
            ),
        ));
        for task in running {
            render_task_item(&renderer, &task, &mut lines);
        }
    }

    // 渲染待执行任务
    if !pending.is_empty() {
        lines.push(renderer.render_task_header(
            crate::ui_render::TaskKind::Todo,
            &t_with_params(
                "cli.tasks.pendingHeader",
                &[("count", pending.len().to_string().as_str())],
            ),
        ));
        for task in pending {
            render_task_item(&renderer, &task, &mut lines);
        }
    }

    // 渲染完成任务
    if !done.is_empty() {
        lines.push(renderer.render_task_header(
            crate::ui_render::TaskKind::Text,
            &t_with_params(
                "cli.tasks.completedHeader",
                &[("count", done.len().to_string().as_str())],
            ),
        ));
        for task in done {
            render_task_item(&renderer, &task, &mut lines);
        }
    }

    // 渲染失败任务
    if !failed.is_empty() {
        lines.push(renderer.render_task_header(
            crate::ui_render::TaskKind::Error,
            &t_with_params(
                "cli.tasks.failedHeader",
                &[("count", failed.len().to_string().as_str())],
            ),
        ));
        for task in failed {
            render_task_item(&renderer, &task, &mut lines);
        }
    }

    Ok(lines.join("\n"))
}

/// 渲染单个任务项及其子信息。
fn render_task_item(
    renderer: &crate::ui_render::TaskRenderer,
    task: &TasksListItem,
    lines: &mut Vec<String>,
) {
    let status_label = match task.status.as_str() {
        "running" => "running",
        "pending" => "pending",
        "scheduled" => "scheduled",
        "paused" => "paused",
        "stopped" => "stopped",
        "finished" => "finished",
        "failed" => "failed",
        other => other,
    };

    // 任务标题行
    lines.push(renderer.render_task_header(crate::ui_render::TaskKind::Todo, &task.title));

    // 子信息：状态、ID、进度
    lines.push(renderer.render_sub_info(&format!(
        "id={} status={} background={}",
        task.id, status_label, task.is_background
    )));

    if let (Some(percent), Some(desc)) =
        (task.progress_percent, task.progress_description.as_deref())
    {
        lines.push(renderer.render_sub_info(&format!("progress={}% {}", percent, desc)));
    }

    if task.output_bytes > 0 {
        lines.push(renderer.render_sub_info(&format!("output_bytes={}", task.output_bytes)));
    }
}

/// 加载结构化任务列表快照。
///
/// 这是 GUI/TUI 共享的只读任务状态入口。它只读取 `poem-task` 持久化快照或旧 TSV，
/// 不创建、停止或修改任务，避免在没有真实 background runner 的情况下伪造状态。
pub fn load_tasks_list_snapshot(context: &CliContext) -> Result<TasksListSnapshot, CliError> {
    let manager = load_task_manager(context)?;
    tasks_list_snapshot_from_manager(&manager)
}

pub(crate) fn validate_diagnostic_session_id(value: &str) -> Result<SessionId, CliError> {
    if value.is_empty()
        || value.len() > 200
        || matches!(value, "." | "..")
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(CliError::InvalidArgs {
            reason: t("cli.tasks.unsafeStuckSession"),
        });
    }
    SessionId::new(value).map_err(|error| CliError::InvalidArgs {
        reason: error.to_string(),
    })
}

/// Diagnostic reads never create handles, migrate old tasks or acquire a
/// write-side snapshot lock. Missing evidence remains missing, not zero work.
pub(crate) fn diagnostic_task_facts(
    context: &CliContext,
    selected: Option<&str>,
) -> serde_json::Value {
    use serde_json::json;
    let session = selected
        .map(validate_diagnostic_session_id)
        .unwrap_or_else(|| {
            let value = context
                .config
                .get("agentTranscriptParentSessionId")
                .or_else(|| context.config.get("currentSessionId"))
                .or_else(|| context.config.get("sessionId"));
            match value {
                Some(value) => validate_diagnostic_session_id(value),
                None => validate_diagnostic_session_id(
                    crate::runtime::default_cli_session_id().as_str(),
                ),
            }
        });
    let session = match session {
        Ok(session) => session,
        Err(error) => return json!({"status":"invalid_session","error":error.to_string()}),
    };
    let handles = context
        .session_agent_state
        .existing_handles_for_session(&session);
    let path = if let Some(handles) = &handles {
        handles.task_snapshot_path()
    } else if context
        .config
        .get("sessionAgentTasksSessionId")
        .is_some_and(|id| id == session.as_str())
    {
        match context.config.get("sessionAgentTasksRoot") {
            Some(root) => PathBuf::from(root).join("tasks.json"),
            None => {
                return json!({"status":"unavailable","error":"configured task session has no native task root"});
            }
        }
    } else {
        // logical_directory/workspace_state_directory may create migration
        // junctions. Resolve the already registered target without linking it.
        let root = match poem_config::cache_migration::resolve_directory(
            &context.workspace_root,
            "workspace-state",
        ) {
            Ok(root) => root,
            Err(error) => {
                return json!({"status":"unavailable","error":poem_secrets::sanitize(&error)});
            }
        };
        let root = root.join("sessions").join(session.as_str());
        let current = root.join("tasks");
        let legacy = root.join("tool-results/tasks");
        if !current.join("agent-supervisor.jsonl").is_file()
            && legacy.join("agent-supervisor.jsonl").is_file()
        {
            legacy.join("tasks.json")
        } else {
            current.join("tasks.json")
        }
    };
    let summary = |manager: &TaskManager| {
        let tasks = manager.list();
        let total = tasks.len();
        let rows=tasks.into_iter().take(100).map(|task| json!({
            "id":task.id.as_str(),"status":render_status(task.status),"kind":format!("{:?}",task.kind),
            "background":task.is_background,"created_at_ms":task.created_at_ms,
            "started_at_ms":task.started_at_ms,"finished_at_ms":task.finished_at_ms,
            "recorded_pid":task.metadata.get("pid").and_then(serde_json::Value::as_u64),
            "output_bytes":task.output.total_bytes(),
            "contract":"Stored task record; no process liveness, CPU, RSS, stall or daemon verdict inferred. Titles, prompts, commands, output bodies and environment are excluded."
        })).collect::<Vec<_>>();
        json!({"status":"available","total":total,"truncated":total>100,"tasks":rows})
    };
    let memory = handles
        .as_ref()
        .map(|handles| {
            handles
                .task_manager
                .lock()
                .map(|manager| summary(&manager))
                .unwrap_or_else(
                    |_| json!({"status":"unavailable","reason":"task registry lock poisoned"}),
                )
        })
        .unwrap_or_else(|| json!({"status":"not_registered"}));
    let disk = (|| -> Result<serde_json::Value, String> {
        use std::io::Read;
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(json!({"status":"missing"}));
            }
            Err(error) => return Err(error.to_string()),
        };
        let mut bytes = Vec::new();
        file.take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Ok(json!({"status":"too_large","limit_bytes":16*1024*1024}));
        }
        let snapshot: poem_task::TaskManagerSnapshot =
            serde_json::from_slice(&bytes).map_err(|error| {
                t_with_params(
                    "cli.tasks.invalidSnapshot",
                    &[
                        ("category", format!("{:?}", error.classify()).as_str()),
                        ("line", error.line().to_string().as_str()),
                        ("column", error.column().to_string().as_str()),
                    ],
                )
            })?;
        let manager = TaskManager::from_snapshot(snapshot).map_err(|error| error.to_string())?;
        Ok(summary(&manager))
    })()
    .unwrap_or_else(
        |error| json!({"status":"unavailable_or_invalid","error":poem_secrets::sanitize(&error)}),
    );
    json!({"selected_session":session.as_str(),"selection":if selected.is_some(){"explicit user selector"}else{"native current/parent session"},
        "snapshot_path":path,"in_process_registry":memory,"disk_snapshot":disk,"current_process_id":std::process::id(),
        "cpu_samples":null,"rss_bytes":null,"other_process_liveness":null,"daemon_protocol_verified":false,
        "contract":"Independent read-only observations, not automatically merged or treated as live process truth. No task migration, lock-file creation, process sampling, kill, signal, recovery, transcript scan or notification dispatch performed."})
}

fn tasks_list_snapshot_from_manager(manager: &TaskManager) -> Result<TasksListSnapshot, CliError> {
    let recovery = manager.recovery_audit();
    let mut tasks = manager
        .list()
        .into_iter()
        .map(|task| {
            let progress = task.progress.as_ref();
            TasksListItem {
                id: task.id.as_str().to_string(),
                status: render_status(task.status).to_string(),
                title: task.title,
                description: task.description,
                owner: task.owner,
                is_background: task.is_background,
                output_bytes: task.output.total_bytes(),
                progress_percent: progress.map(|progress| progress.percent()),
                progress_description: progress.map(|progress| progress.description.clone()),
                created_at_ms: task.created_at_ms,
                updated_at_ms: task.finished_at_ms.or(task.started_at_ms),
            }
        })
        .collect::<Vec<_>>();
    tasks.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(TasksListSnapshot {
        recovery: TasksRecoverySnapshot {
            background_total: recovery.background_total,
            resumable_background: recovery.resumable_background,
            waiting_dependencies: recovery.waiting_dependencies,
            missing_dependencies: recovery.missing_dependencies,
            paused_background: recovery.paused_background,
            terminal_background: recovery.terminal_background,
            recoverable_output_bytes: recovery.recoverable_output_bytes,
        },
        tasks,
    })
}

/// 渲染 tasks create 输出。
///
/// `context` 是 CLI 上下文；`id` 是任务 ID；`title` 是任务标题。TS 的 `/tasks`
/// 入口只打开 `BackgroundTasksDialog`，而 Rust headless 命令通过当前 session 的共享
/// `TaskManager` 创建非后台 workflow 任务并原子持久化，供 CLI/TUI/Agent tools 共用。
pub fn render_tasks_create(
    context: &CliContext,
    id: &str,
    title: &str,
) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::Config {
            reason: t("cli.tasks.createDisabled"),
        });
    }
    let title = title.trim();
    if title.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.tasks.titleEmpty"),
        });
    }
    let task_id = TaskId::new(id.to_string()).map_err(map_task_error)?;
    let handles = current_session_task_handles(context)?;
    let mut manager = handles
        .task_manager
        .lock()
        .map_err(|_| task_manager_lock_error())?;
    let previous = manager.clone();
    manager
        .create(
            task_id.clone(),
            title.to_string(),
            TaskKind::Workflow,
            false,
        )
        .map_err(map_task_error)?;
    if let Err(error) = manager.save_snapshot(&handles.task_snapshot_path()) {
        manager.restore_memory(previous);
        return Err(map_task_error(error));
    }
    Ok(format!(
        "task created: id={} status=pending kind=workflow title={}",
        task_id.as_str(),
        title
    ))
}

/// 渲染 tasks stop 输出。
///
/// `context` 是 CLI 上下文；`id` 是任务 ID。TS stop 会按任务类型调用
/// LocalShellTask/LocalAgentTask/RemoteAgentTask 等 kill 逻辑并更新 AppState；Rust 对
/// Shell/Agent 使用真实取消句柄，确认退出后才持久化 stopped，未知后台类型拒绝转换。
pub fn render_tasks_stop(context: &CliContext, id: &str) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::Config {
            reason: t("cli.tasks.stopDisabled"),
        });
    }
    let task = stop_session_task(context, id)?;
    Ok(format!(
        "task stopped: id={} kind={} title={}",
        task.id.as_str(),
        task.kind.name(),
        task.title
    ))
}

/// 停止当前会话中的真实任务，并在运行时已终止后保存终态。
pub fn stop_session_task(context: &CliContext, id: &str) -> Result<poem_task::Task, CliError> {
    let task_id = TaskId::new(id.to_string()).map_err(map_task_error)?;
    let handles = current_session_task_handles(context)?;
    let task = handles
        .task_manager
        .lock()
        .map_err(|_| task_manager_lock_error())?
        .get(&task_id)
        .cloned()
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("cli.tasks.notFound", &[("id", task_id.as_str())]),
        })?;

    if task.status == TaskStatus::Stopped {
        return Ok(task);
    }

    if task.is_background {
        match task.kind {
            TaskKind::Shell => stop_live_shell_task(&task)?,
            TaskKind::Agent => stop_live_agent_task(&handles, &task)?,
            kind => {
                return Err(CliError::Config {
                    reason: t_with_params(
                        "cli.tasks.noCancelController",
                        &[("id", task.id.as_str()), ("kind", kind.name())],
                    ),
                });
            }
        }
    }

    let mut manager = handles
        .task_manager
        .lock()
        .map_err(|_| task_manager_lock_error())?;
    let current = manager
        .get(&task_id)
        .cloned()
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("cli.tasks.notFoundAfterCancel", &[("id", task_id.as_str())]),
        })?;
    if current.status != TaskStatus::Stopped {
        let previous = manager.clone();
        if matches!(current.status, TaskStatus::Pending | TaskStatus::Scheduled) {
            manager.cancel_queued(&task_id).map_err(map_task_error)?;
        } else {
            manager
                .stop(&task_id, Duration::from_secs(5))
                .map_err(map_task_error)?;
        }
        if let Err(error) = manager.save_snapshot(&handles.task_snapshot_path()) {
            manager.restore_memory(previous);
            return Err(map_task_error(error));
        }
    }
    manager
        .get(&task_id)
        .cloned()
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("cli.tasks.notFoundAfterStop", &[("id", task_id.as_str())]),
        })
}

fn stop_live_shell_task(task: &poem_task::Task) -> Result<(), CliError> {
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
    let stopped = poem_tools::execution_tools::stop_background_shell_runtime(&task.id, process)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    if !stopped {
        return Err(CliError::Config {
            reason: t_with_params("cli.tasks.noShellHandle", &[("id", task.id.as_str())]),
        });
    }
    Ok(())
}

fn stop_live_agent_task(
    handles: &crate::session_agent_state::SessionAgentHandles,
    task: &poem_task::Task,
) -> Result<(), CliError> {
    let agent_id = task
        .metadata
        .get("agentLaunchRequest")
        .and_then(|value| value.get("name"))
        .and_then(serde_json::Value::as_str)
        .or(task.owner.as_deref())
        .unwrap_or_else(|| task.id.as_str());
    let agent_id = AgentId::new(agent_id.to_string()).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.tasks.invalidAgentId",
            &[
                ("id", task.id.as_str()),
                ("error", error.to_string().as_str()),
            ],
        ),
    })?;
    let token = handles
        .active_agent_cancellations
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.tasks.cancelRegistryPoisoned"),
        })?
        .get(&agent_id)
        .cloned()
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("cli.tasks.noLiveWorker", &[("id", task.id.as_str())]),
        })?;
    handles
        .control_plane
        .cancel(format!("tasks-stop:{}", task.id.as_str()), &agent_id)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.tasks.cancelAgentFailed",
                &[
                    ("id", agent_id.as_str()),
                    ("error", error.to_string().as_str()),
                ],
            ),
        })?;
    token.cancel();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let still_active = handles
            .active_agent_cancellations
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.tasks.cancelRegistryPoisoned"),
            })?
            .contains_key(&agent_id);
        if !still_active {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.tasks.cancelNotAcknowledged",
                    &[("id", agent_id.as_str())],
                ),
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 加载任务管理器。
///
/// `context` 是 CLI 上下文；返回值优先来自 JSON 快照。如果快照不存在，会读取旧 TSV
/// 文件并转换为内存管理器；该函数只读取磁盘，不写迁移结果。
fn load_task_manager(context: &CliContext) -> Result<TaskManager, CliError> {
    let handles = current_session_task_handles(context)?;
    let mut manager = handles
        .task_manager
        .lock()
        .map_err(|_| task_manager_lock_error())?;
    manager
        .refresh_snapshot(&handles.task_snapshot_path())
        .map_err(map_task_error)?;
    if manager.list().is_empty() {
        let imported = load_legacy_global_task_manager(context)?;
        if !imported.list().is_empty() {
            let previous = manager.clone();
            manager.restore_memory(imported);
            if let Err(error) = manager.save_snapshot(&handles.task_snapshot_path()) {
                manager.restore_memory(previous);
                return Err(map_task_error(error));
            }
        }
    }
    Ok(manager.clone())
}

/// 保存任务管理器快照。
///
/// `context` 是 CLI 上下文；`manager` 是完整任务状态。函数使用 `poem-task`
/// 快照格式写入 JSON，保留后台输出恢复所需字段。
#[cfg(test)]
fn save_task_manager(context: &CliContext, manager: &TaskManager) -> Result<(), CliError> {
    let handles = current_session_task_handles(context)?;
    let mut live = handles
        .task_manager
        .lock()
        .map_err(|_| task_manager_lock_error())?;
    let previous = live.clone();
    live.restore_memory(manager.clone());
    if let Err(error) = live.save_snapshot(&handles.task_snapshot_path()) {
        live.restore_memory(previous);
        return Err(map_task_error(error));
    }
    Ok(())
}

fn load_legacy_global_task_manager(context: &CliContext) -> Result<TaskManager, CliError> {
    let snapshot_path = legacy_json_tasks_path(context);
    if snapshot_path.is_file() {
        return TaskManager::load_snapshot(&snapshot_path).map_err(map_task_error);
    }
    load_legacy_tsv_tasks(context)
}

/// 读取旧 TSV 任务文件。
///
/// `context` 是 CLI 上下文；返回值是转换后的 `TaskManager`。旧格式只有
/// id/status/title，因此输出、进度和后台标记只能保持默认值。
fn load_legacy_tsv_tasks(context: &CliContext) -> Result<TaskManager, CliError> {
    let path = legacy_tasks_path(context);
    let mut manager = TaskManager::default();
    if !path.exists() {
        return Ok(manager);
    }
    let text = fs::read_to_string(&path).map_err(|error| CliError::Config {
        reason: t_with_params("tasks.readOldFileFailed", &[("error", &error.to_string())]),
    })?;
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let parts = line.splitn(3, '\t').collect::<Vec<_>>();
        if parts.len() != 3 {
            return Err(CliError::Config {
                reason: t_with_params(
                    "tasks.oldFileInvalidLine",
                    &[("line", &(index + 1).to_string())],
                ),
            });
        }
        let task_id = TaskId::new(parts[0]).map_err(map_task_error)?;
        manager
            .create(
                task_id.clone(),
                parts[2].to_string(),
                TaskKind::Shell,
                false,
            )
            .map_err(map_task_error)?;
        apply_legacy_status(&mut manager, &task_id, parts[1])?;
    }
    Ok(manager)
}

/// 应用旧 TSV 状态。
///
/// `manager` 是待更新任务管理器；`task_id` 是任务 ID；`status` 是旧字符串状态。
/// 函数只恢复可表达的状态，不执行真实任务。
fn apply_legacy_status(
    manager: &mut TaskManager,
    task_id: &TaskId,
    status: &str,
) -> Result<(), CliError> {
    match status {
        "pending" => Ok(()),
        "running" => manager
            .mark_in_progress_for_update(task_id)
            .map_err(map_task_error),
        "stopped" => {
            manager
                .mark_in_progress_for_update(task_id)
                .map_err(map_task_error)?;
            manager
                .stop(task_id, Duration::from_secs(1))
                .map_err(map_task_error)
        }
        "finished" => manager.finish(task_id).map_err(map_task_error),
        "failed" => manager.fail(task_id, "legacy-tsv").map_err(map_task_error),
        "paused" => {
            manager
                .mark_in_progress_for_update(task_id)
                .map_err(map_task_error)?;
            manager.pause(task_id).map_err(map_task_error)
        }
        _ => Err(CliError::Config {
            reason: t_with_params("tasks.unknownOldTaskStatus", &[("status", status)]),
        }),
    }
}

/// 返回 JSON 快照路径。
///
/// `context` 是 CLI 上下文；返回值位于 workspace `.poemai/tasks/tasks.json`。
fn legacy_json_tasks_path(context: &CliContext) -> PathBuf {
    poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
        .join("tasks")
        .join("tasks.json")
}

fn current_task_session_id(context: &CliContext) -> Result<SessionId, CliError> {
    let configured = context
        .config
        .get("currentSessionId")
        .or_else(|| context.config.get("sessionId"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());
    match configured {
        Some(value) => SessionId::new(value.to_string()).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.tasks.invalidSessionId",
                &[("error", error.to_string().as_str())],
            ),
        }),
        None => Ok(crate::runtime::default_cli_session_id()),
    }
}

fn current_session_task_handles(
    context: &CliContext,
) -> Result<crate::session_agent_state::SessionAgentHandles, CliError> {
    let session_id = current_task_session_id(context)?;
    context
        .session_agent_state
        .handles_for_session(
            &session_id,
            crate::runtime::session_agent_tasks_root(context, &session_id),
        )
        .map_err(|reason| CliError::Config { reason })
}

fn task_manager_lock_error() -> CliError {
    CliError::Config {
        reason: t("cli.tasks.managerLockPoisoned"),
    }
}

/// 返回旧 TSV 路径。
///
/// `context` 是 CLI 上下文；返回值用于迁移读取，不再作为新写入目标。
fn legacy_tasks_path(context: &CliContext) -> PathBuf {
    poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
        .join("tasks")
        .join("tasks.tsv")
}

/// 将任务错误映射为 CLI 错误。
///
/// `error` 是任务 crate 返回的结构化错误；返回值保留用户可见原因。
fn map_task_error(error: poem_task::TaskError) -> CliError {
    CliError::Config {
        reason: error.to_string(),
    }
}

/// 渲染任务状态。
///
/// `status` 是任务 crate 的枚举状态；返回值是 CLI 稳定输出标签。
fn render_status(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "pending",
        TaskStatus::Scheduled => "scheduled",
        TaskStatus::Running => "running",
        TaskStatus::Stopped => "stopped",
        TaskStatus::Finished => "finished",
        TaskStatus::Failed => "failed",
        TaskStatus::Paused => "paused",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_stuck_snapshot_reads_do_not_create_or_migrate_state() {
        let mut context = temp_context("readonly-stuck");
        let root = context.workspace_root.join("uncreated-state");
        context
            .config
            .insert("currentSessionId".into(), "stuck-fixture".into());
        context
            .config
            .insert("sessionAgentTasksSessionId".into(), "stuck-fixture".into());
        context.config.insert(
            "sessionAgentTasksRoot".into(),
            root.to_string_lossy().into(),
        );
        let missing = diagnostic_task_facts(&context, None);
        assert_eq!(missing["disk_snapshot"]["status"], "missing");
        assert_eq!(missing["in_process_registry"]["status"], "not_registered");
        assert!(!root.exists());
        assert!(context.session_agent_state.all_session_handles().is_empty());
        fs::create_dir_all(&root).unwrap();
        let mut manager = TaskManager::default();
        let id = TaskId::new("tracked-job").unwrap();
        manager
            .create_background(id.clone(), "private-title-secret", TaskKind::Agent, vec![])
            .unwrap();
        manager.start(&id).unwrap();
        manager.set_metadata(&id, "pid", 12345u64).unwrap();
        manager
            .set_metadata(&id, "env", "private-env-secret")
            .unwrap();
        manager
            .append_output(&id, "private-output-secret", "")
            .unwrap();
        let path = root.join("tasks.json");
        let bytes = serde_json::to_vec(&manager.snapshot()).unwrap();
        fs::write(&path, &bytes).unwrap();
        let facts = diagnostic_task_facts(&context, None);
        assert_eq!(facts["disk_snapshot"]["tasks"][0]["recorded_pid"], 12345);
        assert!(facts["other_process_liveness"].is_null());
        for secret in [
            "private-title-secret",
            "private-env-secret",
            "private-output-secret",
        ] {
            assert!(!facts.to_string().contains(secret));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!root.join("tasks.json.lock").exists());
        assert!(context.session_agent_state.all_session_handles().is_empty());
        assert_eq!(
            diagnostic_task_facts(&context, Some("../other"))["status"],
            "invalid_session"
        );
        let selected = diagnostic_task_facts(&context, Some("other-1"));
        assert_eq!(selected["selected_session"], "other-1");
        assert_eq!(
            context.config.get("currentSessionId").unwrap(),
            "stuck-fixture"
        );
        assert!(!context.workspace_root.join(".poemai").exists());
        fs::write(&path, r#"{"version":"private-parse-secret"}"#).unwrap();
        let invalid = diagnostic_task_facts(&context, None);
        assert_eq!(invalid["disk_snapshot"]["status"], "unavailable_or_invalid");
        assert!(!invalid.to_string().contains("private-parse-secret"));
    }

    /// 创建临时任务上下文。
    fn temp_context(name: &str) -> CliContext {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-tasks-{name}-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        CliContext::snapshot().with_workspace_root(root)
    }

    /// 校验 JSON 快照会恢复后台输出。
    #[test]
    fn tasks_list_restores_background_output_from_snapshot() {
        let context = temp_context("snapshot");
        let mut manager = TaskManager::default();
        let id = TaskId::new("bg-1").unwrap();
        manager
            .create_background(id.clone(), "agent job", TaskKind::Agent, vec![])
            .unwrap();
        manager.start(&id).unwrap();
        manager
            .append_output(&id, "stdout line\n", "stderr line\n")
            .unwrap();
        manager.update_progress(&id, 1, 2, "halfway").unwrap();
        save_task_manager(&context, &manager).unwrap();

        let output = render_tasks_list(&context).unwrap();
        // 新格式：树形层级文本，包含任务标题和子信息
        assert!(output.contains("bg-1"));
        assert!(output.contains("status=running"));
        assert!(output.contains("background=true"));
        assert!(output.contains("output_bytes=24"));
        assert!(output.contains("progress=50%"));
        assert!(output.contains("halfway"));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    /// 校验任务列表输出恢复审计摘要。
    #[test]
    fn tasks_list_reports_recovery_summary_for_waiting_background_task() {
        let context = temp_context("recovery");
        let mut manager = TaskManager::default();
        let blocker = TaskId::new("blocker").unwrap();
        let waiting = TaskId::new("waiting").unwrap();
        manager
            .create_background(blocker.clone(), "blocker", TaskKind::Agent, vec![])
            .unwrap();
        manager
            .create_background(waiting, "waiting", TaskKind::Agent, vec![blocker])
            .unwrap();
        save_task_manager(&context, &manager).unwrap();

        let output = render_tasks_list(&context).unwrap();

        // 新格式：recovery 摘要在 ● Tasks Recovery 行
        assert!(output.contains("background=2"));
        assert!(output.contains("resumable=1"));
        assert!(output.contains("waiting=1"));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    /// 校验旧 TSV 仍可读取。
    #[test]
    fn tasks_list_imports_legacy_tsv() {
        let context = temp_context("legacy");
        let path = legacy_tasks_path(&context);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "task-a\tstopped\tDemo task\n").unwrap();

        let output = render_tasks_list(&context).unwrap();
        // 新格式包含任务标题和 ID
        assert!(output.contains("task-a"));
        assert!(output.contains("status=stopped"));
        assert!(output.contains("Demo task"));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    /// 校验 create 写入当前 session 的真实非后台 workflow 任务。
    #[test]
    fn tasks_create_persists_session_workflow_task() {
        let context = temp_context("create");
        let output = render_tasks_create(&context, "task-a", "Demo task").unwrap();
        assert!(output.contains("status=pending"));
        let snapshot = load_tasks_list_snapshot(&context).unwrap();
        assert_eq!(snapshot.tasks.len(), 1);
        assert_eq!(snapshot.tasks[0].id, "task-a");
        assert!(!snapshot.tasks[0].is_background);
        let path = crate::runtime::session_agent_tasks_root(
            &context,
            &crate::runtime::default_cli_session_id(),
        )
        .join("tasks.json");
        assert!(path.is_file());
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    /// 校验 stop 对非后台运行任务执行真实状态转换并持久化。
    #[test]
    fn tasks_stop_persists_non_background_runtime_state() {
        let context = temp_context("stop");
        render_tasks_create(&context, "task-a", "Demo task").unwrap();
        let handles = current_session_task_handles(&context).unwrap();
        {
            let mut manager = handles.task_manager.lock().unwrap();
            manager.start(&TaskId::new("task-a").unwrap()).unwrap();
            manager
                .save_snapshot(&handles.task_snapshot_path())
                .unwrap();
        }
        let output = render_tasks_stop(&context, "task-a").unwrap();
        assert!(output.contains("task stopped"));
        let restored = TaskManager::load_snapshot(&handles.task_snapshot_path()).unwrap();
        assert_eq!(
            restored
                .get(&TaskId::new("task-a").unwrap())
                .unwrap()
                .status,
            TaskStatus::Stopped
        );
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn tasks_create_respects_write_policy() {
        let mut context = temp_context("create-read-only");
        context.allow_write = false;

        let error = render_tasks_create(&context, "task-a", "Demo task").unwrap_err();

        assert!(error.to_string().contains("allow_write=false"));
        let path = crate::runtime::session_agent_tasks_root(
            &context,
            &crate::runtime::default_cli_session_id(),
        )
        .join("tasks.json");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    #[test]
    fn tasks_stop_respects_write_policy_without_changing_state() {
        let mut context = temp_context("stop-read-only");
        render_tasks_create(&context, "task-a", "Demo task").unwrap();
        context.allow_write = false;

        let error = render_tasks_stop(&context, "task-a").unwrap_err();

        assert!(error.to_string().contains("allow_write=false"));
        let snapshot = load_tasks_list_snapshot(&context).unwrap();
        assert_eq!(snapshot.tasks[0].status, "pending");
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }
}
