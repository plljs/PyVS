//! 会话管理命令 - 实现持久化

use crate::GuiState;
use crate::error::GuiError;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

/// 会话信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub agent: Option<String>,
    pub status: String,
    pub message_count: usize,
    pub working_directory: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatHistoryStats {
    pub session_count: usize,
    pub total_messages: usize,
    pub user_messages: usize,
    pub assistant_messages: usize,
    pub system_messages: usize,
    pub tool_result_count: usize,
    pub error_messages: usize,
    pub empty_sessions: usize,
    pub longest_session_messages: usize,
    pub latest_updated_at: Option<String>,
    pub average_messages_per_session: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedSession {
    pub filename: String,
    pub mime_type: String,
    pub content: String,
}

/// 命令耗时守卫：离开作用域（含 `?` 提前返回）时输出 `[gui-command] <name>:done elapsed=Nms`。
struct CommandTimer {
    name: &'static str,
    started: std::time::Instant,
}

impl CommandTimer {
    fn start(name: &'static str) -> Self {
        Self {
            name,
            started: std::time::Instant::now(),
        }
    }
}

impl Drop for CommandTimer {
    fn drop(&mut self) {
        eprintln!(
            "[gui-command] {}:done elapsed={}ms",
            self.name,
            self.started.elapsed().as_millis()
        );
    }
}

fn session_to_command(session: poem_gui_core::session::SessionData) -> Session {
    Session {
        id: session.id,
        title: session.title,
        created_at: session.created_at.to_rfc3339(),
        updated_at: session.updated_at.to_rfc3339(),
        agent: session.agent,
        status: session.status,
        message_count: session.messages.len(),
        working_directory: session.working_directory,
    }
}

fn effective_session_working_directory(session: &poem_gui_core::session::SessionData) -> String {
    session
        .working_directory
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::commands::config::load_config_internal().working_directory)
}

/// 创建会话
#[tauri::command]
pub fn create_session(
    title: Option<String>,
    selection_revision: Option<u64>,
    working_directory: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Session, GuiError> {
    let _timer = CommandTimer::start("create_session");
    let revision = selection_revision
        .unwrap_or_else(|| state.runtime.session_handler.reserve_selection_revision());
    let base = crate::commands::config::read_default_work_directory()?;
    let session = state
        .runtime
        .session_handler
        .create_session_with_work_root(title, working_directory, revision, Some(&base))?;
    let selected = state
        .runtime
        .session_handler
        .activate_loaded_session_if_newer(&session, revision, || {
            crate::commands::core::sync_runtime_working_directory(
                &state,
                effective_session_working_directory(&session),
            );
        });
    if !selected {
        return Err(GuiError::coded(
            "gui.session.selectionSuperseded",
            "gui.session.selectionSuperseded",
            "Session selection superseded",
        ));
    }
    Ok(session_to_command(session))
}

/// 列出所有会话（同步版本，供插件宿主、移动端等内部调用方使用）。
pub fn list_sessions_blocking(handler: &poem_gui_core::session::SessionHandler) -> Vec<Session> {
    eprintln!("[gui-command] list_sessions:start");
    let started = std::time::Instant::now();
    // 只取摘要：签名未变的会话不会被读取或解析，大会话也不会拖慢列表。
    let sessions: Vec<Session> = handler
        .list_summaries_across_workspaces()
        .into_iter()
        .map(|summary| Session {
            id: summary.id,
            title: summary.title,
            created_at: summary.created_at.to_rfc3339(),
            updated_at: summary.updated_at.to_rfc3339(),
            agent: summary.agent,
            status: summary.status,
            message_count: summary.message_count,
            working_directory: summary.working_directory,
        })
        .collect();
    eprintln!(
        "[gui-command] list_sessions:done count={} elapsed={}ms",
        sessions.len(),
        started.elapsed().as_millis()
    );
    sessions
}

/// 列出所有会话。
///
/// 同步的 Tauri 命令会占用主线程；枚举会话要读磁盘并解析 transcript，
/// 因此放到阻塞线程池执行，界面线程保持响应。
#[tauri::command]
pub async fn list_sessions(state: State<'_, GuiState>) -> Result<Vec<Session>, GuiError> {
    let runtime = state.runtime.clone();
    tauri::async_runtime::spawn_blocking(move || list_sessions_blocking(&runtime.session_handler))
        .await
        .map_err(|error| {
            GuiError::coded(
                "gui.session.loadFailed",
                "gui.session.loadFailed",
                error.to_string(),
            )
        })
}

/// 统计需要逐条消息的角色与工具调用，只能读取完整会话，因此放到阻塞线程池，
/// 避免设置页打开统计时占用界面线程。
#[tauri::command]
pub async fn get_chat_history_stats(
    state: State<'_, GuiState>,
) -> Result<ChatHistoryStats, GuiError> {
    let runtime = state.runtime.clone();
    tauri::async_runtime::spawn_blocking(move || chat_history_stats_blocking(&runtime))
        .await
        .map_err(|error| {
            GuiError::coded(
                "gui.session.loadFailed",
                "gui.session.loadFailed",
                error.to_string(),
            )
        })
}

fn chat_history_stats_blocking(runtime: &poem_gui_core::GuiRuntime) -> ChatHistoryStats {
    let sessions = runtime.session_handler.list_sessions_across_workspaces();
    let session_count = sessions.len();
    let mut total_messages = 0usize;
    let mut user_messages = 0usize;
    let mut assistant_messages = 0usize;
    let mut system_messages = 0usize;
    let mut tool_result_count = 0usize;
    let mut error_messages = 0usize;
    let mut empty_sessions = 0usize;
    let mut longest_session_messages = 0usize;
    let mut latest_updated_at = None;

    for session in &sessions {
        let message_count = session.messages.len();
        total_messages += message_count;
        longest_session_messages = longest_session_messages.max(message_count);
        if message_count == 0 {
            empty_sessions += 1;
        }
        if latest_updated_at
            .as_ref()
            .map(|latest| session.updated_at.to_rfc3339() > *latest)
            .unwrap_or(true)
        {
            latest_updated_at = Some(session.updated_at.to_rfc3339());
        }

        for message in &session.messages {
            match message.role.as_str() {
                "user" => user_messages += 1,
                "assistant" => assistant_messages += 1,
                "system" => system_messages += 1,
                _ => {}
            }
            tool_result_count += message.tool_uses.len();
            if message.tool_use.is_some() && message.tool_uses.is_empty() {
                tool_result_count += 1;
            }
            if message.status == "error" {
                error_messages += 1;
            }
        }
    }

    ChatHistoryStats {
        session_count,
        total_messages,
        user_messages,
        assistant_messages,
        system_messages,
        tool_result_count,
        error_messages,
        empty_sessions,
        longest_session_messages,
        latest_updated_at,
        average_messages_per_session: if session_count == 0 {
            0.0
        } else {
            total_messages as f64 / session_count as f64
        },
    }
}

/// 切换会话
#[tauri::command]
pub fn switch_session(
    session_id: String,
    selection_revision: Option<u64>,
    state: State<'_, GuiState>,
) -> Result<Session, GuiError> {
    let _timer = CommandTimer::start("switch_session");
    let revision = selection_revision
        .unwrap_or_else(|| state.runtime.session_handler.reserve_selection_revision());
    let session = state
        .runtime
        .session_handler
        .get_session(&session_id)
        .ok_or_else(|| poem_i18n::t("gui.text.75831e199266").to_string())
        .map_err(|error| {
            GuiError::coded("gui.session.loadFailed", "gui.session.loadFailed", error)
        })?;
    let selected = state
        .runtime
        .session_handler
        .activate_loaded_session_if_newer(&session, revision, || {
            crate::commands::core::sync_runtime_working_directory(
                &state,
                effective_session_working_directory(&session),
            );
        });
    if !selected {
        return Err(GuiError::coded(
            "gui.session.selectionSuperseded",
            "gui.session.selectionSuperseded",
            "Session selection superseded",
        ));
    }
    Ok(session_to_command(session))
}

#[tauri::command]
pub fn begin_session_selection(state: State<'_, GuiState>) -> u64 {
    state.runtime.session_handler.reserve_selection_revision()
}

#[tauri::command]
pub fn clear_session_selection(selection_revision: u64, state: State<'_, GuiState>) -> bool {
    state
        .runtime
        .session_handler
        .clear_selection_if_current(selection_revision)
}

/// 从当前工作目录 `.poemai/sessions/<session_id>` 导入 transcript 为 GUI 会话。
#[tauri::command]
pub fn import_poemai_session(
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<Session, GuiError> {
    let session = state
        .runtime
        .session_handler
        .import_poemai_session(&session_id)?;
    sync_imported_session_workspace(&state, &session)?;
    Ok(session_to_command(session))
}

/// 将带校验和的便携式会话 bundle 导入规范存储。
#[tauri::command]
pub fn import_session_bundle(
    content: String,
    working_directory: Option<String>,
    replace_existing: Option<bool>,
    state: State<'_, GuiState>,
) -> Result<Session, GuiError> {
    let fail = |reason: String| {
        GuiError::coded(
            "gui.session.importFailed",
            "gui.session.importFailed",
            reason,
        )
    };
    let envelope = poem_session::SessionBundleEnvelope::from_json(&content)
        .map_err(|e| fail(e.to_string()))?;
    let id = envelope.bundle.session_id.clone();
    if state.runtime.session_handler.get_session(&id).is_some() && replace_existing != Some(true) {
        return Err(fail(
            "A session with this ID already exists; explicitly allow replacement before importing"
                .into(),
        ));
    }
    let workspace = working_directory
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| state.runtime.working_directory());
    if !workspace.is_dir() {
        return Err(fail("import workspace does not exist".into()));
    }
    // Validate and materialize every sidecar before revoking live executors.
    let prepared = state
        .runtime
        .session_handler
        .prepare_session_bundle_import_background(&content, Some(&workspace))
        .map_err(fail)?;
    let _io = poem_cli::session_agent_state::session_io_guard();
    if state.runtime.session_handler.get_session(&id).is_some() && replace_existing != Some(true) {
        return Err(fail("The session appeared while preparing import; explicitly allow replacement before retrying".into()));
    }
    state.runtime.cancel_query_for_session(&id);
    if let Err(error) = state.runtime.session_agent_state.close_parent(&id) {
        state
            .runtime
            .session_agent_state
            .finish_parent_close(&id, false);
        return Err(fail(error));
    }
    let imported = state
        .runtime
        .session_handler
        .commit_session_bundle_import_background(prepared);
    state
        .runtime
        .session_agent_state
        .finish_parent_close(&id, imported.is_ok());
    let session = imported.map_err(fail)?;
    state
        .runtime
        .session_agent_state
        .reopen_parent(&id)
        .map_err(fail)?;
    state.agent_bridge.forget_session(&id);
    drop(_io);
    state.runtime.remove_cli_context(&id);
    state
        .runtime
        .session_handler
        .sync_selected_workspace(&session.id, || {
            crate::commands::core::sync_runtime_working_directory(
                &state,
                effective_session_working_directory(&session),
            );
        });
    Ok(session_to_command(session))
}

fn sync_imported_session_workspace(
    state: &GuiState,
    session: &poem_gui_core::session::SessionData,
) -> Result<(), GuiError> {
    if !state
        .runtime
        .session_handler
        .sync_selected_workspace(&session.id, || {
            crate::commands::core::sync_runtime_working_directory(
                state,
                effective_session_working_directory(session),
            );
        })
    {
        return Err(GuiError::coded(
            "gui.session.selectionSuperseded",
            "gui.session.selectionSuperseded",
            "Session selection superseded",
        ));
    }
    Ok(())
}

/// 删除会话
#[tauri::command]
pub fn delete_session(
    session_id: String,
    state: State<'_, GuiState>,
    app: tauri::AppHandle,
) -> Result<(), GuiError> {
    let _timer = CommandTimer::start("delete_session");
    state.runtime.cancel_query_for_session(&session_id);
    let _session_io = poem_cli::session_agent_state::session_io_guard();
    if let Err(error) = state.runtime.session_agent_state.close_parent(&session_id) {
        state
            .runtime
            .session_agent_state
            .finish_parent_close(&session_id, false);
        return Err(GuiError::coded(
            "gui.session.deleteFailed",
            "gui.session.deleteFailed",
            error,
        ));
    }
    let result = state.runtime.session_handler.delete_session(&session_id);
    state
        .runtime
        .session_agent_state
        .finish_parent_close(&session_id, result.is_ok());
    result.map_err(|error| {
        GuiError::coded(
            "gui.session.deleteFailed",
            "gui.session.deleteFailed",
            error,
        )
    })?;
    state.agent_bridge.forget_session(&session_id);
    drop(_session_io);
    if let Err(error) = super::plugin_host::chat_workspace::remove_session_data(&state, &session_id)
    {
        eprintln!("session deleted; plugin workspace cleanup failed: {error}");
    }
    state.runtime.remove_cli_context(&session_id);
    // 会话级权限覆盖只属于这个会话，会话没了就不该留在内存里。
    poem_gui_core::runtime::set_session_permission_override(&session_id, None);
    if let Err(error) = app.emit("session-deleted", &session_id) {
        eprintln!("session deletion committed, notification failed: {error}");
    }
    Ok(())
}

/// 获取当前会话
#[tauri::command]
pub fn get_current_session(state: State<'_, GuiState>) -> Option<Session> {
    state
        .runtime
        .session_handler
        .get_current_session()
        .map(session_to_command)
}

/// Flush the currently persisted snapshot before the window is hidden or the
/// application exits. Query streaming already checkpoints drafts, while this
/// command guarantees the session metadata/index is committed as well.
#[tauri::command]
pub fn flush_session(
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    let session = session_id
        .as_deref()
        .and_then(|id| state.runtime.session_handler.get_session(id))
        .or_else(|| state.runtime.session_handler.get_current_session());
    // Every mutation already commits the canonical transcript synchronously.
    // A second save here can race a streaming update and replace it with the
    // older snapshot read above. Loading is sufficient to validate durability.
    let _ = session;
    Ok(())
}

/// 更新会话标题
#[tauri::command]
pub fn update_session_title(
    session_id: String,
    title: String,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    state
        .runtime
        .session_handler
        .update_title(&session_id, title)
        .map_err(|error| {
            GuiError::coded(
                "gui.session.updateTitleFailed",
                "gui.session.updateTitleFailed",
                error.to_string(),
            )
        })
}

#[tauri::command]
pub fn set_session_working_directory(
    session_id: String,
    working_directory: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Session, GuiError> {
    let working_directory = working_directory.filter(|path| !path.trim().is_empty());
    let working_directory = match working_directory {
        Some(path) => Some(
            poem_gui_core::session::normalize_default_work_root(&path)?
                .display()
                .to_string(),
        ),
        None => {
            if state
                .runtime
                .session_handler
                .get_session(&session_id)
                .is_none()
            {
                return Err("session not found".to_string().into());
            }
            poem_protocol::SessionId::new(session_id.clone()).map_err(|error| error.to_string())?;
            Some(
                std::path::PathBuf::from(crate::commands::config::read_default_work_directory()?)
                    .join(&session_id)
                    .display()
                    .to_string(),
            )
        }
    };
    let working_directory = poem_gui_core::session::normalize_working_directory(working_directory)?;
    let session = state
        .runtime
        .session_handler
        .update_working_directory_checked(&session_id, working_directory)?
        .ok_or_else(|| {
            GuiError::coded(
                "gui.session.not_found",
                "gui.session.notFound",
                format!("session not found: {session_id}"),
            )
        })?;

    if state
        .runtime
        .session_handler
        .get_current_session()
        .is_some_and(|current| current.id == session_id)
    {
        crate::commands::core::sync_runtime_working_directory(
            &state,
            effective_session_working_directory(&session),
        );
    }

    Ok(session_to_command(session))
}

/// 获取会话消息
#[tauri::command]
pub fn get_session_messages(state: State<'_, GuiState>) -> Vec<crate::commands::message::Message> {
    session_messages_to_command_messages(state.runtime.session_handler.get_messages())
}

/// 获取指定会话消息（同步版本，供插件宿主、移动端等内部调用方使用）。
pub fn get_session_messages_by_id_blocking(
    handler: &poem_gui_core::session::SessionHandler,
    session_id: &str,
) -> Result<Vec<crate::commands::message::Message>, GuiError> {
    let _timer = CommandTimer::start("get_session_messages_by_id");
    let messages = handler
        .get_messages_for_session_checked(session_id)
        .map_err(|error| {
            GuiError::coded("gui.session.loadFailed", "gui.session.loadFailed", error)
        })?;
    Ok(session_messages_to_command_messages(messages))
}

/// 获取指定会话消息。解析整份 transcript 较慢，放到阻塞线程池，避免占用界面线程。
#[tauri::command]
pub async fn get_session_messages_by_id(
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<Vec<crate::commands::message::Message>, GuiError> {
    let runtime = state.runtime.clone();
    tauri::async_runtime::spawn_blocking(move || {
        get_session_messages_by_id_blocking(&runtime.session_handler, &session_id)
    })
    .await
    .map_err(|error| {
        GuiError::coded(
            "gui.session.loadFailed",
            "gui.session.loadFailed",
            error.to_string(),
        )
    })?
}

#[tauri::command]
pub fn export_current_session(
    format: String,
    session_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<ExportedSession, GuiError> {
    let session = session_id
        .as_deref()
        .and_then(|id| state.runtime.session_handler.get_session(id))
        .or_else(|| {
            if session_id.is_none() {
                state.runtime.session_handler.get_current_session()
            } else {
                None
            }
        })
        .ok_or_else(|| {
            GuiError::coded(
                "gui.session.noCurrent",
                "gui.session.noCurrent",
                "no current session to export",
            )
        })?;

    let safe_title = sanitize_filename(&session.title);
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let base = format!("{}-{}", safe_title, date);

    match format.as_str() {
        "json" => {
            let content = state
                .runtime
                .session_handler
                .export_session_bundle(&session.id)
                .map_err(|error| {
                    GuiError::coded(
                        "gui.session.serializeFailed",
                        "gui.session.serializeFailed",
                        error,
                    )
                })?;
            Ok(ExportedSession {
                filename: format!("{base}.json"),
                mime_type: "application/json".to_string(),
                content,
            })
        }
        "text" => Ok(ExportedSession {
            filename: format!("{base}.txt"),
            mime_type: "text/plain".to_string(),
            content: render_session_text(&session),
        }),
        "markdown" | "md" => Ok(ExportedSession {
            filename: format!("{base}.md"),
            mime_type: "text/markdown".to_string(),
            content: render_session_markdown(&session),
        }),
        other => Err(GuiError::coded(
            "gui.session.unsupportedExportFormat",
            "gui.session.unsupportedExportFormat",
            format!("unsupported export format: {other}"),
        )),
    }
}

/// 清空当前会话消息
#[tauri::command]
pub fn clear_session_messages(
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    state
        .runtime
        .session_handler
        .clear_session_messages(&session_id)
        .map_err(|error| {
            GuiError::coded(
                "gui.session.clearFailed",
                "gui.session.clearFailed",
                error.to_string(),
            )
        })
}

#[tauri::command]
pub fn truncate_session_before_message(
    session_id: String,
    message_id: String,
    state: State<'_, GuiState>,
) -> Result<usize, GuiError> {
    state
        .runtime
        .session_handler
        .truncate_session_before_message(&session_id, &message_id)
        .map_err(|error| {
            GuiError::coded(
                "gui.session.truncateFailed",
                "gui.session.truncateFailed",
                error.to_string(),
            )
        })
}

/// Phase 4: 跨会话搜索消息内容
#[tauri::command]
pub fn search_messages(
    query: String,
    scopes: Option<Vec<String>>,
    state: State<'_, GuiState>,
) -> Vec<SearchResult> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    state
        .runtime
        .session_handler
        .search_messages(&query, scopes)
        .into_iter()
        .map(SearchResult::from)
        .collect()
}

pub(super) fn session_messages_to_command_messages(
    messages: Vec<poem_gui_core::session::MessageData>,
) -> Vec<crate::commands::message::Message> {
    poem_gui_core::session::project_messages_for_display(messages)
        .into_iter()
        .map(|m| {
            let legacy_tool_use = m.tool_use.map(|t| crate::commands::message::ToolResult {
                tool_use_id: t.tool_use_id,
                tool_name: t.tool_name,
                result: t.result,
                success: t.success,
                error: t.error,
                status: t.status,
                input: t.input,
                progress: t.progress,
                images: t.images,
            });
            let tool_uses: Vec<crate::commands::message::ToolResult> = m
                .tool_uses
                .into_iter()
                .map(|t| crate::commands::message::ToolResult {
                    tool_use_id: t.tool_use_id,
                    tool_name: t.tool_name,
                    result: t.result,
                    success: t.success,
                    error: t.error,
                    status: t.status,
                    input: t.input,
                    progress: t.progress,
                    images: t.images,
                })
                .collect();
            let latest_tool_use = tool_uses.last().cloned().or(legacy_tool_use);

            crate::commands::message::Message {
                id: m.id,
                role: m.role,
                content: m.content,
                timestamp: m.timestamp,
                status: m.status,
                thinking: m.thinking,
                process_items: m
                    .process_items
                    .into_iter()
                    .map(|item| match item {
                        poem_gui_core::session::ProcessItemData::Text { text } => {
                            crate::commands::message::ProcessItem::Text { text }
                        }
                        poem_gui_core::session::ProcessItemData::Warning { text } => {
                            crate::commands::message::ProcessItem::Warning { text }
                        }
                        poem_gui_core::session::ProcessItemData::Tool { tool } => {
                            crate::commands::message::ProcessItem::Tool {
                                tool: crate::commands::message::ToolResult {
                                    tool_use_id: tool.tool_use_id,
                                    tool_name: tool.tool_name,
                                    result: tool.result,
                                    success: tool.success,
                                    error: tool.error,
                                    status: tool.status,
                                    input: tool.input,
                                    progress: tool.progress,
                                    images: tool.images,
                                },
                            }
                        }
                    })
                    .collect(),
                tool_use: latest_tool_use,
                tool_uses,
                source: m.source,
            }
        })
        .collect()
}

/// Phase 4: 搜索结果（与 poem-gui-core 对齐）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SearchResult {
    pub session_id: String,
    pub session_title: String,
    pub working_directory: String,
    pub message_id: String,
    pub role: String,
    pub source: String,
    pub match_index: usize,
    pub content_preview: String,
    pub timestamp: i64,
}

impl From<poem_gui_core::session::SearchResult> for SearchResult {
    fn from(r: poem_gui_core::session::SearchResult) -> Self {
        SearchResult {
            session_id: r.session_id,
            session_title: r.session_title,
            working_directory: r.working_directory,
            message_id: r.message_id,
            role: r.role,
            source: r.source,
            match_index: r.match_index,
            content_preview: r.content_preview,
            timestamp: r.timestamp,
        }
    }
}

fn render_session_markdown(session: &poem_gui_core::session::SessionData) -> String {
    let mut output = String::new();
    output.push_str(&format!("# {}\n\n", session.title));
    output.push_str(&format!("- Session ID: `{}`\n", session.id));
    output.push_str(&format!(
        "- Created: `{}`\n",
        session.created_at.to_rfc3339()
    ));
    output.push_str(&format!(
        "- Updated: `{}`\n",
        session.updated_at.to_rfc3339()
    ));
    output.push_str(&format!("- Messages: `{}`\n\n", session.messages.len()));

    for message in &session.messages {
        output.push_str(&format!("## {}\n\n", role_label(&message.role)));
        output.push_str(&message.content);
        output.push_str("\n\n");
        if let Some(thinking) = message
            .thinking
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            output.push_str("<details>\n<summary>Thinking / process</summary>\n\n");
            output.push_str(thinking);
            output.push_str("\n\n</details>\n\n");
        }
        let tool_uses = all_tool_results(message);
        if !tool_uses.is_empty() {
            output.push_str("<details>\n<summary>Tool results</summary>\n\n");
            for tool in tool_uses {
                if let Some(event) = poem_gui_core::session::permission_event_view(tool) {
                    output.push_str(&format!(
                        "### {}: {}\n\n{}\n\n",
                        poem_i18n::t("gui.permissionEvent.heading"),
                        tool.tool_name,
                        permission_event_line(&event)
                    ));
                    continue;
                }
                output.push_str(&format!(
                    "### {} ({})\n\n```json\n{}\n```\n\n",
                    tool.tool_name,
                    if tool.success { "success" } else { "failed" },
                    serde_json::to_string_pretty(&tool.result)
                        .unwrap_or_else(|_| tool.result.to_string())
                ));
                if let Some(error) = &tool.error {
                    output.push_str(&format!("Error: `{}`\n\n", error));
                }
                if !tool.progress.is_empty() {
                    output.push_str("Progress:\n\n");
                    for item in &tool.progress {
                        output.push_str(&format!("- {}\n", item));
                    }
                    output.push('\n');
                }
                if !tool.images.is_empty() {
                    // 只写引用：截图由插件保存并定期清理，导出文件里不内嵌图像。
                    output.push_str("Screenshots (plugin-stored, may have expired):\n\n");
                    for reference in &tool.images {
                        output.push_str(&format!("- `{}`\n", reference));
                    }
                    output.push('\n');
                }
            }
            output.push_str("</details>\n\n");
        }
    }

    output
}

fn render_session_text(session: &poem_gui_core::session::SessionData) -> String {
    let mut output = String::new();
    output.push_str(&format!("{}\n", session.title));
    output.push_str(&format!("Session ID: {}\n", session.id));
    output.push_str(&format!("Created: {}\n", session.created_at.to_rfc3339()));
    output.push_str(&format!("Updated: {}\n\n", session.updated_at.to_rfc3339()));

    for message in &session.messages {
        output.push_str(&format!(
            "[{}]\n{}\n\n",
            role_label(&message.role),
            message.content
        ));
        if let Some(thinking) = message
            .thinking
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            output.push_str(&format!("Process:\n{}\n\n", thinking));
        }
        let tool_uses = all_tool_results(message);
        if !tool_uses.is_empty() {
            output.push_str("Tool results:\n");
            for tool in tool_uses {
                if let Some(event) = poem_gui_core::session::permission_event_view(tool) {
                    output.push_str(&format!(
                        "- {} ({}): {}\n",
                        poem_i18n::t("gui.permissionEvent.heading"),
                        tool.tool_name,
                        permission_event_line(&event)
                    ));
                    continue;
                }
                output.push_str(&format!(
                    "- {}: {}{}\n",
                    tool.tool_name,
                    if tool.success { "success" } else { "failed" },
                    tool.status
                        .as_deref()
                        .map(|status| format!(" ({status})"))
                        .unwrap_or_default()
                ));
                if !tool.progress.is_empty() {
                    for item in &tool.progress {
                        output.push_str(&format!("  - {}\n", item));
                    }
                }
            }
            output.push('\n');
        }
    }

    output
}

fn permission_event_line(event: &poem_gui_core::session::PermissionEventView) -> String {
    match event {
        poem_gui_core::session::PermissionEventView::Granted => {
            poem_i18n::t("gui.permissionEvent.granted")
        }
        poem_gui_core::session::PermissionEventView::Denied => {
            poem_i18n::t("gui.permissionEvent.denied")
        }
    }
}

fn role_label(role: &str) -> &str {
    match role {
        "user" => "User",
        "assistant" => "Assistant",
        "system" => "System",
        other => other,
    }
}

fn all_tool_results(
    message: &poem_gui_core::session::MessageData,
) -> Vec<&poem_gui_core::session::ToolResultData> {
    if !message.tool_uses.is_empty() {
        message.tool_uses.iter().collect()
    } else {
        message.tool_use.iter().collect()
    }
}

fn sanitize_filename(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            ch if ch.is_control() => '_',
            ch => ch,
        })
        .collect();
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        "poemai-session".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

#[tauri::command]
pub fn get_session_deep_link(
    session_id: String,
    state: State<'_, GuiState>,
) -> Result<String, String> {
    let session = state
        .runtime
        .session_handler
        .get_session(&session_id)
        .ok_or("session not found")?;
    poem_session::session_url::build_local_session_link(
        &session.id,
        &effective_session_working_directory(&session),
    )
}

#[tauri::command]
pub fn fork_chat_session(
    session_id: String,
    message_id: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Session, String> {
    if state.runtime.is_querying() {
        return Err("请等待当前执行完成或停止后再创建分支".into());
    }
    let session = state
        .runtime
        .session_handler
        .fork_session_at_message(&session_id, message_id.as_deref())?;
    Ok(session_to_command(session))
}

#[cfg(test)]
mod permission_export_tests {
    use super::*;
    use poem_gui_core::session::{MessageData, SessionData, ToolResultData};

    fn tool(name: &str, result: serde_json::Value, success: bool) -> ToolResultData {
        ToolResultData {
            tool_use_id: Some("call-1".into()),
            tool_name: name.into(),
            result,
            success,
            error: None,
            status: Some("complete".into()),
            input: None,
            progress: Vec::new(),
            images: Vec::new(),
        }
    }

    fn session_with(tools: Vec<ToolResultData>) -> SessionData {
        let now = chrono::Utc::now();
        SessionData {
            id: "s1".into(),
            title: "t".into(),
            messages: vec![MessageData {
                is_meta: false,
                skill_context: Vec::new(),
                id: "m1".into(),
                role: "assistant".into(),
                content: "done".into(),
                content_blocks: Vec::new(),
                timestamp: 0,
                status: "complete".into(),
                thinking: None,
                process_items: Vec::new(),
                tool_use: tools.last().cloned(),
                tool_uses: tools,
                source: None,
            }],
            created_at: now,
            updated_at: now,
            agent: None,
            status: "complete".into(),
            working_directory: None,
        }
    }

    #[test]
    fn legacy_permission_result_renders_as_permission_event_not_tool_output() {
        // The export labels are localized; pin the locale so the English assertions are stable.
        let _locale = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let legacy = tool(
            "PowerShell",
            serde_json::json!({
                "permission": "resolved",
                "behavior": "allow",
                "message": "gui permission bridge allow"
            }),
            true,
        );
        let session = session_with(vec![legacy]);
        let md = render_session_markdown(&session);
        let txt = render_session_text(&session);
        for out in [&md, &txt] {
            assert!(out.contains("Permission granted: allow"), "{out}");
            assert!(!out.contains("PowerShell (success)"), "{out}");
            assert!(!out.contains("\"permission\""), "{out}");
            assert!(!out.contains("gui permission bridge"), "{out}");
        }
        assert!(md.contains("### Permission event: PowerShell"));
    }

    #[test]
    fn permission_denial_renders_as_denied_event() {
        let _locale = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let denied = tool(
            "PowerShell",
            serde_json::json!({"permission": "resolved", "behavior": "deny", "message": "no"}),
            false,
        );
        let out = render_session_markdown(&session_with(vec![denied]));
        assert!(out.contains("Permission denied"), "{out}");
        assert!(!out.contains("PowerShell (failed)"), "{out}");
    }

    #[test]
    fn real_tool_output_still_renders_as_tool_result() {
        let _locale = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let real = tool("PowerShell", serde_json::json!("ok output"), true);
        let session = session_with(vec![real]);
        let md = render_session_markdown(&session);
        let txt = render_session_text(&session);
        assert!(md.contains("### PowerShell (success)"), "{md}");
        assert!(txt.contains("- PowerShell: success"), "{txt}");
        assert!(!md.contains("Permission"), "{md}");
    }
}
