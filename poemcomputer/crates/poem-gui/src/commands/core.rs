//! 核心命令 - 实现真正的功能

use crate::GuiState;
use crate::error::GuiError;
use crate::events::emit_panel_detached;
use crate::events::emit_query_event;
use poem_i18n::t_with_params;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use tauri::{AppHandle, Emitter, Manager, State};

pub(crate) struct QueryRuntimeGuard {
    runtime: Arc<poem_gui_core::GuiRuntime>,
    query_id: u64,
}

impl QueryRuntimeGuard {
    pub(crate) fn new(runtime: Arc<poem_gui_core::GuiRuntime>, query_id: u64) -> Self {
        Self { runtime, query_id }
    }
}

impl Drop for QueryRuntimeGuard {
    fn drop(&mut self) {
        self.runtime.end_query_if(self.query_id);
    }
}

#[derive(Debug, Default)]
struct PersistedAssistantDraft {
    message_id: String,
    session_id: String,
    content: String,
    thinking: String,
    status: String,
    tool_uses: Vec<poem_gui_core::session::ToolResultData>,
    process_items: Vec<poem_gui_core::session::ProcessItemData>,
    route_content_to_thinking: bool,
    streamed_assistant_text: String,
    assistant_text_spans: Vec<AssistantTextSpan>,
    persistence_error: Option<String>,
}

#[derive(Debug)]
struct AssistantTextSpan {
    in_thinking: bool,
    start: usize,
    end: usize,
    process: Option<(usize, usize, usize)>,
}

// The latest assistant snapshot may be newer than the periodic checkpoint
// when the window is closed. Keep active drafts process-wide so shutdown can
// synchronously persist text, tool progress, and errors before exiting.
static ACTIVE_ASSISTANT_DRAFTS: OnceLock<
    StdMutex<HashMap<String, Arc<StdMutex<PersistedAssistantDraft>>>>,
> = OnceLock::new();

/// The API profile and model each session last used. Entry points that carry no explicit choice
/// (plugin `chat.send`, mobile relay, slash commands, resume) follow the session instead of
/// falling back to the global settings, so every call in one conversation uses one model and API.
static SESSION_API_SELECTION: OnceLock<
    StdMutex<HashMap<String, (Option<String>, Option<String>)>>,
> = OnceLock::new();

/// Records an explicit choice for `session_id` and returns the selection to use for this request.
/// A new profile without a model clears the remembered model, which belonged to the old profile.
fn resolve_session_api_selection(
    session_id: &str,
    profile_id: Option<String>,
    model: Option<String>,
) -> (Option<String>, Option<String>) {
    let clean = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let (profile_id, model) = (clean(profile_id), clean(model));
    let mut map = SESSION_API_SELECTION
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = map.entry(session_id.to_string()).or_default();
    if let Some(profile_id) = profile_id {
        if entry.0.as_deref() != Some(profile_id.as_str()) {
            entry.1 = None;
        }
        entry.0 = Some(profile_id);
    }
    if let Some(model) = model {
        entry.1 = Some(model);
    }
    entry.clone()
}

/// 把从元数据读到的选择放进内存缓存（只在缓存里还没有这个会话时）。
fn seed_session_api_selection(session_id: &str, profile_id: Option<String>, model: Option<String>) {
    let mut map = SESSION_API_SELECTION
        .get_or_init(|| StdMutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.entry(session_id.to_string()).or_insert((
        profile_id.filter(|v| !v.trim().is_empty()),
        model.filter(|v| !v.trim().is_empty()),
    ));
}

/// 记住的档案已被删除，或记住的模型已不在档案里时，退回全局配置，而不是让整个会话报错。
/// `explicit` 为真表示这次请求自己带了选择；那种情况下保持原样，让调用方得到明确的错误。
fn validate_session_api_selection(
    profile_id: Option<String>,
    model: Option<String>,
    explicit: bool,
) -> (Option<String>, Option<String>) {
    if explicit {
        return (profile_id, model);
    }
    let Some(id) = profile_id.as_deref() else {
        return (profile_id, model);
    };
    let Ok(profile) = crate::commands::config::api_profile_by_id(id) else {
        eprintln!(
            "[gui-query] remembered API profile {id} no longer exists; using global settings"
        );
        return (None, None);
    };
    let model = model.filter(|model| {
        profile.model == *model || profile.models.iter().any(|known| known == model)
    });
    (profile_id, model)
}

#[cfg(test)]
mod validate_selection_tests {
    use super::validate_session_api_selection as validate;

    #[test]
    fn explicit_choices_and_empty_selections_pass_through_untouched() {
        assert_eq!(
            validate(Some("gone".into()), Some("m".into()), true),
            (Some("gone".into()), Some("m".into()))
        );
        assert_eq!(
            validate(None, Some("m".into()), false),
            (None, Some("m".into()))
        );
    }
}

fn active_assistant_drafts()
-> &'static StdMutex<HashMap<String, Arc<StdMutex<PersistedAssistantDraft>>>> {
    ACTIVE_ASSISTANT_DRAFTS.get_or_init(|| StdMutex::new(HashMap::new()))
}

struct ActiveDraftGuard {
    key: String,
}

impl Drop for ActiveDraftGuard {
    fn drop(&mut self) {
        if let Ok(mut drafts) = active_assistant_drafts().lock() {
            drafts.remove(&self.key);
        }
    }
}

fn draft_status_is_terminal(status: &str) -> bool {
    matches!(status, "complete" | "error" | "cancelled")
}

/// Marks a draft that is still non-terminal as `error`. Returns true when the
/// draft was settled, so callers know a terminal state must be announced.
fn settle_unfinished_draft(
    draft: &Arc<StdMutex<PersistedAssistantDraft>>,
    handler: &Arc<poem_gui_core::session::SessionHandler>,
) -> bool {
    let settled = match draft.lock() {
        Ok(mut draft) if !draft_status_is_terminal(&draft.status) => {
            draft.status = "error".to_string();
            true
        }
        _ => false,
    };
    if settled {
        persist_assistant_draft(handler, draft);
    }
    settled
}

/// Runs when the query function exits by any path it does not settle itself
/// (early `?` returns, unwinding). Terminal exits already set a final status,
/// so this is a no-op for them.
struct DraftSettleGuard {
    draft: Arc<StdMutex<PersistedAssistantDraft>>,
    session_handler: Arc<poem_gui_core::session::SessionHandler>,
    app_handle: AppHandle,
    session_id: String,
}

impl Drop for DraftSettleGuard {
    fn drop(&mut self) {
        if !settle_unfinished_draft(&self.draft, &self.session_handler) {
            return;
        }
        let message = t_with_params("gui.query.endedUnexpectedly", &[]);
        let _ = emit_query_event(
            &self.app_handle,
            "error",
            serde_json::json!({
                "message": message,
                "sessionId": self.session_id
            }),
        );
        let _ = emit_query_event(
            &self.app_handle,
            "finished",
            serde_json::json!({
                "sessionId": self.session_id
            }),
        );
    }
}

/// Flush every in-flight assistant draft before hiding or exiting the GUI.
pub(crate) fn flush_active_query_drafts(handler: &Arc<poem_gui_core::session::SessionHandler>) {
    let drafts = active_assistant_drafts()
        .lock()
        .map(|drafts| drafts.values().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    for draft in drafts {
        persist_assistant_draft(handler, &draft);
    }
}

fn core_history_from_messages(
    messages: Vec<poem_gui_core::session::MessageData>,
    current_user_message_id: &str,
) -> Vec<poem_protocol::Message> {
    let context_start = messages
        .iter()
        .rposition(|message| message.status == "context_summary")
        .unwrap_or(0);
    let history = messages
        .into_iter()
        .skip(context_start)
        .filter(|message| message.id != current_user_message_id)
        // 主机斜杠命令输出为 GUI 连续性而持久化，但不是
        // 对话模型输入或附加的系统提示权限。
        .filter(|message| message.status != "command")
        // Plugin-written messages (chat.append) are for the user to read. The model must not see them
        // as something it said earlier, so they never enter the model history.
        .filter(|message| message.source.is_none())
        .filter(|message| {
            // 过滤空 assistant placeholder 消息：content 为空且无 content_blocks 的
            // assistant 消息会导致 API 报错（OpenAI: content or tool_calls must be set；
            // Anthropic: tool_use without tool_result）。这些是 GUI 创建的占位消息，
            // 不应发送给模型。
            if message.role == "assistant" {
                let has_text = !message.content.trim().is_empty();
                let has_blocks = !message.content_blocks.is_empty()
                    && message
                        .content_blocks
                        .iter()
                        .any(|block| {
                            !matches!(block, poem_protocol::ContentBlock::Text { text } if text.trim().is_empty())
                        });
                let has_thinking = message
                    .thinking
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty());
                has_text || has_blocks || has_thinking
            } else {
                true
            }
        })
        .map(poem_protocol::Message::from)
        .collect();

    normalize_gui_tool_history(history)
}

/// GUI 存储一个可见的 assistant 回合及其工具调用、工具结果和最终文本。
/// 协议提供者要求这些部分为单独的消息，因此在将历史交给共享运行时之前，
/// 需要将显示投影展开回有效的对话。
fn normalize_gui_tool_history(
    messages: Vec<poem_protocol::Message>,
) -> Vec<poem_protocol::Message> {
    use poem_protocol::{ContentBlock, Message, MessageRole};

    // 已损坏会话的自愈：name 为空的 ToolUse 会被协议层拒绝，这里将其丢弃，
    // 并同时丢弃对应的 ToolResult，防止产生孤立结果。仅影响发送给模型的副本。
    let mut empty_named_tool_ids = BTreeSet::<String>::new();
    for message in &messages {
        for block in &message.content {
            if let ContentBlock::ToolUse { id, name, .. } = block
                && name.trim().is_empty()
            {
                empty_named_tool_ids.insert(id.as_str().to_string());
            }
        }
    }

    let mut results_by_id = BTreeMap::<String, ContentBlock>::new();
    for message in &messages {
        for block in &message.content {
            match block {
                ContentBlock::ToolResult { tool_use_id, .. }
                | ContentBlock::ToolResultBlocks { tool_use_id, .. } => {
                    if empty_named_tool_ids.contains(tool_use_id.as_str()) {
                        continue;
                    }
                    results_by_id
                        .entry(tool_use_id.as_str().to_string())
                        .or_insert_with(|| block.clone());
                }
                _ => {}
            }
        }
    }

    let mut claimed_tool_use_ids = BTreeSet::new();
    let mut normalized = Vec::with_capacity(messages.len());

    for message in messages {
        if message.role != MessageRole::Assistant {
            let content = message
                .content
                .into_iter()
                .filter(|block| {
                    !matches!(
                        block,
                        ContentBlock::ToolResult { .. } | ContentBlock::ToolResultBlocks { .. }
                    )
                })
                .collect::<Vec<_>>();
            if has_provider_visible_content(&content) {
                normalized.push(Message {
                    role: message.role,
                    content,
                    cache_control: message.cache_control,
                    is_meta: message.is_meta,
                    skill_context: message.skill_context.clone(),
                });
            }
            continue;
        }

        let contains_inline_results = message.content.iter().any(|block| {
            matches!(
                block,
                ContentBlock::ToolResult { .. } | ContentBlock::ToolResultBlocks { .. }
            )
        });
        let mut non_tool_content = Vec::new();
        let mut tool_uses = Vec::new();
        let mut tool_use_ids = Vec::new();

        for block in message.content {
            match block {
                ContentBlock::ToolUse { ref id, .. }
                    if results_by_id.contains_key(id.as_str())
                        && !empty_named_tool_ids.contains(id.as_str())
                        && claimed_tool_use_ids.insert(id.as_str().to_string()) =>
                {
                    tool_use_ids.push(id.as_str().to_string());
                    tool_uses.push(block);
                }
                ContentBlock::ToolUse { .. }
                | ContentBlock::ToolResult { .. }
                | ContentBlock::ToolResultBlocks { .. } => {}
                other => non_tool_content.push(other),
            }
        }

        if tool_uses.is_empty() {
            if has_provider_visible_content(&non_tool_content) {
                normalized.push(Message {
                    role: MessageRole::Assistant,
                    content: non_tool_content,
                    cache_control: message.cache_control,
                    is_meta: message.is_meta,
                    skill_context: message.skill_context.clone(),
                });
            }
            continue;
        }

        let (mut call_content, final_content) = if contains_inline_results {
            non_tool_content
                .into_iter()
                .partition::<Vec<_>, _>(|block| matches!(block, ContentBlock::Thinking { .. }))
        } else {
            (non_tool_content, Vec::new())
        };
        call_content.extend(tool_uses);
        normalized.push(Message {
            role: MessageRole::Assistant,
            content: call_content,
            cache_control: message.cache_control.clone(),
            is_meta: message.is_meta,
            skill_context: message.skill_context.clone(),
        });

        let result_content = tool_use_ids
            .into_iter()
            .filter_map(|id| results_by_id.get(&id).cloned())
            .collect::<Vec<_>>();
        if !result_content.is_empty() {
            normalized.push(Message::new(MessageRole::User, result_content));
        }

        if has_provider_visible_content(&final_content) {
            normalized.push(Message {
                role: MessageRole::Assistant,
                content: final_content,
                cache_control: message.cache_control,
                is_meta: message.is_meta,
                skill_context: message.skill_context.clone(),
            });
        }
    }

    normalized
}

fn has_provider_visible_content(content: &[poem_protocol::ContentBlock]) -> bool {
    content.iter().any(|block| {
        !matches!(
            block,
            poem_protocol::ContentBlock::Text { text } if text.trim().is_empty()
        )
    })
}

pub(crate) fn gui_permission_callback(
    app_handle: AppHandle,
    runtime: Arc<poem_gui_core::GuiRuntime>,
    session_id: String,
    working_directory: String,
    // `None` means no timeout: wait until the user answers the permission dialog.
    permission_timeout_secs: Option<u64>,
    config_overrides: poem_config::ConfigOverrides,
) -> poem_gui_core::permission::PermissionDecisionCallback {
    Arc::new(
        move |tool_use_id, tool_name, input, permission_updates_json, worker_name| {
            let request_id = tool_use_id.to_string();
            let session_rules = runtime
                .permission_session_allow_rules
                .lock()
                .ok()
                .and_then(|rules| rules.get(&session_id).cloned())
                .unwrap_or_default();
            // 关键修复：在独立 OS 线程执行阻塞等待，避免阻塞 tokio runtime。
            // request_permission_blocking 内部用 std::thread::sleep 循环等待用户响应，
            // 如果在 tokio worker 线程同步调用，会阻塞整个 runtime，导致前端的
            // submit_permission Tauri 命令无法被调度，形成死锁。
            let app_handle = app_handle.clone();
            let session_id = session_id.clone();
            let tool_name = tool_name.to_string();
            let input = input.clone();
            let working_directory = working_directory.clone();
            let config_overrides = config_overrides.clone();
            let permission_updates_json = permission_updates_json.map(str::to_string);
            let worker_name = worker_name.map(str::to_string);
            let request_id_for_check = request_id.clone();
            // The configured value is honored as is (1 s to 24 h). When nothing is configured
            // the wait is unlimited, so a dialog the user has not reached yet is never turned
            // into a denial behind their back.
            let permission_timeout_secs = permission_timeout_secs.map(|secs| secs.clamp(1, 86_400));
            let decision = std::thread::spawn(move || {
                crate::commands::permission::request_permission_blocking(
                    &app_handle,
                    Some(session_id),
                    request_id,
                    tool_name,
                    input,
                    t_with_params("gui.toolRequestAccessProtectedResource", &[]),
                    permission_updates_json,
                    worker_name,
                    std::path::Path::new(&working_directory),
                    session_rules,
                    permission_timeout_secs,
                    config_overrides,
                )
            })
            .join()
            .unwrap_or_else(|_| Err("thread_panicked".to_string()));
            if decision.is_err()
                && let Some(tab_name) = runtime.ide_diff_tabs.lock().remove(&request_id_for_check)
            {
                let client = poem_cli::ide_diff_runtime::McpIdeDiffRpcClient::new(
                    runtime.ide_mcp_server_manager.clone(),
                    None,
                );
                if let Err(error) = client.close_tab(&tab_name) {
                    eprintln!(
                        "[gui-permission] failed to close cancelled IDE diff tab request_id={} tab={} error={}",
                        request_id_for_check, tab_name, error
                    );
                }
            }
            decision
                .map(|response| {
                    let mut resolution = poem_gui_core::permission::PermissionResolution::new(
                        poem_gui_core::permission::PermissionDecision::from_label(
                            &response.decision,
                        ),
                    );
                    if let Some(feedback) = response.feedback {
                        resolution = resolution.with_message(feedback);
                    }
                    resolution
                })
                .unwrap_or_else(|error| {
                    // 细分错误类型，给模型准确的反馈：
                    // - cancelled: 用户手动取消（关闭弹窗或 channel 关闭）
                    // - timed_out: 超过等待时间未响应
                    // - thread_panicked: 权限线程崩溃
                    let message = match error.as_str() {
                        "cancelled" => t_with_params("gui.userCancelledPermissionRequest", &[]),
                        "timed_out" => t_with_params(
                            "gui.permissionRequestTimedOut",
                            &[(
                                "seconds",
                                &permission_timeout_secs.unwrap_or_default().to_string(),
                            )],
                        ),
                        "thread_panicked" => {
                            t_with_params("gui.permissionRequestInternalError", &[])
                        }
                        other => t_with_params("gui.permissionRequestFailed", &[("error", other)]),
                    };
                    eprintln!(
                        "[gui-permission] callback returning Deny request_id={} reason={}",
                        request_id_for_check, message
                    );
                    poem_gui_core::permission::PermissionResolution::new(
                        poem_gui_core::permission::PermissionDecision::Deny,
                    )
                    .with_message(message)
                })
        },
    )
}

impl PersistedAssistantDraft {
    fn new(session_id: String, message_id: String) -> Self {
        Self {
            message_id,
            session_id,
            content: String::new(),
            thinking: String::new(),
            status: "streaming".to_string(),
            tool_uses: Vec::new(),
            process_items: Vec::new(),
            route_content_to_thinking: false,
            streamed_assistant_text: String::new(),
            assistant_text_spans: Vec::new(),
            persistence_error: None,
        }
    }

    fn append_assistant_delta(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.streamed_assistant_text.push_str(text);
        let start = if self.route_content_to_thinking {
            self.thinking.len()
        } else {
            self.content.len()
        };
        let process = self
            .route_content_to_thinking
            .then(|| self.process_text_position());
        self.append_assistant_text(text);
        let process = process.map(|(index, offset)| (index, offset, offset + text.len()));
        if let Some(last) = self.assistant_text_spans.last_mut()
            && last.in_thinking == self.route_content_to_thinking
            && last.end == start
            && match (last.process, process) {
                (None, None) => true,
                (Some((index, _, end)), Some((next_index, offset, _))) => {
                    index == next_index && end == offset
                }
                _ => false,
            }
        {
            last.end += text.len();
            if let Some((_, _, end)) = last.process.as_mut() {
                *end += text.len();
            }
        } else {
            self.assistant_text_spans.push(AssistantTextSpan {
                in_thinking: self.route_content_to_thinking,
                start,
                end: start + text.len(),
                process,
            });
        }
    }

    fn process_text_position(&self) -> (usize, usize) {
        match self.process_items.last() {
            Some(poem_gui_core::session::ProcessItemData::Text { text }) => {
                (self.process_items.len() - 1, text.len())
            }
            _ => (self.process_items.len(), 0),
        }
    }

    fn append_assistant_text(&mut self, text: &str) {
        if self.route_content_to_thinking {
            self.thinking.push_str(text);
            self.append_process_text(text);
        } else {
            self.content.push_str(text);
        }
        self.status = "streaming".to_string();
    }

    fn complete_assistant_message(&mut self, text: &str) {
        let streamed = std::mem::take(&mut self.streamed_assistant_text);
        let spans = std::mem::take(&mut self.assistant_text_spans);
        if let Some(missing) = text.strip_prefix(&streamed) {
            self.append_assistant_text(missing);
        } else {
            // Remove only this message's deltas, preserving native thinking,
            // diagnostics and tool entries that arrived between text chunks.
            for span in spans.into_iter().rev() {
                let target = if span.in_thinking {
                    &mut self.thinking
                } else {
                    &mut self.content
                };
                target.replace_range(span.start..span.end, "");
                if let Some((index, start, end)) = span.process
                    && let Some(poem_gui_core::session::ProcessItemData::Text { text }) =
                        self.process_items.get_mut(index)
                {
                    text.replace_range(start..end, "");
                }
            }
            self.append_assistant_text(text);
        }
    }

    fn finish_assistant_response(&mut self, text: &str, status: &str) {
        // The response contains the final assistant message. Its text can also
        // appear in the process stream; that must not erase the final answer.
        self.content = text.to_string();
        self.status = status.to_string();
        self.route_content_to_thinking = false;
        self.streamed_assistant_text.clear();
        self.assistant_text_spans.clear();
    }

    fn begin_tool_activity(&mut self) {
        self.route_content_to_thinking = true;
        self.move_content_to_thinking();
        self.status = "streaming".to_string();
    }

    fn move_content_to_thinking(&mut self) {
        if self.content.trim().is_empty() {
            self.content.clear();
            self.assistant_text_spans.retain(|span| span.in_thinking);
            return;
        }
        if !self.thinking.trim().is_empty() {
            self.thinking.push_str("\n\n");
            self.append_process_text("\n\n");
        }
        let content = std::mem::take(&mut self.content);
        let thinking_offset = self.thinking.len();
        let (process_index, process_offset) = self.process_text_position();
        for span in &mut self.assistant_text_spans {
            if !span.in_thinking {
                span.process = Some((
                    process_index,
                    process_offset + span.start,
                    process_offset + span.end,
                ));
                span.start += thinking_offset;
                span.end += thinking_offset;
                span.in_thinking = true;
            }
        }
        self.thinking.push_str(&content);
        self.append_process_text(&content);
    }

    fn to_message_data(&self) -> poem_gui_core::session::MessageData {
        poem_gui_core::session::MessageData {
            is_meta: false,
            skill_context: Vec::new(),
            id: self.message_id.clone(),
            role: "assistant".to_string(),
            content: self.content.clone(),
            content_blocks: self.protocol_content_blocks(),
            timestamp: chrono::Utc::now().timestamp_millis(),
            status: self.status.clone(),
            thinking: (!self.thinking.trim().is_empty()).then(|| self.thinking.clone()),
            process_items: self.process_items.clone(),
            tool_use: self.tool_uses.last().cloned(),
            tool_uses: self.tool_uses.clone(),
            source: None,
        }
    }

    fn protocol_content_blocks(&self) -> Vec<poem_protocol::ContentBlock> {
        let mut blocks = Vec::new();
        if !self.thinking.is_empty() {
            blocks.push(poem_protocol::ContentBlock::Thinking {
                thinking: self.thinking.clone(),
                state: None,
            });
        }
        if !self.content.is_empty() {
            blocks.push(poem_protocol::ContentBlock::Text {
                text: self.content.clone(),
            });
        }
        for tool in &self.tool_uses {
            let Some(tool_use_id) = tool
                .tool_use_id
                .as_deref()
                .and_then(|id| poem_protocol::ToolUseId::new(id.to_string()).ok())
            else {
                continue;
            };
            // 空名 ToolUse 会被协议层拒绝（tool name must not be empty），
            // 连同其结果一起跳过，避免产生孤立的 ToolResult。
            if tool.tool_name.trim().is_empty() {
                continue;
            }
            if let Some(input) = &tool.input {
                blocks.push(poem_protocol::ContentBlock::ToolUse {
                    id: tool_use_id.clone(),
                    name: tool.tool_name.clone(),
                    input_json: input.to_string(),
                });
            }
            if tool.status.as_deref() == Some("complete") || tool.status.as_deref() == Some("error")
            {
                blocks.push(poem_protocol::ContentBlock::ToolResult {
                    tool_use_id,
                    content: serde_json::to_string(&tool.result)
                        .unwrap_or_else(|_| tool.result.to_string()),
                    is_error: !tool.success,
                });
            }
        }
        if blocks.is_empty() {
            blocks.push(poem_protocol::ContentBlock::Text {
                text: String::new(),
            });
        }
        blocks
    }

    fn upsert_tool(&mut self, tool: poem_gui_core::session::ToolResultData) {
        let mut process_tool = tool.clone();
        if let Some(tool_use_id) = tool.tool_use_id.as_deref()
            && let Some(existing) = self
                .tool_uses
                .iter_mut()
                .find(|existing| existing.tool_use_id.as_deref() == Some(tool_use_id))
        {
            if !tool.progress.is_empty() {
                existing.progress.extend(tool.progress.clone());
            }
            if tool.status.is_some() {
                existing.status = tool.status.clone();
            }
            if tool.input.is_some() {
                existing.input = tool.input.clone();
            }
            if poem_gui_core::session::has_recorded_tool_name(&tool.tool_name) {
                existing.tool_name = tool.tool_name;
            }
            // Screenshot references arrive only with the final result; losing them here
            // would leave the persisted turn without its virtual-desktop frames.
            if !tool.images.is_empty() {
                existing.images = tool.images.clone();
            }
            existing.result = tool.result;
            existing.success = tool.success;
            existing.error = tool.error;
            process_tool = existing.clone();
            self.upsert_process_tool(process_tool);
            return;
        }
        self.tool_uses.push(tool);
        self.upsert_process_tool(process_tool);
    }

    fn tool_name_for_id(&self, tool_use_id: &str) -> Option<String> {
        self.tool_uses
            .iter()
            .find(|tool| tool.tool_use_id.as_deref() == Some(tool_use_id))
            .and_then(|tool| {
                let name = tool.tool_name.trim();
                if !poem_gui_core::session::has_recorded_tool_name(name) {
                    None
                } else {
                    Some(tool.tool_name.clone())
                }
            })
    }

    fn append_process_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(poem_gui_core::session::ProcessItemData::Text { text: existing }) =
            self.process_items.last_mut()
        {
            existing.push_str(text);
        } else {
            self.process_items
                .push(poem_gui_core::session::ProcessItemData::Text {
                    text: text.to_string(),
                });
        }
    }

    fn upsert_process_tool(&mut self, tool: poem_gui_core::session::ToolResultData) {
        let Some(tool_use_id) = tool.tool_use_id.as_deref() else {
            self.process_items
                .push(poem_gui_core::session::ProcessItemData::Tool { tool });
            return;
        };
        if let Some(item) = self.process_items.iter_mut().find(|item| {
            matches!(
                item,
                poem_gui_core::session::ProcessItemData::Tool { tool }
                    if tool.tool_use_id.as_deref() == Some(tool_use_id)
            )
        }) {
            *item = poem_gui_core::session::ProcessItemData::Tool { tool };
        } else {
            self.process_items
                .push(poem_gui_core::session::ProcessItemData::Tool { tool });
        }
    }
}

fn additional_tool_roots_for_query(global_root: &str, effective_root: &str) -> Vec<PathBuf> {
    let effective = PathBuf::from(effective_root);
    let mut roots = Vec::new();
    let global = global_root.trim();
    if !global.is_empty() {
        let global_path = PathBuf::from(global);
        if normalize_path_for_compare(&global_path) != normalize_path_for_compare(&effective) {
            roots.push(global_path);
        }
    }
    roots
}

fn normalize_path_for_compare(path: &std::path::Path) -> String {
    path.components()
        .fold(PathBuf::new(), |mut acc, component| {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    acc.pop();
                }
                other => acc.push(other.as_os_str()),
            }
            acc
        })
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

/// 把高频的 content/thinking delta 合并后再发给前端。
/// 每个 token 一次 JSON 序列化加 IPC 会压垮 WebView；这里最多每 `DELTA_EMIT_INTERVAL`
/// 发一次。遇到任何其它事件（工具调用、结果、完成等）都必须先 `flush`，保证事件顺序不变。
struct DeltaCoalescer {
    session_id: String,
    content: String,
    thinking: String,
    last_emit: std::time::Instant,
}

const DELTA_EMIT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);

impl DeltaCoalescer {
    fn new(session_id: String) -> Self {
        Self {
            session_id,
            content: String::new(),
            thinking: String::new(),
            last_emit: std::time::Instant::now(),
        }
    }

    fn push_content(&mut self, app: &tauri::AppHandle, text: &str) {
        // 切换类型前先发出另一种，保持 thinking/content 的相对顺序。
        if !self.thinking.is_empty() {
            self.flush(app);
        }
        self.content.push_str(text);
        self.flush_if_due(app);
    }

    fn push_thinking(&mut self, app: &tauri::AppHandle, text: &str) {
        if !self.content.is_empty() {
            self.flush(app);
        }
        self.thinking.push_str(text);
        self.flush_if_due(app);
    }

    fn is_empty(&self) -> bool {
        self.content.is_empty() && self.thinking.is_empty()
    }

    fn flush_if_due(&mut self, app: &tauri::AppHandle) {
        if self.last_emit.elapsed() >= DELTA_EMIT_INTERVAL {
            self.flush(app);
        }
    }

    fn flush(&mut self, app: &tauri::AppHandle) {
        use tauri::Emitter;
        if !self.content.is_empty() {
            let delta = std::mem::take(&mut self.content);
            let _ = app.emit(
                "query-event",
                serde_json::json!({"type": "content_delta", "sessionId": self.session_id, "delta": delta}),
            );
        }
        if !self.thinking.is_empty() {
            let thinking = std::mem::take(&mut self.thinking);
            let _ = app.emit(
                "query-event",
                serde_json::json!({"type": "thinking_delta", "sessionId": self.session_id, "thinking": thinking}),
            );
        }
        self.last_emit = std::time::Instant::now();
    }
}

fn persist_assistant_draft(
    handler: &Arc<poem_gui_core::session::SessionHandler>,
    draft: &Arc<StdMutex<PersistedAssistantDraft>>,
) {
    // 只在锁内拷贝快照；整会话的读取/比较/写盘可能耗时数十毫秒，
    // 不能在持有 draft 锁时执行，否则会阻塞后续流式事件对草稿的更新。
    let (session_id, message_id, message) = {
        let Ok(draft) = draft.lock() else {
            return;
        };
        (
            draft.session_id.clone(),
            draft.message_id.clone(),
            draft.to_message_data(),
        )
    };
    let result = handler.upsert_message_to_session(&session_id, message);
    if let Ok(mut draft) = draft.lock() {
        match result {
            Ok(()) => draft.persistence_error = None,
            Err(error) => {
                println!(
                    "[gui-query:persist] failed session_id={} message_id={} error={}",
                    session_id, message_id, error
                );
                draft.persistence_error = Some(error);
            }
        }
    }
}

fn assistant_draft_persistence_error(
    draft: &Arc<StdMutex<PersistedAssistantDraft>>,
) -> Option<String> {
    draft
        .lock()
        .ok()
        .and_then(|draft| draft.persistence_error.clone())
}

fn tool_name_for_event(
    tool_use_id: &str,
    tool_names_by_id: &Arc<StdMutex<BTreeMap<String, String>>>,
    draft: &Arc<StdMutex<PersistedAssistantDraft>>,
) -> String {
    if let Ok(names) = tool_names_by_id.lock()
        && let Some(name) = names.get(tool_use_id)
        && !name.trim().is_empty()
    {
        return name.clone();
    }
    if let Ok(draft) = draft.lock()
        && let Some(name) = draft.tool_name_for_id(tool_use_id)
    {
        return name;
    }
    "unknown".to_string()
}

fn tool_name_for_event_with_payload(
    tool_use_id: &str,
    payload: &str,
    tool_names_by_id: &Arc<StdMutex<BTreeMap<String, String>>>,
    draft: &Arc<StdMutex<PersistedAssistantDraft>>,
) -> String {
    let name = tool_name_for_event(tool_use_id, tool_names_by_id, draft);
    if name != "unknown" && name != "tool_result" {
        return name;
    }
    infer_structured_tool_name(payload).unwrap_or(name)
}

fn infer_structured_tool_name(payload: &str) -> Option<String> {
    fn parse_value(payload: &str) -> Option<serde_json::Value> {
        let mut trimmed = payload.trim();
        if let Some(stripped) = trimmed.strip_prefix("```") {
            trimmed = stripped
                .strip_prefix("json")
                .or_else(|| stripped.strip_prefix("JSON"))
                .unwrap_or(stripped)
                .trim();
            trimmed = trimmed.strip_suffix("```").unwrap_or(trimmed).trim();
        }
        trimmed = trimmed
            .strip_prefix("JSON")
            .or_else(|| trimmed.strip_prefix("json"))
            .unwrap_or(trimmed)
            .trim();
        if let Ok(value) = serde_json::from_str(trimmed) {
            return Some(value);
        }
        let start = trimmed.find('{')?;
        let end = trimmed.rfind('}')?;
        if end <= start {
            return None;
        }
        serde_json::from_str(&trimmed[start..=end]).ok()
    }

    let value = parse_value(payload)?;
    if let Some(name) = poem_gui_core::session::infer_tool_name_from_value(&value) {
        return Some(name);
    }
    let object = value.as_object()?;
    let nested_object = [
        "result",
        "output",
        "data",
        "content",
        "tool_result",
        "toolResult",
    ]
    .iter()
    .filter_map(|key| object.get(*key))
    .find_map(|nested| {
        nested
            .as_str()
            .and_then(parse_value)
            .or_else(|| Some(nested.clone()))
    })
    .and_then(|nested| nested.as_object().cloned());
    let object = nested_object.as_ref().unwrap_or(object);
    if object
        .get("agentId")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|id| !id.trim().is_empty())
        && object.get("status").is_some()
    {
        return Some("Agent".to_string());
    }
    if object.contains_key("retrieval_status") && object.contains_key("task") {
        return Some("TaskOutput".to_string());
    }
    if ["newTodos", "todos", "oldTodos"]
        .iter()
        .any(|key| object.get(*key).is_some_and(serde_json::Value::is_array))
    {
        return Some("TodoWrite".to_string());
    }
    if ["command", "cmd", "shell_command", "script"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
        .and_then(infer_shell_name_from_command)
        .is_some()
    {
        return ["command", "cmd", "shell_command", "script"]
            .iter()
            .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
            .and_then(infer_shell_name_from_command);
    }
    if ["stdout", "stderr", "exitCode", "durationMs"]
        .iter()
        .any(|key| object.contains_key(*key))
    {
        // Shell protocol output is platform-neutral; preserve that fact in the UI.
        return Some("Shell".to_string());
    }
    if object.contains_key("pattern") && object.contains_key("path") {
        return Some("Grep".to_string());
    }
    if object.contains_key("matches") || object.contains_key("files") {
        return Some("Glob".to_string());
    }
    None
}

fn infer_shell_name_from_command(command: &str) -> Option<String> {
    let lower = command.trim().to_ascii_lowercase();
    if lower.contains("powershell")
        || lower.contains("pwsh")
        || lower.contains("get-childitem")
        || lower.contains("get-content")
    {
        Some("PowerShell".to_string())
    } else if lower.contains("cmd.exe") || lower.contains("cmd /") || lower.contains(".bat") {
        Some("cmd".to_string())
    } else if lower.contains("bash") || lower.contains("sh -c") || lower.contains(" set -e") {
        Some("Bash".to_string())
    } else {
        Some("Shell".to_string())
    }
}

pub(crate) fn sync_runtime_working_directory(
    state: &GuiState,
    working_directory: impl Into<String>,
) {
    let working_directory = working_directory.into();
    if working_directory.trim().is_empty() {
        return;
    }
    state
        .runtime
        .set_working_directory(PathBuf::from(&working_directory));
    state
        .agent_bridge
        .set_working_directory(working_directory.clone());
    println!("[gui-runtime] effective working_directory={working_directory}");
}

/// Phase 修复: 选择工作目录（使用 tauri-plugin-dialog）
#[tauri::command]
pub async fn select_working_directory(app: AppHandle) -> Result<Option<String>, GuiError> {
    use tauri_plugin_dialog::DialogExt;

    let file_path = app
        .dialog()
        .file()
        .set_title(&t_with_params("gui.selectWorkingDirectory", &[]))
        .blocking_pick_folder();

    match file_path {
        Some(path) => {
            let path_str = path.to_string();
            // 清理路径（移除 "file://" 前缀等）
            let clean_path = path_str.replace("file://", "").replace("file:", "");
            Ok(Some(poem_gui_core::session::clean_windows_verbatim_path(
                &clean_path,
            )))
        }
        None => Ok(None),
    }
}

/// Build only explicit API request fields; application defaults are never an overlay.
pub(crate) fn query_config_overrides(
    app_config: &crate::commands::config::AppConfig,
    context_window: Option<u32>,
) -> Result<poem_config::ConfigOverrides, String> {
    let config_overrides = poem_config::ConfigOverrides {
        api_key: Some(app_config.api_key.clone()),
        base_url: Some(app_config.base_url.clone()),
        provider: Some(app_config.provider.clone()),
        model: Some(app_config.model.clone()),
        temperature: app_config.temperature,
        top_p: app_config.top_p,
        flag_settings: Some(poem_config::loader::project_from_settings_overlay(&serde_json::json!({
            "api": {
                "max_tokens": app_config.max_tokens, "context_window": context_window,
                "temperature": app_config.temperature, "top_p": app_config.top_p,
                "timeout_ms": app_config.timeout_ms, "retry_count": app_config.retry_count,
                "retry_interval_ms": app_config.retry_interval_ms, "proxy_url": app_config.proxy_url,
                "input_price_per_million": app_config.input_price_per_million,
                "output_price_per_million": app_config.output_price_per_million
            }
        })).map_err(|error| error.to_string())?),
        ..poem_config::ConfigOverrides::default()
    };
    Ok(config_overrides)
}

/// 初始化 GUI
#[tauri::command]
pub async fn init_gui(
    working_directory: Option<String>,
    state: State<'_, GuiState>,
) -> Result<(), GuiError> {
    eprintln!("[gui-command] init_gui:start");
    state.runtime.init();
    let app_config = if let Some(path) = working_directory.filter(|value| !value.trim().is_empty())
    {
        let path = poem_gui_core::session::normalize_working_directory(Some(path))?
            .ok_or_else(|| "working directory is empty".to_string())?;
        crate::commands::config::config_for_workspace(std::path::Path::new(&path))
    } else {
        crate::commands::config::try_load_config_internal()
    }
    .map_err(|error| GuiError::coded("gui.config.loadFailed", "gui.config.loadFailed", error))?;
    crate::commands::config::sync_runtime_config_from_app_config(&app_config, &state);
    // 前端等 init_gui 返回才继续加载配置和会话列表，所以这里只做它们真正依赖的事：
    // 设置运行时工作目录。构造 CLI 上下文要加载并校验配置、必要时做插件事务恢复，
    // 而 IDE 自动连接本来就是后台搜索——两者都放到后台线程，不再挡住首屏数据。
    let manager = state.runtime.ide_mcp_server_manager.clone();
    let background_config = app_config.clone();
    sync_runtime_working_directory(&state, app_config.working_directory);
    let _ = std::thread::Builder::new()
        .name("gui-ide-runtime-search".to_string())
        .spawn(move || {
            match crate::commands::config::cli_context_for_app_config(&background_config) {
                Ok(mut ide_context) => {
                    ide_context.mcp_server_manager = Some(manager);
                    let _ = poem_cli::ide_runtime::start_background_ide_runtime_search(
                        &mut ide_context,
                    );
                }
                // 之前这里的失败会让 init_gui 整体报错；现在它只影响 IDE 自动连接，记日志即可。
                Err(error) => {
                    eprintln!("[gui-runtime] CLI context unavailable for IDE search: {error}")
                }
            }
        });
    eprintln!("[gui-command] init_gui:done");
    Ok(())
}

/// 处理查询（流式）
#[tauri::command]
pub async fn process_query(
    prompt: String,
    plugin_command_binding: Option<poem_cli::plugin_command_binding::PluginCommandBinding>,
    session_id: Option<String>,
    user_message_id: Option<String>,
    assistant_message_id: Option<String>,
    api_profile_id: Option<String>,
    api_model: Option<String>,
    state: State<'_, GuiState>,
    app_handle: AppHandle,
) -> Result<String, GuiError> {
    process_query_internal(
        prompt,
        plugin_command_binding,
        session_id,
        user_message_id,
        assistant_message_id,
        api_profile_id,
        api_model,
        false,
        None,
        poem_gui_core::query::QueryOrigin::Human,
        None,
        state,
        app_handle,
    )
    .await
}

/// 恢复上次窗口关闭或进程退出时未完成的查询。
///
/// 该命令不会重复插入用户消息；它会使用指定会话中最后一条用户消息重新发起请求，
/// 并把旧的 pending/streaming assistant 消息标记为 interrupted。
#[tauri::command]
pub async fn resume_interrupted_query(
    session_id: String,
    prompt: String,
    assistant_message_id: Option<String>,
    state: State<'_, GuiState>,
    app_handle: AppHandle,
) -> Result<String, GuiError> {
    process_query_internal(
        prompt,
        None,
        Some(session_id),
        None,
        assistant_message_id,
        None,
        None,
        true,
        None,
        poem_gui_core::query::QueryOrigin::Human,
        None,
        state,
        app_handle,
    )
    .await
}

/// 手机中继接入点:让手机来的消息走和 GUI 完全相同的发送流程(写会话、发事件、显示报错),
/// 同时把事件旁路给手机、用手机审批权限、可覆盖供应商/模型。
#[derive(Clone, Default)]
pub struct MobileHooks {
    pub tap: Option<Arc<dyn Fn(&poem_protocol::QueryEvent) + Send + Sync>>,
    pub permission: Option<poem_gui_core::permission::PermissionDecisionCallback>,
    pub overrides: Option<poem_config::ConfigOverrides>,
    /// 手机没指定供应商时,用电脑当前激活的那个(与界面发送一致,Key 由它带出)。
    pub profile_id: Option<String>,
    pub model: Option<String>,
}

/// 手机消息入口:等价于 GUI 里在 `session_id` 发一条消息。
pub async fn process_query_for_mobile(
    prompt: String,
    session_id: String,
    hooks: MobileHooks,
    state: State<'_, GuiState>,
    app_handle: AppHandle,
) -> Result<String, GuiError> {
    let (profile_id, model) = (hooks.profile_id.clone(), hooks.model.clone());
    process_query_internal(
        prompt,
        None,
        Some(session_id),
        None,
        None,
        profile_id,
        model,
        false,
        Some(hooks),
        poem_gui_core::query::QueryOrigin::Human,
        None,
        state,
        app_handle,
    )
    .await
}

pub(crate) async fn process_query_internal(
    prompt: String,
    plugin_command_binding: Option<poem_cli::plugin_command_binding::PluginCommandBinding>,
    target_session_id: Option<String>,
    provided_user_message_id: Option<String>,
    provided_assistant_message_id: Option<String>,
    api_profile_id: Option<String>,
    api_model: Option<String>,
    skip_user_message_persist: bool,
    mobile: Option<MobileHooks>,
    origin: poem_gui_core::query::QueryOrigin,
    reserved_query: Option<(poem_gui_core::runtime::QueryLease, QueryRuntimeGuard)>,
    state: State<'_, GuiState>,
    app_handle: AppHandle,
) -> Result<String, GuiError> {
    let request_started_at = std::time::Instant::now();
    let prompt_chars = prompt.chars().count();
    println!(
        "[gui-query] process_query invoked prompt_chars={} target_session_id={:?} skip_user_message_persist={} provided_user_message_id={} provided_assistant_message_id={}",
        prompt_chars,
        target_session_id,
        skip_user_message_persist,
        provided_user_message_id.is_some(),
        provided_assistant_message_id.is_some()
    );

    // 原子地保留查询槽。这关闭了键盘、斜杠命令和恢复入口点之间的
    // 检查然后设置竞态条件。
    let (query_lease, _query_runtime_guard) = if let Some(reserved) = reserved_query {
        reserved
    } else {
        let lease = state.runtime.try_start_query().ok_or_else(|| {
            println!("[gui-query] rejected: already querying");
            GuiError::coded(
                "gui.query.alreadyRunning",
                "gui.query.alreadyRunning",
                "a query is already running",
            )
            .retryable(true)
        })?;
        let guard = QueryRuntimeGuard::new(state.runtime.clone(), lease.id);
        (lease, guard)
    };
    let cancellation_token = query_lease.token.clone();
    let query_session_id = if let Some(session_id) = target_session_id.clone() {
        let session = if origin == poem_gui_core::query::QueryOrigin::Human {
            state.runtime.session_handler.switch_session(&session_id)
        } else {
            state.runtime.session_handler.get_session(&session_id)
        };
        if session.is_none() {
            return Err(GuiError::coded(
                "gui.session.notFound",
                "gui.session.notFound",
                format!("session does not exist: {session_id}"),
            )
            .param("sessionId", &session_id));
        }
        session_id
    } else {
        state
            .runtime
            .session_handler
            .get_current_session()
            .map(Ok)
            .unwrap_or_else(|| {
                println!("[gui-query] no current session; creating canonical session");
                let base = crate::commands::config::read_default_work_directory()?;
                let revision = state.runtime.session_handler.reserve_selection_revision();
                state.runtime.session_handler.create_session_with_work_root(
                    Some(t_with_params("gui.newConversation", &[])),
                    None,
                    revision,
                    Some(&base),
                )
            })?
            .id
    };
    println!("[gui-query] session resolved session_id={query_session_id}");
    // 重启后内存里没有记录：先从会话元数据恢复，再叠加本次请求的显式选择。
    let (stored_profile, stored_model) = state
        .runtime
        .session_handler
        .session_api_selection(&query_session_id);
    seed_session_api_selection(&query_session_id, stored_profile, stored_model);
    let explicit = api_profile_id.is_some() || api_model.is_some();
    let (api_profile_id, api_model) =
        resolve_session_api_selection(&query_session_id, api_profile_id, api_model);
    let (api_profile_id, api_model) =
        validate_session_api_selection(api_profile_id, api_model, explicit);
    if let Err(error) = state.runtime.session_handler.set_session_api_selection(
        &query_session_id,
        api_profile_id.as_deref(),
        api_model.as_deref(),
    ) {
        eprintln!("[gui-query] could not persist session api selection: {error}");
    }
    if skip_user_message_persist {
        let interrupted_ids = state
            .runtime
            .session_handler
            .get_messages_for_session(&query_session_id)
            .into_iter()
            .filter(|message| {
                message.role == "assistant"
                    && matches!(message.status.as_str(), "pending" | "streaming")
                    && provided_assistant_message_id.as_deref() != Some(message.id.as_str())
            })
            .map(|message| message.id)
            .collect::<Vec<_>>();
        for message_id in interrupted_ids {
            state
                .runtime
                .session_handler
                .update_message_status_in_session(&query_session_id, &message_id, "interrupted")
                .ok();
        }
        println!("[gui-query] marked interrupted assistant drafts for resume");
    }

    // 提示文本原样传递给共享的 TUI/CLI 核心。GUI 提示
    // 模板仅是 UI 草稿数据，不得成为隐藏的运行时预处理器。
    let prompt_to_send = prompt.clone();
    println!(
        "[gui-query] prepared prompt query_id_pending=true prompt_to_send_chars={}",
        prompt_to_send.chars().count()
    );

    // Phase 5: 注册 Agent 工作状态
    let query_id = format!("query-{}", chrono::Utc::now().timestamp_millis());
    println!("[gui-query] query_id={query_id} register agent status");
    let _ = state
        .agent_bridge
        .register_main_query(
            query_id.clone(),
            prompt_to_send.clone(),
            Some(query_session_id.clone()),
        )
        .await;

    let snapshot_config =
        crate::commands::config::try_effective_config_for_session(Some(&query_session_id), &state)?;
    let shared_model_history = poem_cli::context_state::load_shared_model_history(
        std::path::Path::new(&snapshot_config.working_directory),
        &query_session_id,
    )
    .map_err(|error| GuiError::coded("gui.context.sharedSnapshot", "gui.queryFailed", error))?;

    // 添加用户消息到会话
    let user_message_id =
        provided_user_message_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let assistant_message_id =
        provided_assistant_message_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    state
        .runtime
        .set_active_query_context(query_session_id.clone(), assistant_message_id.clone());
    let _user_msg = crate::commands::message::Message {
        id: user_message_id.clone(),
        role: "user".to_string(),
        content: prompt.clone(), // 保存原始输入到会话
        timestamp: chrono::Utc::now().timestamp_millis(),
        status: "complete".to_string(),
        thinking: None,
        process_items: Vec::new(),
        tool_use: None,
        tool_uses: Vec::new(),
        source: None,
    };

    // 保存用户消息
    let msg_data = poem_gui_core::session::MessageData {
        is_meta: origin != poem_gui_core::query::QueryOrigin::Human,
        skill_context: Vec::new(),
        id: user_message_id.clone(),
        role: "user".to_string(),
        content: prompt.clone(), // 保存原始输入到会话
        content_blocks: vec![poem_protocol::ContentBlock::Text {
            text: prompt.clone(),
        }],
        timestamp: chrono::Utc::now().timestamp_millis(),
        status: "complete".to_string(),
        thinking: None,
        process_items: Vec::new(),
        tool_use: None,
        tool_uses: Vec::new(),
        source: None,
    };
    // GUI writes the user message and assistant placeholder in one batch, so
    // the generic one-message title inference cannot see this as the first
    // message. Derive and persist the title explicitly before the batch is
    // committed, keeping the sidebar and on-disk metadata consistent.
    if !skip_user_message_persist
        && origin == poem_gui_core::query::QueryOrigin::Human
        && state
            .runtime
            .session_handler
            .get_session(&query_session_id)
            .map(|session| is_default_session_title(&session.title))
            .unwrap_or(false)
        && !prompt.trim().is_empty()
    {
        let title = title_from_first_prompt(&prompt);
        if !title.is_empty() {
            if let Err(error) = state
                .runtime
                .session_handler
                .update_title(&query_session_id, title)
            {
                eprintln!(
                    "[gui-query] failed to persist derived session title session_id={} error={}",
                    query_session_id, error
                );
            }
        }
    }
    let assistant_draft = Arc::new(StdMutex::new(PersistedAssistantDraft::new(
        query_session_id.clone(),
        assistant_message_id.clone(),
    )));
    let active_draft_key = format!("{query_session_id}:{assistant_message_id}");
    if let Ok(mut drafts) = active_assistant_drafts().lock() {
        drafts.insert(active_draft_key.clone(), assistant_draft.clone());
    }
    let _active_draft_guard = ActiveDraftGuard {
        key: active_draft_key,
    };
    // Declared after `_active_draft_guard`, so it drops first and settles the
    // draft while it is still registered for shutdown flushes.
    let _draft_settle_guard = DraftSettleGuard {
        draft: assistant_draft.clone(),
        session_handler: state.runtime.session_handler.clone(),
        app_handle: app_handle.clone(),
        session_id: query_session_id.clone(),
    };
    let assistant_message = assistant_draft
        .lock()
        .map_err(|_| {
            GuiError::coded(
                "gui.query.draftLockFailed",
                "gui.query.draftLockFailed",
                "assistant draft lock poisoned",
            )
        })?
        .to_message_data();
    let initial_messages = if skip_user_message_persist {
        println!("[gui-query] skip user message persist for resumed session_id={query_session_id}");
        vec![assistant_message]
    } else {
        vec![msg_data, assistant_message]
    };
    state
        .runtime
        .session_handler
        .upsert_messages_to_session(&query_session_id, initial_messages)?;
    println!(
        "[gui-query:persist] initial turn committed session_id={} user_persisted={} assistant_message_id={}",
        query_session_id, !skip_user_message_persist, assistant_message_id
    );

    // 发送开始事件
    emit_query_event(
        &app_handle,
        "started",
        serde_json::json!({
            "sessionId": query_session_id,
            "userMessageId": user_message_id,
            "assistantMessageId": assistant_message_id
        }),
    )?;
    println!("[gui-query] emitted event type=started session_id={query_session_id}");

    // "Take over" chat mode: a plugin the user chose may answer this message instead of the model.
    // Only ordinary human messages are offered; a plugin that declines, is slow or fails leaves the
    // reply to the built-in model.
    if origin == poem_gui_core::query::QueryOrigin::Human
        && !skip_user_message_persist
        && mobile.is_none()
    {
        let (owned, session, user_id, assistant_id, text) = (
            GuiState {
                cron: state.cron.clone(),
                runtime: state.runtime.clone(),
                app_handle: state.app_handle.clone(),
                agent_bridge: state.agent_bridge.clone(),
            },
            query_session_id.clone(),
            user_message_id.clone(),
            assistant_message_id.clone(),
            prompt.clone(),
        );
        let cancel = cancellation_token.clone();
        let decision = tokio::task::spawn_blocking(move || {
            crate::commands::plugin_chat_takeover::ask(
                &owned,
                &session,
                &user_id,
                &assistant_id,
                &text,
                &cancel,
            )
        })
        .await
        .unwrap_or(crate::commands::plugin_chat_takeover::Decision::Declined);
        if let crate::commands::plugin_chat_takeover::Decision::Claimed { plugin_id } = decision {
            println!(
                "[gui-query] plugin {plugin_id} claimed this reply session_id={query_session_id}"
            );
            // The built-in model stays stopped, but this turn stays open until the plugin writes its
            // first character; if it never does the user decides (keep waiting / built-in model).
            let _claim = crate::commands::plugin_chat_takeover::ClaimGuard::new(
                &query_session_id,
                &plugin_id,
            );
            let (owned, session, user_id, owner, cancel) = (
                GuiState {
                    cron: state.cron.clone(),
                    runtime: state.runtime.clone(),
                    app_handle: state.app_handle.clone(),
                    agent_bridge: state.agent_bridge.clone(),
                },
                query_session_id.clone(),
                user_message_id.clone(),
                plugin_id.clone(),
                cancellation_token.clone(),
            );
            let outcome = tokio::task::spawn_blocking(move || {
                crate::commands::plugin_chat_takeover::supervise_reply(
                    &owned, &owner, &session, &user_id, &cancel,
                )
            })
            .await
            .unwrap_or(crate::commands::plugin_chat_takeover::ReplyOutcome::Started);
            if outcome != crate::commands::plugin_chat_takeover::ReplyOutcome::RollBack {
                // The plugin is answering (or the user stopped the turn): drop the empty model
                // placeholder and close this turn. The plugin's text is already in the chat.
                if let Ok(mut draft) = assistant_draft.lock() {
                    draft.status = "cancelled".to_string();
                }
                if let Err(error) = state
                    .runtime
                    .session_handler
                    .remove_message_in_session(&query_session_id, &assistant_message_id)
                {
                    eprintln!("[gui-query] could not drop the placeholder after takeover: {error}");
                }
                state.runtime.end_query_if(query_lease.id);
                state
                    .agent_bridge
                    .finish_agent(&query_id, true, None, None)
                    .await;
                let _ = emit_query_event(
                    &app_handle,
                    "finished",
                    serde_json::json!({ "sessionId": query_session_id }),
                );
                let _ = app_handle.emit(
                    "session-messages-changed",
                    serde_json::json!({ "sessionId": query_session_id }),
                );
                return Ok(String::new());
            }
            // Rolled back: fall through and let the built-in model answer this message as usual.
            println!(
                "[gui-query] user rolled back the plugin reply; built-in model answers session_id={query_session_id}"
            );
        }
    }

    // 获取历史消息。当前 turn 的用户输入已经作为 `prompt` 传给 shared core，
    // core 会在构造模型请求时追加它；这里必须排除刚预写的 GUI 消息，避免模型看到两份。
    let messages = state
        .runtime
        .session_handler
        .get_messages_for_session(&query_session_id);
    println!(
        "[gui-query] loaded history session_id={} messages={}",
        query_session_id,
        messages.len()
    );
    let mut history = core_history_from_messages(messages.clone(), &user_message_id);

    // 从统一配置加载完整 AppConfig（含 security），覆盖运行时 config。
    // Memory、Skill、workspace system context 由 poem-cli::runtime 统一合成，GUI 不再单独注入。
    let mut app_config = snapshot_config.clone();
    let request_profile = api_profile_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .map(|profile_id| {
            crate::commands::config::api_profile_by_id(profile_id).map_err(|error| {
                GuiError::coded("gui.apiProfile.notFound", "gui.apiProfile.notFound", error)
            })
        })
        .transpose()?;
    if let Some(profile) = request_profile.as_ref() {
        crate::commands::config::apply_api_profile_for_request(&mut app_config, profile);
    }
    let mut switched_context_window: Option<u32> = None;
    if let Some(model) = api_model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
    {
        let model_changed = app_config.model != model;
        app_config.model = model.to_string();
        if let Some(profile) = request_profile.as_ref() {
            crate::commands::config::apply_api_model_settings(&mut app_config, profile, model);
        }
        let per_model = request_profile
            .as_ref()
            .and_then(|profile| profile.model_settings.get(model));
        let limits = poem_gui_core::resolve_switched_model_limits(
            model,
            per_model
                .as_ref()
                .and_then(|settings| settings.context_window)
                .map(|value| value as usize),
            request_profile
                .as_ref()
                .map(|_| app_config.max_tokens)
                .or_else(|| (!model_changed).then_some(app_config.max_tokens)),
        );
        app_config.max_tokens = limits.max_output_tokens;
        switched_context_window = u32::try_from(limits.context_window).ok();
    }
    println!(
        "[gui-query] config loaded provider={} base_url={} model={} api_key_present={} timeout_ms={:?} retry_count={:?} retry_interval_ms={:?}",
        app_config.provider,
        app_config.base_url,
        app_config.model,
        !app_config.api_key.trim().is_empty(),
        app_config.timeout_ms,
        app_config.retry_count,
        app_config.retry_interval_ms
    );
    let session_working_directory = state
        .runtime
        .session_handler
        .get_session(&query_session_id)
        .and_then(|session| session.working_directory)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let effective_working_directory = session_working_directory
        .clone()
        .unwrap_or_else(|| app_config.working_directory.clone());
    let checkpoint_path = poem_gui_core::model_context::checkpoint_path(
        std::path::Path::new(&effective_working_directory),
        &query_session_id,
    );
    if let Some(checkpoint) = poem_gui_core::model_context::load_checkpoint(&checkpoint_path)
        .map_err(|error| GuiError::coded("gui.context.checkpoint", "gui.queryFailed", error))?
    {
        if let Some(restored) = checkpoint.restore_history(&messages, &user_message_id) {
            // 检查点可能在工具调用中途被保存（超时/取消/崩溃），必须和 GUI 历史一样修复。
            history = normalize_gui_tool_history(restored);
        }
    }
    println!(
        "[gui-query] effective working directory session_id={} session_override={} path={}",
        query_session_id,
        session_working_directory.is_some(),
        effective_working_directory
    );

    if let Some(shared_history) = shared_model_history {
        // 共享上下文快照同样可能留有没有结果的 ToolUse（查询在工具执行中被 abort）。
        // 不修复的话，之后每次发送都会被协议校验拒绝，会话从此无法继续。
        history = normalize_gui_tool_history(shared_history);
    }
    println!("[gui-query] contextual prompt is delegated to shared TUI/CLI runtime");

    // 创建查询请求。Prompt 保持用户原文，由共享 TUI/CLI runtime 处理上下文。
    let request = poem_gui_core::query::QueryRequest {
        origin,
        prompt: prompt_to_send.clone(),
        user_content: Vec::new(),
        session_id: Some(query_session_id.clone()),
        history,
    };
    println!(
        "[gui-query] shared runtime config will be loaded for working_directory={}",
        effective_working_directory
    );
    let context_window = match switched_context_window {
        Some(value) => Some(value),
        None => crate::commands::config::context_window_for_request(
            &app_config,
            api_profile_id.as_deref(),
        )?,
    };
    let config_overrides = match mobile.as_ref().and_then(|m| m.overrides.clone()) {
        Some(o) => o,
        None => query_config_overrides(&app_config, context_window)?,
    };
    let permission_callback = match mobile.as_ref().and_then(|m| m.permission.clone()) {
        Some(cb) => cb,
        None => gui_permission_callback(
            app_handle.clone(),
            state.runtime.clone(),
            query_session_id.clone(),
            effective_working_directory.clone(),
            app_config.permission_response_timeout_secs,
            config_overrides.clone(),
        ),
    };
    // 手机发起的对话自带旁路;电脑 GUI 自己发起的,也把事件同步给已连上的手机(流式显示)。
    // 函数退出时(成功、报错、取消、超时)统一结束手机上的这一轮,避免一直转圈。
    struct MobileTurnEnd(bool);
    impl Drop for MobileTurnEnd {
        fn drop(&mut self) {
            if self.0 {
                crate::mobile_relay::gui_turn_end();
            }
        }
    }
    let _mobile_turn_end = MobileTurnEnd(mobile.is_none());
    let mobile_tap: Option<Arc<dyn Fn(&poem_protocol::QueryEvent) + Send + Sync>> =
        match mobile.as_ref().and_then(|m| m.tap.clone()) {
            Some(t) => Some(t),
            None => crate::mobile_relay::gui_tap(&query_session_id),
        };
    println!("[gui-query] MCP provider lifecycle delegated to shared TUI/CLI runtime");
    let additional_tool_roots = additional_tool_roots_for_query(
        &app_config.working_directory,
        &effective_working_directory,
    );
    let subagent_bridge = state.agent_bridge.clone();
    let subagent_app = app_handle.clone();
    let subagent_parent = query_session_id.clone();
    let subagent_generation = poem_session::root_registry::generation(&query_session_id)?;
    state.runtime.session_handler.record_runtime_event(
        &query_session_id,
        "query_context_budget",
        serde_json::json!({
            "model": app_config.model, "max_output_tokens": app_config.max_tokens,
            "context_window_override": context_window,
        }),
    )?;
    let processor =
        poem_gui_core::query::QueryProcessor::with_workspace_permission_callback_cancellation_and_additional_roots(
            state.runtime.clone(),
            PathBuf::from(&effective_working_directory),
            permission_callback,
            cancellation_token.clone(),
            additional_tool_roots,
        )
        .with_config_overrides(config_overrides)
        .with_ask_user_question_runtime(std::sync::Arc::new(
            crate::commands::ask_user_question::GuiAskUserQuestionRuntime::new(
                app_handle.clone(),
                query_session_id.clone(),
            ),
        ))
        .with_mcp_elicitation_runtime(poem_mcp::SharedMcpElicitationRuntime::new(
            crate::commands::ask_user_question::GuiMcpElicitationResponder::new(
                app_handle.clone(),
                query_session_id.clone(),
            ),
            poem_mcp::NoopElicitationHookRuntime,
        ))
        .with_agent_event_callback(std::sync::Arc::new(move |agent_id, event| {
            subagent_bridge.publish_query_event(&subagent_app, &subagent_parent, &subagent_generation, agent_id, event);
        }))
        .with_plugin_command_binding(plugin_command_binding);

    // 执行查询（带流式事件）
    let _ = emit_query_event(
        &app_handle,
        "query_status",
        serde_json::json!({
            "sessionId": query_session_id,
            "message": t_with_params("gui.querySentWaitingForResponse", &[]),
            "messageKey": "gui.query.statusWaitingResponse"
        }),
    );
    println!("[gui-query] emitted event type=query_status session_id={query_session_id}");
    let app_handle_clone = app_handle.clone();
    let query_id_clone = query_id.clone();
    let event_session_id = query_session_id.clone();
    let agent_bridge_for_events = state.agent_bridge.clone();
    let session_handler_for_events = state.runtime.session_handler.clone();
    let assistant_draft_for_events = assistant_draft.clone();
    let tool_names_by_id: Arc<StdMutex<BTreeMap<String, String>>> =
        Arc::new(StdMutex::new(BTreeMap::new()));
    let tool_names_by_id_for_events = tool_names_by_id.clone();
    let tool_inputs_by_id: Arc<StdMutex<BTreeMap<String, String>>> =
        Arc::new(StdMutex::new(BTreeMap::new()));
    let tool_inputs_by_id_for_events = tool_inputs_by_id.clone();
    let usage_input_tokens: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    let usage_output_tokens: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    let usage_input_tokens_clone = usage_input_tokens.clone();
    let usage_output_tokens_clone = usage_output_tokens.clone();
    // 为每个流式传输的 token 写入整个转录本和元数据会将
    // 快速 provider 流转变为同步磁盘 I/O。保持内存草稿
    // 最新，但以有界节奏检查点；最终响应路径始终执行最后的持久写入。
    let mut last_stream_persist_at = std::time::Instant::now();
    const STREAM_PERSIST_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1500);
    // Do not leave the GUI in an unbounded "waiting for first event" state.
    // Provider/MCP startup failures must become a visible query error so the
    // user can retry or inspect the real cause.  Keep this separate from the
    // provider's own request timeout: it bounds the whole GUI turn, including
    // agent discovery and MCP initialization.
    let gui_query_timeout = std::time::Duration::from_secs(
        std::env::var("POEMAI_GUI_QUERY_TIMEOUT_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
            .unwrap_or(180),
    );
    println!(
        "[gui-query] spawning blocking model task query_id={} gui_timeout_seconds={}",
        query_id,
        gui_query_timeout.as_secs()
    );
    // 在 tokio 运行时上直接执行异步查询，避免在 spawn_blocking 线程内
    // 用 futures::executor::block_on 驱动 tokio 原语（会 panic/死锁）。
    let delta_coalescer = Arc::new(StdMutex::new(DeltaCoalescer::new(event_session_id.clone())));
    let delta_coalescer_for_tail = delta_coalescer.clone();
    let app_handle_for_tail = app_handle_clone.clone();
    // 流中途停顿时，缓冲里不足一个间隔的尾部文字也要及时发出，不能等下一个事件。
    let delta_ticker = {
        let coalescer = delta_coalescer.clone();
        let app = app_handle_clone.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(DELTA_EMIT_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                if let Ok(mut pending) = coalescer.lock() {
                    if !pending.is_empty() {
                        pending.flush(&app);
                    }
                }
            }
        })
    };
    let delta_ticker_abort = delta_ticker.abort_handle();
    // 超时/取消时 query_task 被 abort，其内部的收尾不会执行；这里兜底终止定时器。
    let delta_ticker_guard = delta_ticker;
    // 以查询启动为零点的单调时钟 + 最近一次事件的相对毫秒数，供超时判断读取。
    let last_event_at = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let last_event_at_for_events = last_event_at.clone();
    // 正在执行的工具：长时间的命令/等待有自己的超时，看门狗据此放宽时限并在真正超时时点名卡住的操作。
    let in_flight_tools = Arc::new(crate::commands::query_watchdog::InFlightTools::default());
    let in_flight_for_events = in_flight_tools.clone();
    let query_task = tokio::spawn(async move {
        let outcome = processor
            .process_with_callback(request, move |event| {
                // 任何事件都代表查询仍有进展：刷新"最近一次事件"时间，超时按无进展时长计。
                last_event_at_for_events.store(
                    crate::commands::query_watchdog::now_ms(),
                    std::sync::atomic::Ordering::Relaxed,
                );
                // 非 delta 事件先冲刷缓冲，保证前端看到的顺序和后端一致。
                if !matches!(
                    event,
                    poem_protocol::QueryEvent::AssistantDelta { .. }
                        | poem_protocol::QueryEvent::ThinkingDelta { .. }
                ) {
                    if let Ok(mut pending) = delta_coalescer.lock() {
                        pending.flush(&app_handle_clone);
                    }
                }
                if let Some(tap) = &mobile_tap {
                    tap(event);
                }
                // 将 QueryEvent 转换为前端事件格式并发送
                match event {
                poem_protocol::QueryEvent::Started { .. } => {
                    // process_query 已在外层发送 started。模型工具循环中的每一轮
                    // Started 只是内部 provider 生命周期，不能重置前端查询状态。
                }
                poem_protocol::QueryEvent::AssistantDelta { text } => {
                    if let Ok(mut pending) = delta_coalescer.lock() {
                        pending.push_content(&app_handle_clone, text);
                    }
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.append_assistant_delta(&text);
                    }
                    if last_stream_persist_at.elapsed() >= STREAM_PERSIST_INTERVAL {
                        persist_assistant_draft(
                            &session_handler_for_events,
                            &assistant_draft_for_events,
                        );
                        last_stream_persist_at = std::time::Instant::now();
                    }
                }
                poem_protocol::QueryEvent::ContextCompacted { reason, messages } => {
                    if let Err(error) = session_handler_for_events.record_runtime_event(&event_session_id, "context_compacted", serde_json::json!({"reason": reason, "retained_messages": messages.len()})) {
                        eprintln!("failed to persist compaction diagnostics: {error}");
                    }
                    let notice = format!("上下文已自动压缩（{reason}），聊天记录已保留。");
                    let _ = app_handle_clone.emit("query-event", serde_json::json!({
                        "type": "query_status", "sessionId": event_session_id, "message": notice,
                    }));
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.append_process_text(&format!("\n{notice}\n"));
                    }
                    persist_assistant_draft(&session_handler_for_events, &assistant_draft_for_events);
                }
                poem_protocol::QueryEvent::ThinkingDelta { thinking } => {
                    if let Ok(mut pending) = delta_coalescer.lock() {
                        pending.push_thinking(&app_handle_clone, thinking);
                    }
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.thinking.push_str(&thinking);
                        draft.status = "streaming".to_string();
                    }
                    if last_stream_persist_at.elapsed() >= STREAM_PERSIST_INTERVAL {
                        persist_assistant_draft(
                            &session_handler_for_events,
                            &assistant_draft_for_events,
                        );
                        last_stream_persist_at = std::time::Instant::now();
                    }
                }
                poem_protocol::QueryEvent::ToolStarted { tool_use } => {
                    println!(
                        "[gui-query:event] type=tool_call session_id={} tool_id={} tool_name={}",
                        event_session_id,
                        tool_use.id.as_str(),
                        tool_use.name
                    );
                    // Phase 增强: 更新工具调用计数
                    let activity = t_with_params("gui.callingTool", &[("name", &tool_use.name)]);
                    agent_bridge_for_events.increment_tool_count(&query_id_clone, &activity);
                    let input_summary = if tool_use.input_json.is_empty()
                        || tool_use.input_json == "null"
                    {
                        None
                    } else {
                        Some(serde_json::from_str::<serde_json::Value>(&tool_use.input_json).ok())
                    };
                    in_flight_for_events.begin(
                        tool_use.id.as_str(),
                        &tool_use.name,
                        &tool_use.input_json,
                    );
                    if let Ok(mut names) = tool_names_by_id_for_events.lock() {
                        names.insert(tool_use.id.as_str().to_string(), tool_use.name.clone());
                    }
                    if let Ok(mut inputs) = tool_inputs_by_id_for_events.lock() {
                        inputs.insert(tool_use.id.as_str().to_string(), tool_use.input_json.clone());
                    }

                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "tool_call",
                            "sessionId": event_session_id,
                            "toolCall": {
                                "id": tool_use.id.as_str(),
                                "name": tool_use.name,
                                "input": tool_use.input_json,
                                "inputSummary": input_summary,
                                "status": "running"
                            }
                        }),
                    );
                    if tool_use.name.trim().is_empty() {
                        // 空名工具调用不写入草稿（否则会持久化空名 ToolUse，之后每次请求都被协议层拒绝）。
                        eprintln!(
                            "[gui-query] ignoring ToolStarted with empty tool name (id={})",
                            tool_use.id.as_str()
                        );
                    } else {
                        if let Ok(mut draft) = assistant_draft_for_events.lock() {
                            draft.begin_tool_activity();
                            draft.status = "streaming".to_string();
                            draft.upsert_tool(poem_gui_core::session::ToolResultData {
                                tool_use_id: Some(tool_use.id.as_str().to_string()),
                                tool_name: tool_use.name.clone(),
                                result: serde_json::Value::String(t_with_params("gui.toolRunning", &[])),
                                success: true,
                                error: None,
                                status: Some("running".to_string()),
                                input: serde_json::from_str::<serde_json::Value>(&tool_use.input_json).ok(),
                                progress: Vec::new(),
                                images: Vec::new(),
                            });
                        }
                        persist_assistant_draft(
                            &session_handler_for_events,
                            &assistant_draft_for_events,
                        );
                    }
                }
                poem_protocol::QueryEvent::ToolProgress {
                    tool_use_id,
                    message,
                } => {
                    let tool_name = tool_name_for_event(
                        tool_use_id.as_str(),
                        &tool_names_by_id_for_events,
                        &assistant_draft_for_events,
                    );
                    println!(
                        "[gui-query:event] type=tool_progress session_id={} tool_id={} message_chars={}",
                        event_session_id,
                        tool_use_id.as_str(),
                        message.chars().count()
                    );
                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "tool_progress",
                            "sessionId": event_session_id,
                            "toolUseId": tool_use_id.as_str(),
                            "toolName": tool_name,
                            "message": message,
                            "timestamp": chrono::Utc::now().timestamp_millis()
                        }),
                    );
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.upsert_tool(poem_gui_core::session::ToolResultData {
                            tool_use_id: Some(tool_use_id.as_str().to_string()),
                            tool_name,
                            result: serde_json::Value::String(t_with_params("gui.toolRunning", &[])),
                            success: true,
                            error: None,
                            status: Some("running".to_string()),
                            input: None,
                            progress: vec![message.to_string()],
                            images: Vec::new(),
                        });
                    }
                    // 进度事件只是中间状态：沿用流式落盘节流，避免每条进度都整份重写会话。
                    // 工具结束与终态事件仍立即落盘。
                    if last_stream_persist_at.elapsed() >= STREAM_PERSIST_INTERVAL {
                        persist_assistant_draft(
                            &session_handler_for_events,
                            &assistant_draft_for_events,
                        );
                        last_stream_persist_at = std::time::Instant::now();
                    }
                }
                poem_protocol::QueryEvent::ToolFinished { result } => {
                    in_flight_for_events.finish(result.tool_use_id.as_str());
                    let result_content = result.content.clone();
                    let tool_name = tool_name_for_event_with_payload(
                        result.tool_use_id.as_str(),
                        &result_content,
                        &tool_names_by_id_for_events,
                        &assistant_draft_for_events,
                    );
                    println!(
                        "[gui-query:event] type=tool_result session_id={} tool_id={} tool_name={} is_error={} content_chars={}",
                        event_session_id,
                        result.tool_use_id.as_str(),
                        tool_name,
                        result.is_error,
                        result.content.chars().count()
                    );
                    let call_input = tool_inputs_by_id_for_events
                        .lock()
                        .ok()
                        .and_then(|inputs| inputs.get(result.tool_use_id.as_str()).cloned());
                    let result_images = tool_result_images(
                        &tool_name,
                        call_input.as_deref(),
                        result.structured_output.as_ref(),
                    );
                    // 判断结果类型
                    let result_type = if result.is_error {
                        "error"
                    } else if result.content.len() > 1000 {
                        "long_result"
                    } else {
                        "success"
                    };

                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "tool_result",
                            "sessionId": event_session_id,
                            "toolUseId": result.tool_use_id.as_str(),
                            "toolName": tool_name,
                            "content": result_content,
                            "images": result_images,
                            "isError": result.is_error,
                            "resultType": result_type,
                            "timestamp": chrono::Utc::now().timestamp_millis()
                        }),
                    );
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.upsert_tool(poem_gui_core::session::ToolResultData {
                            tool_use_id: Some(result.tool_use_id.as_str().to_string()),
                            tool_name,
                            result: serde_json::Value::String(result_content),
                            success: !result.is_error,
                            error: result.is_error.then(|| t_with_params("gui.toolExecutionFailed", &[])),
                            status: Some(if result.is_error { "error" } else { "complete" }.to_string()),
                            input: None,
                            progress: Vec::new(),
                            images: result_images,
                        });
                    }
                    persist_assistant_draft(
                        &session_handler_for_events,
                        &assistant_draft_for_events,
                    );
                }
                poem_protocol::QueryEvent::ToolFailed { tool_use_id, error } => {
                    in_flight_for_events.finish(tool_use_id.as_str());
                    let tool_name = tool_name_for_event_with_payload(
                        tool_use_id.as_str(),
                        error,
                        &tool_names_by_id_for_events,
                        &assistant_draft_for_events,
                    );
                    println!(
                        "[gui-query:event] type=tool_failed session_id={} tool_id={} tool_name={} error={}",
                        event_session_id,
                        tool_use_id.as_str(),
                        tool_name,
                        error
                    );
                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "tool_failed",
                            "sessionId": event_session_id,
                            "toolUseId": tool_use_id.as_str(),
                            "toolName": tool_name,
                            "error": error,
                            "timestamp": chrono::Utc::now().timestamp_millis()
                        }),
                    );
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.upsert_tool(poem_gui_core::session::ToolResultData {
                            tool_use_id: Some(tool_use_id.as_str().to_string()),
                            tool_name,
                            result: serde_json::Value::String(error.clone()),
                            success: false,
                            error: Some(error.to_string()),
                            status: Some("error".to_string()),
                            input: None,
                            progress: Vec::new(),
                            images: Vec::new(),
                        });
                    }
                    persist_assistant_draft(
                        &session_handler_for_events,
                        &assistant_draft_for_events,
                    );
                }
                poem_protocol::QueryEvent::PermissionRequested { request } => {
                    let tool_use_id = request.tool_use_id.as_str().to_string();
                    let protocol_session_id = request.session_id.as_str().to_string();
                    let tool_name = request.tool_name.clone();
                    let reason = request.reason.clone();
                    let tool_input_json = request.tool_input_json.clone().unwrap_or_default();
                    let permission_updates_json = request.permission_updates_json.clone();
                    println!(
                        "[gui-query:event] type=permission_evaluation session_id={} tool_id={} tool_name={}",
                        event_session_id,
                        tool_use_id,
                        tool_name
                    );
                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "permission_evaluation",
                            "requiresInteraction": false,
                            "sessionId": event_session_id,
                            "protocolSessionId": protocol_session_id,
                            "toolUseId": tool_use_id,
                            "toolName": tool_name,
                            "reason": reason,
                            "toolInputJson": tool_input_json,
                            "permissionUpdatesJson": permission_updates_json
                        }),
                    );
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.upsert_tool(poem_gui_core::session::ToolResultData {
                            tool_use_id: Some(tool_use_id),
                            tool_name,
                            // Permission evaluation is not tool output: keep the result a
                            // plain running label so no permission JSON reaches the export.
                            result: serde_json::Value::String(t_with_params("gui.toolRunning", &[])),
                            success: true,
                            error: None,
                            status: Some("running".to_string()),
                            input: serde_json::from_str::<serde_json::Value>(&tool_input_json).ok(),
                            progress: Vec::new(),
                            images: Vec::new(),
                        });
                    }
                    persist_assistant_draft(
                        &session_handler_for_events,
                        &assistant_draft_for_events,
                    );
                }
                poem_protocol::QueryEvent::PermissionResolved { response } => {
                    println!(
                        "[gui-query:event] type=permission_response session_id={} tool_id={} behavior={:?}",
                        event_session_id,
                        response.tool_use_id.as_str(),
                        response.behavior
                    );
                    let behavior_str = match response.behavior {
                        poem_protocol::PermissionBehavior::Allow => "allow",
                        poem_protocol::PermissionBehavior::Deny => "deny",
                        poem_protocol::PermissionBehavior::Ask => "ask",
                    };

                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "permission_response",
                            "sessionId": event_session_id,
                            "toolUseId": response.tool_use_id.as_str(),
                            "behavior": behavior_str,
                            "message": response.message
                        }),
                    );
                    // The permission decision is an event about the pending tool call,
                    // not that tool's output. Only update the call's status/progress and
                    // keep the existing result, so the bridge JSON is never shown as
                    // command output and the tool row is not replaced.
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        let tool_use_id = response.tool_use_id.as_str().to_string();
                        // Only annotate a call that already exists; never create a placeholder tool row.
                        if let Some(existing) = draft
                            .tool_uses
                            .iter()
                            .find(|tool| tool.tool_use_id.as_deref() == Some(tool_use_id.as_str()))
                            .cloned()
                        {
                            draft.upsert_tool(poem_gui_core::session::ToolResultData {
                                tool_use_id: Some(tool_use_id),
                                tool_name: existing.tool_name,
                                result: existing.result,
                                success: existing.success,
                                error: (behavior_str == "deny").then(|| t_with_params("gui.permissionDenied", &[])),
                                status: Some("permission_resolved".to_string()),
                                input: existing.input,
                                progress: vec![t_with_params("gui.permissionResult", &[("behavior", behavior_str)])],
                                images: Vec::new(),
                            });
                        }
                    }
                    persist_assistant_draft(
                        &session_handler_for_events,
                        &assistant_draft_for_events,
                    );
                }
                poem_protocol::QueryEvent::Message { message } => {
                    // 提取文本内容
                    let text = message
                        .content
                        .iter()
                        .filter_map(|block| {
                            if let poem_protocol::ContentBlock::Text { text } = block {
                                Some(text.clone())
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n");

                    let assistant_snapshot = if message.role == poem_protocol::MessageRole::Assistant {
                        let snapshot = assistant_draft_for_events.lock().ok().map(|mut draft| {
                            draft.complete_assistant_message(&text);
                            serde_json::json!({"content":draft.content, "thinking":draft.thinking, "process_items":draft.process_items})
                        });
                        persist_assistant_draft(&session_handler_for_events, &assistant_draft_for_events);
                        snapshot
                    } else {
                        None
                    };
                    if !text.is_empty() || assistant_snapshot.is_some() {
                        println!(
                            "[gui-query:event] type=message_complete session_id={} role={:?} chars={}",
                            event_session_id,
                            message.role,
                            text.chars().count()
                        );
                        let role_str = match message.role {
                            poem_protocol::MessageRole::User => "user",
                            poem_protocol::MessageRole::Assistant => "assistant",
                            poem_protocol::MessageRole::System => "system",
                        };

                        let _ = app_handle_clone.emit(
                            "query-event",
                            serde_json::json!({
                                "type": "message_complete",
                                "sessionId": event_session_id,
                                "content": text,
                                "role": role_str,
                                "assistantSnapshot": assistant_snapshot
                            }),
                        );
                    }
                }
                poem_protocol::QueryEvent::Error {
                    message,
                    error_type,
                } => {
                    let cancelled = error_type == "cancelled";
                    println!(
                        "[gui-query:event] type=error session_id={} error_type={} message={}",
                        event_session_id,
                        error_type,
                        message
                    );
                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": if cancelled { "cancelled" } else { "error" },
                            "sessionId": event_session_id,
                            "message": message,
                            "errorType": error_type,
                            "timestamp": chrono::Utc::now().timestamp_millis()
                        }),
                    );
                    // Errors are recorded as a runtime/system event, not as assistant
                    // message text, so they never reach later model context.
                    if let Err(error) = session_handler_for_events.record_runtime_event(
                        &event_session_id,
                        if cancelled { "query_cancelled" } else { "query_error" },
                        serde_json::json!({"error_type": error_type, "message": message}),
                    ) {
                        eprintln!("failed to persist query error event: {error}");
                    }
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.status = if cancelled { "cancelled" } else { "error" }.to_string();
                    }
                    persist_assistant_draft(
                        &session_handler_for_events,
                        &assistant_draft_for_events,
                    );
                }
                poem_protocol::QueryEvent::Finished { .. } => {
                    // 这里的 Finished 只表示当前模型流结束。真正的 GUI 查询完成
                    // 由 process_with_callback 返回后统一发送，避免第一轮 tool_use 后
                    // 前端误以为整个任务已经结束。
                }
                poem_protocol::QueryEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => {
                    if let Err(error) = session_handler_for_events.record_runtime_event(&event_session_id, "model_usage", serde_json::json!({"input_tokens": input_tokens, "output_tokens": output_tokens})) {
                        eprintln!("failed to persist model usage diagnostics: {error}");
                    }
                    println!(
                        "[gui-query:event] type=usage session_id={} input_tokens={} output_tokens={}",
                        event_session_id,
                        input_tokens,
                        output_tokens
                    );
                    let total = input_tokens + output_tokens;
                    usage_input_tokens_clone.fetch_add(*input_tokens, Ordering::Relaxed);
                    usage_output_tokens_clone.fetch_add(*output_tokens, Ordering::Relaxed);
                    agent_bridge_for_events.increment_token_count(&query_id_clone, total);
                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "usage",
                            "sessionId": event_session_id,
                            "inputTokens": input_tokens,
                            "outputTokens": output_tokens,
                            "totalTokens": total
                        }),
                    );
                }
                poem_protocol::QueryEvent::Transition { reason, attempt }
                    if reason.starts_with("api_retry:") =>
                {
                    let notice = poem_api::retry::format_retry_notice(reason)
                        .unwrap_or_else(|| reason.clone());
                    println!(
                        "[gui-query:event] type=api_retry session_id={} attempt={:?} reason={}",
                        event_session_id,
                        attempt,
                        reason
                    );
                    let _ = app_handle_clone.emit(
                        "query-event",
                        serde_json::json!({
                            "type": "api_retry",
                            "sessionId": event_session_id,
                            "attempt": attempt,
                            "message": notice,
                            "detail": reason,
                            "timestamp": chrono::Utc::now().timestamp_millis()
                        }),
                    );
                    if let Ok(mut draft) = assistant_draft_for_events.lock() {
                        draft.status = "streaming".to_string();
                        draft.process_items.push(poem_gui_core::session::ProcessItemData::Warning {
                            text: notice,
                        });
                    }
                    persist_assistant_draft(
                        &session_handler_for_events,
                        &assistant_draft_for_events,
                    );
                }
                _ => {}
            }
        })
        .await;
        // 回调返回后冲刷最后一段 delta，再把结果交给外层，保证结尾不丢字。
        delta_ticker_abort.abort();
        if let Ok(mut pending) = delta_coalescer_for_tail.lock() {
            pending.flush(&app_handle_for_tail);
        }
        outcome
    });
    // Timeouts and task failures are folded into `result` (not early-returned)
    // so they reach the error branch below, which marks the draft as errored
    // and persists the terminal state.
    let query_abort = query_task.abort_handle();
    // 超时只统计“实际运行”的时间：等待用户审批权限期间暂停计时，
    // 否则用户慢一点点击就会被误判为 MCP/模型无响应。
    let mut query_task = query_task;
    let poll_slice = std::time::Duration::from_millis(500);
    let mut stall_clock = crate::commands::query_watchdog::StallClock::default();
    let query_outcome = loop {
        tokio::select! {
            joined = &mut query_task => break Ok(joined),
            _ = tokio::time::sleep(poll_slice) => {
                // 距离最近一次事件的无进展时长：事件持续到来的长任务不会被误判为卡死；
                // 权限审批期间只累计审批时间。规则见 `StallClock`（有单元测试）。
                // 子智能体的事件也算进展（前台 Agent 等待期间父查询自己没有事件）。
                stall_clock.tick(
                    poll_slice,
                    last_event_at
                        .load(std::sync::atomic::Ordering::Relaxed)
                        .max(crate::commands::query_watchdog::last_session_progress_ms(
                            &query_session_id,
                        )),
                    crate::commands::permission::has_pending_permission_for_session(&query_session_id),
                );
                if stall_clock.is_stalled(in_flight_tools.limit(gui_query_timeout)) {
                    break Err(());
                }
            }
        }
    };
    let waited_for_permission = stall_clock.waited_for_permission();
    delta_ticker_guard.abort();
    let result: Result<_, String> = match query_outcome {
        Err(_) => {
            // Stop the detached query so late events cannot move the settled
            // draft back to "streaming" or emit more events after the error.
            cancellation_token.cancel_timed_out();
            query_abort.abort();
            // 同步撤销遗留的权限请求，避免 UI 已结束而后台仍在等审批。
            crate::commands::permission::cancel_pending_permissions_for_session(&query_session_id);
            let silent_for = in_flight_tools.limit(gui_query_timeout);
            let (key, tool) = match in_flight_tools.culprit() {
                Some(culprit) => (culprit.kind.message_key(), culprit.name),
                None => (
                    crate::commands::query_watchdog::StallKind::Model.message_key(),
                    String::new(),
                ),
            };
            Err(t_with_params(
                key,
                &[
                    ("tool", tool.as_str()),
                    ("seconds", &silent_for.as_secs().to_string()),
                    ("waited", &waited_for_permission.as_secs().to_string()),
                ],
            ))
        }
        Ok(Err(join_error)) => Err(format!("模型查询任务失败：{join_error}")),
        Ok(Ok(query_result)) => {
            println!(
                "[gui-query] blocking model task joined query_id={} elapsed_ms={}",
                query_id,
                request_started_at.elapsed().as_millis()
            );
            query_result
        }
    };

    match result {
        Ok(response) => {
            println!(
                "[gui-query] model response ok query_id={} content_chars={} tool_results={} elapsed_ms={}",
                query_id,
                response.content.chars().count(),
                response.tool_results.len(),
                request_started_at.elapsed().as_millis()
            );
            // A provider can return an otherwise well-formed response while a
            // MCP tool failed. Treat that as a failed query rather than
            // silently marking the Agent and persisted assistant message as
            // completed. The tool event has already been streamed to the UI;
            // this final state makes the failure durable and actionable.
            //
            // Only MCP tools take this path.  A built-in tool (Grep, Read, Shell…)
            // failing is an ordinary turn event: the model sees the error and
            // usually recovers, so it must not fail the whole query or be
            // labelled as an MCP error.
            //
            // An MCP error that the model recovered from (a later tool call
            // succeeded) is not a failed query.
            if let Some(tool_error) = unrecovered_mcp_failure(&response.tool_results) {
                let detail = format!(
                    "MCP 工具 {} 执行失败：{}",
                    tool_error.tool_name, tool_error.content
                );
                if let Ok(mut draft) = assistant_draft.lock() {
                    draft.finish_assistant_response(&response.content, "error");
                    for tool in response.tool_results.iter().map(|tool| {
                        poem_gui_core::session::ToolResultData {
                            tool_use_id: Some(tool.tool_use_id.clone()),
                            tool_name: tool.tool_name.clone(),
                            result: serde_json::Value::String(tool.content.clone()),
                            success: !tool.is_error,
                            error: tool.is_error.then(|| tool.content.clone()),
                            status: Some(
                                if tool.is_error { "error" } else { "complete" }.to_string(),
                            ),
                            input: None,
                            progress: Vec::new(),
                            images: Vec::new(),
                        }
                    }) {
                        draft.upsert_tool(tool);
                    }
                }
                persist_assistant_draft(&state.runtime.session_handler, &assistant_draft);
                state
                    .agent_bridge
                    .finish_agent(&query_id, false, None, Some(detail.clone()))
                    .await;
                let _ = emit_query_event(
                    &app_handle,
                    "error",
                    serde_json::json!({
                        "message": detail.clone(),
                        "sessionId": query_session_id
                    }),
                );
                let _ = emit_query_event(
                    &app_handle,
                    "finished",
                    serde_json::json!({
                        "sessionId": query_session_id
                    }),
                );
                return Err(GuiError::coded(
                    "gui.mcp.toolExecutionFailed",
                    "gui.mcp.toolExecutionFailed",
                    detail,
                ));
            }
            // 添加助手消息到会话
            let persisted_tool_uses: Vec<poem_gui_core::session::ToolResultData> = response
                .tool_results
                .iter()
                .map(|tool| poem_gui_core::session::ToolResultData {
                    tool_use_id: Some(tool.tool_use_id.clone()),
                    tool_name: tool.tool_name.clone(),
                    result: serde_json::Value::String(tool.content.clone()),
                    success: !tool.is_error,
                    error: if tool.is_error {
                        Some(tool.content.clone())
                    } else {
                        None
                    },
                    status: Some(if tool.is_error { "error" } else { "complete" }.to_string()),
                    input: None,
                    progress: Vec::new(),
                    images: Vec::new(),
                })
                .collect();
            if let Ok(mut draft) = assistant_draft.lock() {
                draft.finish_assistant_response(&response.content, "complete");
                for tool in persisted_tool_uses.clone() {
                    draft.upsert_tool(tool);
                }
            }
            persist_assistant_draft(&state.runtime.session_handler, &assistant_draft);
            if let Some(error) = assistant_draft_persistence_error(&assistant_draft) {
                let persistence_error = GuiError::coded(
                    "gui.session.persistenceFailed",
                    "gui.session.persistenceFailed",
                    error.clone(),
                )
                .param("sessionId", &query_session_id);
                state
                    .agent_bridge
                    .finish_agent(
                        &query_id,
                        false,
                        None,
                        Some(persistence_error.detail.clone()),
                    )
                    .await;
                let _ = emit_query_event(
                    &app_handle,
                    "error",
                    serde_json::json!({
                        "message": persistence_error.detail.clone(),
                        "error": persistence_error.clone(),
                        "sessionId": query_session_id
                    }),
                );
                return Err(persistence_error);
            }
            state
                .agent_bridge
                .finish_agent(&query_id, true, Some(response.content.clone()), None)
                .await;

            let merged_tool_uses = assistant_draft
                .lock()
                .map(|draft| draft.tool_uses.clone())
                .unwrap_or_else(|_| persisted_tool_uses.clone());
            let frontend_tool_uses: Vec<serde_json::Value> = merged_tool_uses
                .iter()
                .map(|tool| {
                    serde_json::json!({
                        "tool_use_id": tool.tool_use_id,
                        "tool_name": tool.tool_name,
                        "result": tool.result,
                        "success": tool.success,
                        "error": tool.error,
                        "status": tool.status,
                        "input": tool.input,
                        "progress": tool.progress,
                    })
                })
                .collect();

            if let Err(error) = poem_cli::context_state::refresh_shared_model_history(
                std::path::Path::new(&effective_working_directory),
                &query_session_id,
            ) {
                // The draft is already terminal ("complete"); still announce
                // the end of the turn so the UI does not keep waiting.
                let error = GuiError::coded("gui.context.sharedSnapshot", "gui.queryFailed", error);
                let _ = emit_query_event(
                    &app_handle,
                    "error",
                    serde_json::json!({
                        "message": error.detail.clone(),
                        "error": error.clone(),
                        "sessionId": query_session_id
                    }),
                );
                let _ = emit_query_event(
                    &app_handle,
                    "finished",
                    serde_json::json!({
                        "sessionId": query_session_id
                    }),
                );
                return Err(error);
            }
            // 发送消息事件
            let _ = emit_query_event(
                &app_handle,
                "assistant_message",
                serde_json::json!({
                    "sessionId": query_session_id,
                    "messageId": assistant_message_id,
                    "message": {
                        "id": assistant_message_id,
                        "role": "assistant",
                        "content": response.content,
                        "tool_uses": frontend_tool_uses
                    }
                }),
            );
            println!(
                "[gui-query] emitted event type=assistant_message session_id={query_session_id}"
            );

            // 发送完成事件
            let _ = emit_query_event(
                &app_handle,
                "finished",
                serde_json::json!({
                    "sessionId": query_session_id
                }),
            );
            println!("[gui-query] emitted event type=finished session_id={query_session_id}");

            // Plugins the user switched to "observe" are told the built-in reply is saved.
            if origin == poem_gui_core::query::QueryOrigin::Human {
                crate::commands::plugin_chat_events::notify_reply_finished(
                    &state,
                    &query_session_id,
                    &user_message_id,
                    &assistant_message_id,
                );
            }

            let real_input_tokens = usage_input_tokens.load(Ordering::Relaxed);
            let real_output_tokens = usage_output_tokens.load(Ordering::Relaxed);
            let (input_tokens, output_tokens) = if real_input_tokens > 0 || real_output_tokens > 0 {
                (real_input_tokens, real_output_tokens)
            } else {
                (
                    0,
                    crate::commands::config::estimate_tokens(&response.content),
                )
            };
            let tokens = input_tokens + output_tokens;
            let cost = crate::commands::config::estimate_cost_with_prices(
                &app_config.model,
                input_tokens,
                output_tokens,
                app_config.input_price_per_million,
                app_config.output_price_per_million,
            );
            if let Err(error) = crate::commands::config::record_usage_internal(tokens, cost) {
                eprintln!(
                    "[gui-query] usage recording failed query_id={} error={}",
                    query_id, error
                );
            }
            println!(
                "[gui-query] usage recorded query_id={} tokens={} cost={} elapsed_ms={}",
                query_id,
                tokens,
                cost,
                request_started_at.elapsed().as_millis()
            );

            Ok(response.content)
        }
        Err(e) => {
            println!(
                "[gui-query] model response error query_id={} error={} elapsed_ms={}",
                query_id,
                e,
                request_started_at.elapsed().as_millis()
            );
            if e == t_with_params("gui.queryCancelled", &[]) {
                state.agent_bridge.finish_cancelled_query(&query_id).await;
                if let Ok(mut draft) = assistant_draft.lock() {
                    draft.status = "cancelled".to_string();
                    // 只在内容真的为空时设置占位文本，避免覆盖流式过程中已接收的内容。
                    // 内容可能分布在 content、thinking、process_items 中。
                    let has_content = !draft.content.trim().is_empty()
                        || !draft.thinking.trim().is_empty()
                        || !draft.process_items.is_empty()
                        || !draft.tool_uses.is_empty();
                    if !has_content {
                        draft.content = t_with_params("gui.queryCancelled", &[]);
                    }
                }
                persist_assistant_draft(&state.runtime.session_handler, &assistant_draft);
                if let Some(error) = assistant_draft_persistence_error(&assistant_draft) {
                    let persistence_error = GuiError::coded(
                        "gui.session.persistenceFailed",
                        "gui.session.persistenceFailed",
                        format!("failed to persist cancelled query state: {error}"),
                    )
                    .param("sessionId", &query_session_id);
                    state
                        .agent_bridge
                        .finish_agent(
                            &query_id,
                            false,
                            None,
                            Some(persistence_error.detail.clone()),
                        )
                        .await;
                    let _ = emit_query_event(
                        &app_handle,
                        "error",
                        serde_json::json!({
                            "message": persistence_error.detail.clone(),
                            "error": persistence_error.clone(),
                            "sessionId": query_session_id
                        }),
                    );
                    let _ = emit_query_event(
                        &app_handle,
                        "finished",
                        serde_json::json!({
                            "sessionId": query_session_id
                        }),
                    );
                    return Err(persistence_error);
                }
                let _ = emit_query_event(
                    &app_handle,
                    "cancelled",
                    serde_json::json!({
                        "message": e,
                        "sessionId": query_session_id
                    }),
                );
                let _ = emit_query_event(
                    &app_handle,
                    "finished",
                    serde_json::json!({
                        "sessionId": query_session_id
                    }),
                );
                println!("[gui-query] emitted cancellation events session_id={query_session_id}");
                return Ok(t_with_params("gui.queryCancelled", &[]));
            }

            state
                .agent_bridge
                .finish_agent(&query_id, false, None, Some(e.clone()))
                .await;
            if let Err(error) = state.runtime.session_handler.record_runtime_event(
                &query_session_id,
                "query_error",
                serde_json::json!({"error_type": "query_failed", "message": e}),
            ) {
                eprintln!("failed to persist query error event: {error}");
            }
            if let Ok(mut draft) = assistant_draft.lock() {
                draft.status = "error".to_string();
            }
            persist_assistant_draft(&state.runtime.session_handler, &assistant_draft);
            let returned_error = assistant_draft_persistence_error(&assistant_draft)
                .map(|persist_error| {
                    GuiError::coded(
                        "gui.query.failed",
                        "gui.query.failed",
                        format!("{e}; failed to persist error state: {persist_error}"),
                    )
                    .param("sessionId", &query_session_id)
                })
                .unwrap_or_else(|| {
                    GuiError::coded("gui.query.failed", "gui.query.failed", e.clone())
                        .param("sessionId", &query_session_id)
                });

            // 发送错误事件，同时保留旧 message/error 字段供旧版前端使用。
            let _ = emit_query_event(
                &app_handle,
                "error",
                serde_json::json!({
                    "message": returned_error.detail.clone(),
                    "error": returned_error.clone(),
                    "sessionId": query_session_id
                }),
            );
            let _ = emit_query_event(
                &app_handle,
                "finished",
                serde_json::json!({
                    "sessionId": query_session_id
                }),
            );
            println!("[gui-query] emitted error+finished events session_id={query_session_id}");
            Err(returned_error)
        }
    }
}

fn is_default_session_title(title: &str) -> bool {
    matches!(title, "新对话" | "New conversation")
}

fn title_from_first_prompt(prompt: &str) -> String {
    let normalized = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = normalized.chars();
    let title: String = chars.by_ref().take(30).collect();
    if chars.next().is_some() {
        format!("{title}...")
    } else {
        title
    }
}

/// 取消查询
#[tauri::command]
pub async fn cancel_query(
    state: State<'_, GuiState>,
    app_handle: AppHandle,
) -> Result<(), GuiError> {
    let active_query = state.runtime.active_query_context();
    if state.runtime.cancel_query() {
        let session_id = active_query.as_ref().map(|query| query.session_id.clone());
        // 取消时撤销该查询挂起的权限/授权弹窗，否则阻塞中的工具线程会一直等用户点击。
        if let Some(session_id) = session_id.as_deref() {
            crate::commands::permission::cancel_pending_permissions_for_session(session_id);
        }
        let assistant_message_id = active_query
            .as_ref()
            .map(|query| query.assistant_message_id.clone());
        let _ = emit_query_event(
            &app_handle,
            "cancelled",
            serde_json::json!({
                "sessionId": session_id.clone(),
                "assistantMessageId": assistant_message_id,
                "message": t_with_params("gui.queryCancelled", &[]),
                "messageKey": "gui.query.cancelled"
            }),
        );
        let _ = emit_query_event(
            &app_handle,
            "finished",
            serde_json::json!({
                "sessionId": session_id
            }),
        );
        Ok(())
    } else {
        Err(GuiError::coded(
            "gui.query.notRunning",
            "gui.query.notRunning",
            "no query is currently running",
        ))
    }
}

/// 测试 API 连接（真实实现）
#[tauri::command]
pub async fn test_api_connection(
    api_key: String,
    base_url: String,
    provider: Option<String>,
    model: Option<String>,
    profile_id: Option<String>,
) -> Result<String, GuiError> {
    let profiles = crate::commands::config::list_api_profiles().map_err(|error| {
        GuiError::coded("gui.apiProfiles.loadFailed", "gui.connection.failed", error)
    })?;
    let enabled = connection_test_profile_enabled(
        &profiles,
        profile_id.as_deref(),
        &api_key,
        &base_url,
        provider.as_deref(),
        model.as_deref(),
    );
    if !enabled {
        return Err(GuiError::coded(
            "gui.apiProfile.enableRequired",
            "gui.apiProfile.enableRequired",
            "启用该供应商后才能测试连接",
        ));
    }
    if api_key.is_empty() {
        return Err(GuiError::coded(
            "gui.apiKey.required",
            "gui.apiKey.required",
            "API key is required",
        ));
    }

    let mut test_settings = poem_config::ProjectConfig::default();
    test_settings.api.format = test_api_format(provider.as_deref());
    let overrides = poem_config::ConfigOverrides {
        api_key: Some(api_key),
        base_url: Some(base_url),
        provider,
        // The test command is deliberately isolated from the currently selected
        // API format too. Otherwise an OpenAI-compatible profile can inherit
        // `anthropic` from the user's main config and incorrectly POST /v1/messages.
        flag_settings: Some(test_settings),
        model: model.filter(|value| !value.trim().is_empty()),
        ..poem_config::ConfigOverrides::default()
    };

    let runtime = Arc::new(poem_gui_core::GuiRuntime::new(None));
    let processor = poem_gui_core::query::QueryProcessor::with_workspace_and_overrides(
        runtime.clone(),
        runtime.working_directory(),
        overrides,
    );
    let request = poem_gui_core::query::QueryRequest {
        origin: poem_gui_core::query::QueryOrigin::Human,
        prompt: "Hello, this is a connection test.".to_string(),
        user_content: Vec::new(),
        session_id: Some(format!("gui-api-test-{}", uuid::Uuid::new_v4())),
        history: Vec::new(),
    };

    processor
        .process(request)
        .await
        .map(|_| "Connection succeeded. API configuration is valid.".to_string())
        .map_err(|error| {
            GuiError::coded(
                "gui.connection.failed",
                "gui.connection.failed",
                error.to_string(),
            )
        })
}

fn connection_test_profile_enabled(
    profiles: &[crate::commands::config::ApiProfile],
    profile_id: Option<&str>,
    api_key: &str,
    base_url: &str,
    provider: Option<&str>,
    model: Option<&str>,
) -> bool {
    profiles.iter().any(|profile| {
        profile.enabled
            && match profile_id {
                Some(id) => id == profile.id,
                None => {
                    profile.api_key == api_key
                        && profile.base_url.trim_end_matches('/')
                            == base_url.trim().trim_end_matches('/')
                        && provider.is_none_or(|value| value == profile.provider)
                        && model.is_none_or(|value| value == profile.model)
                }
            }
    })
}

fn test_api_format(provider: Option<&str>) -> String {
    match provider
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "anthropic" | "claude" => "anthropic".to_string(),
        "responses" | "openai-responses" | "openai_responses" => "responses".to_string(),
        "" | "auto" => "auto".to_string(),
        _ => "openai".to_string(),
    }
}

/// 获取查询状态
#[tauri::command]
pub fn get_query_status(state: State<'_, GuiState>) -> bool {
    state.runtime.is_querying()
}

/// 获取仍在等待用户决定的权限请求。
#[tauri::command]
pub async fn list_pending_permissions() -> Result<Vec<serde_json::Value>, GuiError> {
    Ok(crate::commands::permission::list_pending_permission_requests())
}

/// 提交权限响应
#[tauri::command]
pub async fn submit_permission(
    request_id: String,
    decision: String,
    feedback: Option<String>,
    edited_rule: Option<String>,
    state: State<'_, GuiState>,
) -> Result<Vec<String>, GuiError> {
    // Phase v5: 校验 decision 合法性
    let normalized = decision.trim().to_lowercase();
    match normalized.as_str() {
        "allow"
        | "allow_session"
        | "allow_poem_session"
        | "allow_global_poem_session"
        | "apply_suggestions"
        | "deny"
        | "always_allow" => {}
        other => {
            return Err(GuiError::coded(
                "gui.permission.invalidDecision",
                "gui.permission.invalidDecision",
                format!("invalid permission decision: {other}"),
            ));
        }
    }

    let response = crate::commands::permission::PermissionResponse {
        decision: normalized.clone(),
        feedback: feedback
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        edited_rule: edited_rule
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
    };
    crate::commands::permission::validate_permission_response(&request_id, &response).map_err(
        |error| {
            GuiError::coded(
                "gui.permission.invalidResponse",
                "gui.permission.invalidResponse",
                error.to_string(),
            )
        },
    )?;

    let resolved_request_ids =
        crate::commands::permission::handle_permission_response(request_id.clone(), response)
            .map_err(|error| {
                GuiError::coded(
                    "gui.permission.resolveFailed",
                    "gui.permission.resolveFailed",
                    error.to_string(),
                )
            })?;

    // Resolving permission must not wait for an optional IDE MCP connection.
    let runtime = state.runtime.clone();
    let resolved_for_cleanup = resolved_request_ids.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let ide_diff_client = poem_cli::ide_diff_runtime::McpIdeDiffRpcClient::new(
            runtime.ide_mcp_server_manager.clone(),
            None,
        );
        for resolved_request_id in resolved_for_cleanup {
            let tab_name = runtime.ide_diff_tabs.lock().remove(&resolved_request_id);
            if let Some(tab_name) = tab_name
                && let Err(error) = ide_diff_client.close_tab(&tab_name)
            {
                runtime
                    .ide_diff_tabs
                    .lock()
                    .insert(resolved_request_id.clone(), tab_name.clone());
                eprintln!(
                    "[gui-permission] failed to close IDE diff tab request_id={} tab={} error={}",
                    resolved_request_id, tab_name, error
                );
            }
        }
    });

    state
        .app_handle
        .emit(
            "permission-response",
            serde_json::json!({
                "requestId": request_id,
                "decision": normalized,
                "resolvedRequestIds": resolved_request_ids
            }),
        )
        .ok();

    Ok(resolved_request_ids)
}

/// 加载 MCP 状态
#[tauri::command]
pub async fn load_mcp_status(
    state: State<'_, GuiState>,
) -> Result<Vec<crate::commands::config::McpServer>, GuiError> {
    crate::commands::mcp_runtime::current_mcp_status(&state)
        .map_err(|error| GuiError::coded("gui.mcp.loadFailed", "gui.mcp.loadFailed", error))
}

/// 保存工作目录
#[tauri::command]
pub async fn save_working_directory(
    path: String,
    state: State<'_, GuiState>,
) -> Result<crate::commands::config::AppConfig, GuiError> {
    let path = poem_gui_core::session::normalize_working_directory(Some(path))
        .map_err(|error| {
            GuiError::coded(
                "gui.workingDirectory.invalid",
                "gui.workingDirectory.invalid",
                error.to_string(),
            )
        })?
        .ok_or_else(|| {
            GuiError::coded(
                "gui.workingDirectory.empty",
                "gui.workingDirectory.empty",
                "working directory is empty",
            )
        })?;
    let workspace = state.runtime.working_directory();
    crate::commands::config::write_settings_patch(
        &serde_json::json!({"working_directory":path}),
        "user",
        &workspace,
    )?;
    if state
        .runtime
        .session_handler
        .get_current_session()
        .is_none()
    {
        sync_runtime_working_directory(&state, path);
    }
    crate::commands::config::read_editable_settings(&state.runtime.working_directory())
        .map_err(Into::into)
}

/// 创建新的面板窗口（用于拖拽面板到窗户外部时）
/// 返回新窗口的 ID 或错误
#[tauri::command]
pub async fn create_panel_window(
    app_handle: AppHandle,
    session_id: String,
    panel_id: String,
) -> Result<String, String> {
    use std::time::{SystemTime, UNIX_EPOCH};

    // 生成唯一窗口 ID：直接以 panel id 派生，前端可据此找到对应窗口
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let win_id = format!("detached-{}-{:x}", panel_id, timestamp);

    // 直接复用现有会话，新窗口会通过 URL 参数得知要显示哪个会话。
    // 这里只需在后台打开一个新的隐式 Webview 窗口。
    let main = app_handle.get_webview_window("main");
    let (x, y, w, h) = if let Some(win) = main {
        let pos = win.inner_position().unwrap_or_default();
        let size = win.inner_size().unwrap_or_default();
        (
            pos.x as f64 + 50.0,
            pos.y as f64 + 50.0,
            (size.width as f64 * 0.6).max(420.0),
            (size.height as f64 * 0.75).max(320.0),
        )
    } else {
        (120.0, 100.0, 760.0, 560.0)
    };

    let builder = tauri::WebviewWindowBuilder::new(
        &app_handle,
        &win_id,
        tauri::WebviewUrl::App(format!("index.html?panel={panel_id}&session={session_id}").into()),
    )
    .title("PoemAI - 独立面板")
    .inner_size(w, h)
    .position(x, y)
    .min_inner_size(400.0, 300.0)
    .resizable(true);

    // 在 Tauri v2 中，若窗口尺寸为 0，build 会返回错误
    match builder.build() {
        Ok(_) => {
            // 通知主窗口：对应的面板要在此窗口中脱离（标记 detached，防止主窗口渲染）
            let _ = emit_panel_detached(&app_handle, &panel_id);
        }
        Err(e) => return Err(format!("窗口创建失败: {}", e)),
    }
    Ok(win_id)
}

/// 当离线窗口的会话被拖回主窗口时，通知主窗口恢复该会话
#[tauri::command]
pub async fn reattach_session_to_main(
    app_handle: AppHandle,
    session_id: String,
    panel_id: String,
) -> Result<(), String> {
    // 在主窗口发射事件，前端收到后调用 usePanelStore.getState().openSession
    app_handle
        .emit_to(
            "main",
            "session-reattach",
            serde_json::json!({ "sessionId": session_id, "panelId": panel_id }),
        )
        .map_err(|e| format!("emit failed: {}", e))?;
    Ok(())
}

/// 列出所有已打开的窗口（供前端同步拖拽状态）
#[tauri::command]
pub fn list_windows(app_handle: AppHandle) -> Result<Vec<String>, String> {
    Ok(app_handle.webview_windows().keys().cloned().collect())
}

/// 从指定会话恢复到面板：当会话被拖拽到新窗口后，原窗口需要移除该面板
#[tauri::command]
pub async fn detach_session_from_panel(
    app_handle: AppHandle,
    _panel_id: String,
    session_id: String,
) -> Result<(), String> {
    // 前端已经处理好面板移除，这里仅作后备：确保会话不因 AVL 冲突而挂起。
    // 实际上，无需额外操作，因为前端会调用 session_store 的切换逻辑。
    let _ = session_id;
    let _ = app_handle;
    Ok(())
}

/// 获取应用程序版本号
#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// 获取构建日期
#[tauri::command]
pub fn get_build_date() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| {
            chrono::DateTime::<chrono::Utc>::from_timestamp(d.as_secs() as i64, d.subsec_nanos())
                .map(|dt| dt.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "unknown".to_string())
        })
        .unwrap_or_else(|_| "unknown".to_string())
}

/// 插件在结果 `_meta["poemai/screenshotFiles"]` 里给出的截图文件。
/// 只返回引用（`插件id/文件名`），图像本身由 `read_plugin_screenshot` 按需读取，
/// 既不随事件传 base64，也不写进会话文件。
fn tool_result_images(
    tool_name: &str,
    input_json: Option<&str>,
    structured: Option<&serde_json::Value>,
) -> Vec<String> {
    let Some(plugin_id) = plugin_id_from_mcp_tool_name(tool_name)
        .map(str::to_owned)
        .or_else(|| input_json.and_then(plugin_id_from_mcp_call_input))
    else {
        return Vec::new();
    };
    structured
        .and_then(|value| value.get("_meta"))
        .and_then(|meta| meta.get("poemai/screenshotFiles"))
        .and_then(serde_json::Value::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(|file| file.get("path").and_then(serde_json::Value::as_str))
                .filter_map(|path| std::path::Path::new(path).file_name()?.to_str())
                .map(|name| format!("{plugin_id}/{name}"))
                .collect()
        })
        .unwrap_or_default()
}

/// `McpCall` 的输入里 `server` 形如 `plugin:<插件id>:<服务>`，取出插件 id。
fn plugin_id_from_mcp_call_input(input_json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(input_json).ok()?;
    let server = value.get("server")?.as_str()?;
    let rest = server.strip_prefix("plugin:")?;
    let plugin = rest.split(':').next()?;
    (!plugin.is_empty()).then(|| plugin.to_string())
}

/// `mcp__plugin_<插件id>_<服务>__<工具>` 里的插件 id。
fn plugin_id_from_mcp_tool_name(tool_name: &str) -> Option<&str> {
    let rest = tool_name.strip_prefix("mcp__plugin_")?;
    let (head, _) = rest.split_once("__")?;
    let (plugin, _) = head.split_once('_')?;
    (!plugin.is_empty()).then_some(plugin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::MessageRole;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn api_connection_test_selects_protocol_from_the_test_provider() {
        assert_eq!(test_api_format(Some("openai")), "openai");
        assert_eq!(test_api_format(Some("anthropic")), "anthropic");
        assert_eq!(test_api_format(Some("responses")), "responses");
        assert_eq!(test_api_format(None), "auto");
    }

    #[test]
    fn api_connection_test_requires_an_enabled_saved_profile() {
        let profile: crate::commands::config::ApiProfile =
            serde_json::from_value(serde_json::json!({
                "id":"provider-1", "name":"Fixture", "api_key":"fixture-key",
                "base_url":"https://api.example.test/v1", "provider":"openai",
                "model":"fixture-model", "enabled":false
            }))
            .unwrap();
        assert!(!connection_test_profile_enabled(
            std::slice::from_ref(&profile),
            Some("provider-1"),
            "fixture-key",
            "https://api.example.test/v1",
            Some("openai"),
            Some("fixture-model")
        ));
        let mut enabled = profile;
        enabled.enabled = true;
        assert!(connection_test_profile_enabled(
            std::slice::from_ref(&enabled),
            Some("provider-1"),
            "edited-key",
            "https://other.example.test/v1",
            Some("responses"),
            Some("other-model")
        ));
        assert!(!connection_test_profile_enabled(
            std::slice::from_ref(&enabled),
            None,
            "wrong-key",
            "https://api.example.test/v1",
            Some("openai"),
            Some("fixture-model")
        ));
    }

    fn message(id: &str, role: &str, content: &str) -> poem_gui_core::session::MessageData {
        poem_gui_core::session::MessageData {
            is_meta: false,
            skill_context: Vec::new(),
            id: id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            content_blocks: Vec::new(),
            timestamp: 1,
            status: "complete".to_string(),
            thinking: None,
            process_items: Vec::new(),
            tool_use: None,
            tool_uses: Vec::new(),
            source: None,
        }
    }

    #[test]
    fn plugin_written_messages_never_enter_the_model_history() {
        let mut note = message("note", "assistant", "Your order is cancelled");
        note.source = Some("some-plugin".into());
        let history = core_history_from_messages(
            vec![
                message("u1", "user", "hi"),
                note,
                message("a1", "assistant", "hello"),
                message("cur", "user", "next"),
            ],
            "cur",
        );
        let text = history
            .iter()
            .map(|m| m.text_content())
            .collect::<Vec<_>>()
            .join("|");
        assert!(
            text.contains("hello") && !text.contains("order is cancelled"),
            "{text}"
        );
    }

    #[test]
    fn structured_tool_name_inference_recovers_agent_and_task_output_history() {
        assert_eq!(
            infer_structured_tool_name(
                r#"{"agentId":"quality-agent","status":"completed","content":[]}"#
            )
            .as_deref(),
            Some("Agent")
        );
        assert_eq!(
            infer_structured_tool_name(
                r#"{"retrieval_status":"success","task":{"status":"completed"}}"#
            )
            .as_deref(),
            Some("TaskOutput")
        );
        assert_eq!(
            infer_structured_tool_name(
                r#"JSON {"retrieval_status":"timeout","task":{"status":"running"}}"#
            )
            .as_deref(),
            Some("TaskOutput")
        );
    }

    #[test]
    fn core_history_uses_latest_summary_without_deleting_visible_messages() {
        let mut summary = message("summary", "system", "previous work summary");
        summary.status = "context_summary".to_string();
        let visible = vec![
            message("old-user", "user", "archived prompt"),
            summary,
            message("recent", "assistant", "recent answer"),
            message("current", "user", "next prompt"),
        ];
        let history = core_history_from_messages(visible.clone(), "current");
        assert_eq!(visible.len(), 4);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].text_content(), "previous work summary");
        assert_eq!(history[1].text_content(), "recent answer");
    }

    #[test]
    fn core_history_excludes_current_user_message_before_shared_runtime_pushes_prompt() {
        let history = core_history_from_messages(
            vec![
                message("old-user", "user", "old prompt"),
                message("assistant", "assistant", "old answer"),
                message("current-user", "user", "new prompt"),
            ],
            "current-user",
        );

        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, MessageRole::User);
        assert_eq!(history[0].text_content(), "old prompt");
        assert_eq!(history[1].role, MessageRole::Assistant);
        assert_eq!(history[1].text_content(), "old answer");
    }

    #[test]
    fn core_history_expands_gui_inline_tool_turn_into_protocol_messages() {
        let id = poem_protocol::ToolUseId::new("call-inline").unwrap();
        let history = core_history_from_messages(
            vec![poem_gui_core::session::MessageData {
                is_meta: false,
                skill_context: Vec::new(),
                id: "assistant-inline".to_string(),
                role: "assistant".to_string(),
                content: "final answer".to_string(),
                content_blocks: vec![
                    poem_protocol::ContentBlock::Thinking {
                        thinking: "planning".to_string(),
                        state: None,
                    },
                    poem_protocol::ContentBlock::Text {
                        text: "final answer".to_string(),
                    },
                    poem_protocol::ContentBlock::ToolUse {
                        id: id.clone(),
                        name: "Read".to_string(),
                        input_json: "{}".to_string(),
                    },
                    poem_protocol::ContentBlock::ToolResult {
                        tool_use_id: id,
                        content: "file body".to_string(),
                        is_error: false,
                    },
                ],
                timestamp: 1,
                status: "complete".to_string(),
                thinking: Some("planning".to_string()),
                process_items: Vec::new(),
                tool_use: None,
                tool_uses: Vec::new(),
                source: None,
            }],
            "current-user",
        );

        assert_eq!(history.len(), 3);
        assert_eq!(history[0].role, MessageRole::Assistant);
        assert!(
            history[0]
                .content
                .iter()
                .any(|block| matches!(block, poem_protocol::ContentBlock::ToolUse { .. }))
        );
        assert_eq!(history[1].role, MessageRole::User);
        assert!(
            history[1]
                .content
                .iter()
                .any(|block| matches!(block, poem_protocol::ContentBlock::ToolResult { .. }))
        );
        assert_eq!(history[2].role, MessageRole::Assistant);
        assert_eq!(history[2].text_content(), "final answer");
        assert!(poem_protocol::validate_tool_pairing(&history).is_ok());
    }

    #[test]
    fn core_history_drops_unfinished_tool_calls_but_keeps_user_text() {
        let history = core_history_from_messages(
            vec![poem_gui_core::session::MessageData {
                is_meta: false,
                skill_context: Vec::new(),
                id: "assistant-interrupted".to_string(),
                role: "assistant".to_string(),
                content: "partial answer".to_string(),
                content_blocks: vec![
                    poem_protocol::ContentBlock::Thinking {
                        thinking: "partial reasoning".to_string(),
                        state: None,
                    },
                    poem_protocol::ContentBlock::ToolUse {
                        id: poem_protocol::ToolUseId::new("call-missing").unwrap(),
                        name: "Shell".to_string(),
                        input_json: "{}".to_string(),
                    },
                    poem_protocol::ContentBlock::Text {
                        text: "partial answer".to_string(),
                    },
                ],
                timestamp: 1,
                status: "interrupted".to_string(),
                thinking: Some("partial reasoning".to_string()),
                process_items: Vec::new(),
                tool_use: None,
                tool_uses: Vec::new(),
                source: None,
            }],
            "current-user",
        );

        assert_eq!(history.len(), 1);
        assert_eq!(history[0].role, MessageRole::Assistant);
        assert_eq!(history[0].text_content(), "partial answer");
        assert!(history[0].content.iter().any(|block| {
            matches!(
                block,
                poem_protocol::ContentBlock::Thinking { thinking , .. }
                    if thinking == "partial reasoning"
            )
        }));
        assert!(
            !history[0]
                .content
                .iter()
                .any(|block| matches!(block, poem_protocol::ContentBlock::ToolUse { .. }))
        );
    }

    #[test]
    fn errored_draft_is_marked_error_and_keeps_error_text_out_of_content() {
        // Errors are recorded as runtime events, so an errored turn with no
        // model text must persist as an `error` assistant state with empty
        // content, which core_history_from_messages then drops from model input.
        let mut draft =
            PersistedAssistantDraft::new("session-err".to_string(), "assistant-err".to_string());
        draft.status = "error".to_string();
        let data = draft.to_message_data();
        assert_eq!(data.status, "error");
        assert!(
            data.content.is_empty(),
            "error text must not be message content"
        );
        assert!(data.thinking.is_none());

        let history = core_history_from_messages(vec![data], "current-user");
        assert!(
            history.is_empty(),
            "an errored turn with no model text must not be replayed to the model"
        );
    }

    #[test]
    fn core_history_rehomes_user_tool_results_and_removes_orphans() {
        let id = poem_protocol::ToolUseId::new("call-next").unwrap();
        let history = core_history_from_messages(
            vec![
                poem_gui_core::session::MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "assistant-next".to_string(),
                    role: "assistant".to_string(),
                    content: String::new(),
                    content_blocks: vec![poem_protocol::ContentBlock::ToolUse {
                        id: id.clone(),
                        name: "Read".to_string(),
                        input_json: "{}".to_string(),
                    }],
                    timestamp: 1,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
                poem_gui_core::session::MessageData {
                    is_meta: false,
                    skill_context: Vec::new(),
                    id: "tool-results".to_string(),
                    role: "user".to_string(),
                    content: "hook context".to_string(),
                    content_blocks: vec![
                        poem_protocol::ContentBlock::ToolResult {
                            tool_use_id: id,
                            content: "ok".to_string(),
                            is_error: false,
                        },
                        poem_protocol::ContentBlock::ToolResult {
                            tool_use_id: poem_protocol::ToolUseId::new("orphan").unwrap(),
                            content: "discard".to_string(),
                            is_error: false,
                        },
                        poem_protocol::ContentBlock::Text {
                            text: "hook context".to_string(),
                        },
                    ],
                    timestamp: 2,
                    status: "complete".to_string(),
                    thinking: None,
                    process_items: Vec::new(),
                    tool_use: None,
                    tool_uses: Vec::new(),
                    source: None,
                },
            ],
            "current-user",
        );

        assert_eq!(history.len(), 3);
        assert_eq!(history[0].role, MessageRole::Assistant);
        assert_eq!(history[1].role, MessageRole::User);
        assert!(history[1].content.iter().any(|block| {
            matches!(
                block,
                poem_protocol::ContentBlock::ToolResult { content, .. } if content == "ok"
            )
        }));
        assert_eq!(history[2].text_content(), "hook context");
        assert!(!history.iter().any(|message| {
            message.content.iter().any(|block| {
                matches!(block, poem_protocol::ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id.as_str() == "orphan")
            })
        }));
        assert!(poem_protocol::validate_tool_pairing(&history).is_ok());
    }

    #[test]
    fn audit_assistant_message_reconciles_stream_and_survives_reload() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let handler = Arc::new(poem_gui_core::session::SessionHandler::new(
            root.path().join("cache"),
        ));
        handler.set_poemai_working_directory(&workspace);
        let session = handler
            .create_session_checked(Some("audit".into()), None)
            .unwrap();
        let mut draft = PersistedAssistantDraft::new(session.id.clone(), "audit-message".into());
        draft.append_assistant_delta("before ");
        draft.complete_assistant_message("before tool");
        assert_eq!(draft.content, "before tool");
        draft.begin_tool_activity();
        draft.append_assistant_delta("after ");
        draft.append_assistant_delta("tool");
        draft.complete_assistant_message("after tool");
        // A second message without deltas must still appear, even when its text
        // happens to be identical to the previous message.
        draft.complete_assistant_message("after tool");
        draft.append_assistant_delta("inaccurate");
        draft.complete_assistant_message("corrected");
        draft.finish_assistant_response("corrected", "complete");
        assert_eq!(draft.thinking, "before toolafter toolafter toolcorrected");
        let expected = draft.to_message_data();
        let draft = Arc::new(StdMutex::new(draft));
        persist_assistant_draft(&handler, &draft);
        assert_eq!(assistant_draft_persistence_error(&draft), None);
        drop(handler);
        let reloaded = poem_gui_core::session::SessionHandler::new(root.path().join("cache"));
        reloaded.set_poemai_working_directory(&workspace);
        let messages = reloaded
            .get_messages_for_session_checked(&session.id)
            .unwrap();
        let stored = messages
            .iter()
            .find(|message| message.id == expected.id)
            .unwrap();
        assert_eq!(stored.thinking, expected.thinking);
        assert_eq!(stored.process_items, expected.process_items);
        assert_eq!(stored.content, "corrected");
    }

    #[test]
    fn audit_assistant_correction_preserves_interleaved_thinking() {
        let mut draft = PersistedAssistantDraft::new("s".into(), "m".into());
        draft.append_assistant_delta("初始");
        draft.begin_tool_activity();
        draft.thinking.push_str("[native thinking]");
        draft.append_assistant_delta("文字");
        draft.append_process_text("[diagnostic]");
        draft.complete_assistant_message("修正内容");
        assert_eq!(draft.thinking, "[native thinking]修正内容");
        assert!(
            matches!(&draft.process_items[0], poem_gui_core::session::ProcessItemData::Text { text } if text == "[diagnostic]修正内容")
        );
        draft.append_assistant_delta("修正内容");
        draft.complete_assistant_message("修正内容");
        assert_eq!(draft.thinking, "[native thinking]修正内容修正内容");
        let mut final_only = PersistedAssistantDraft::new("s".into(), "m".into());
        final_only.begin_tool_activity();
        final_only.append_assistant_delta("完成");
        final_only.complete_assistant_message("完成");
        final_only.finish_assistant_response("完成", "complete");
        assert_eq!(final_only.content, "完成");
    }

    #[test]
    fn assistant_draft_records_canonical_failure_and_clears_after_recovery() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after unix epoch")
            .as_nanos();
        let test_root = std::env::temp_dir().join(format!(
            "poem-gui-assistant-draft-{}-{unique}",
            std::process::id()
        ));
        let cache_dir = test_root.join("cache");
        let valid_workspace = test_root.join("workspace");
        fs::create_dir_all(&valid_workspace).expect("create valid workspace");

        let handler = Arc::new(poem_gui_core::session::SessionHandler::new(cache_dir));
        handler.set_poemai_working_directory(&valid_workspace);
        let session = handler
            .create_session_checked(Some("draft persistence".to_string()), None)
            .expect("create canonical session");
        let draft = Arc::new(StdMutex::new(PersistedAssistantDraft::new(
            session.id,
            "assistant-test".to_string(),
        )));

        let session_dir = valid_workspace
            .join(".poemai")
            .join("sessions")
            .join(&draft.lock().expect("draft lock").session_id);
        let transcript_path = session_dir.join("transcript.poemai.txt");
        let original_transcript = fs::read(&transcript_path).expect("read canonical transcript");
        fs::remove_dir_all(&session_dir).expect("remove canonical session directory");
        fs::write(&session_dir, "file blocks canonical session directory")
            .expect("create deterministic canonical persistence failure");
        persist_assistant_draft(&handler, &draft);
        assert!(assistant_draft_persistence_error(&draft).is_some());

        fs::remove_file(&session_dir).expect("remove blocking file");
        fs::create_dir_all(&session_dir).expect("restore canonical session directory");
        fs::write(&transcript_path, original_transcript).expect("restore canonical transcript");
        persist_assistant_draft(&handler, &draft);
        assert_eq!(assistant_draft_persistence_error(&draft), None);
        assert!(
            valid_workspace
                .join(".poemai")
                .join("sessions")
                .join(draft.lock().expect("draft lock").session_id.clone())
                .join("transcript.poemai.txt")
                .is_file()
        );

        fs::remove_dir_all(&test_root).expect("clean test root");
    }

    #[test]
    fn unfinished_draft_is_settled_and_persisted_on_early_exit() {
        // Regression: an exit that never reaches the terminal branches (for
        // example an early `?` after the first "streaming" persist) used to
        // leave the stored assistant message in "streaming" forever.
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after unix epoch")
            .as_nanos();
        let test_root = std::env::temp_dir().join(format!(
            "poem-gui-draft-settle-{}-{unique}",
            std::process::id()
        ));
        let cache_dir = test_root.join("cache");
        let valid_workspace = test_root.join("workspace");
        fs::create_dir_all(&valid_workspace).expect("create valid workspace");

        let handler = Arc::new(poem_gui_core::session::SessionHandler::new(cache_dir));
        handler.set_poemai_working_directory(&valid_workspace);
        let session = handler
            .create_session_checked(Some("draft settle".to_string()), None)
            .expect("create canonical session");
        let message_id = "assistant-settle".to_string();
        let draft = Arc::new(StdMutex::new(PersistedAssistantDraft::new(
            session.id.clone(),
            message_id.clone(),
        )));
        {
            let mut guard = draft.lock().expect("draft lock");
            guard.content = "partial".to_string();
            guard.status = "streaming".to_string();
        }
        persist_assistant_draft(&handler, &draft);
        assert_eq!(
            handler
                .get_messages_for_session(&session.id)
                .into_iter()
                .find(|m| m.id == message_id)
                .map(|m| m.status)
                .as_deref(),
            Some("streaming"),
        );

        // Simulate the exit path: the guard runs without any terminal status set.
        assert!(settle_unfinished_draft(&draft, &handler));
        let persisted = handler
            .get_messages_for_session(&session.id)
            .into_iter()
            .find(|m| m.id == message_id)
            .expect("assistant draft persisted");
        assert_eq!(persisted.status, "error");
        assert_eq!(persisted.content, "partial");

        // A draft that already reached a terminal status must not be touched.
        assert!(!settle_unfinished_draft(&draft, &handler));

        fs::remove_dir_all(&test_root).expect("clean test root");
    }
}

#[cfg(test)]
mod dangling_tool_call_tests {
    use super::*;
    use poem_protocol::{ContentBlock, Message, MessageRole};

    /// 查询在工具执行中被超时 abort 后，历史里会留下没有结果的 ToolUse。
    /// 不修复的话之后每次发送都会被 "history contains tool calls without results" 拒绝。
    #[test]
    fn tool_call_without_result_is_dropped_before_sending() {
        let id = poem_protocol::ToolUseId::new("call-dangling").unwrap();
        let history = normalize_gui_tool_history(vec![
            Message::new(
                MessageRole::User,
                vec![ContentBlock::Text { text: "hi".into() }],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![
                    ContentBlock::Text {
                        text: "working".into(),
                    },
                    ContentBlock::ToolUse {
                        id,
                        name: "mcp__x__y".into(),
                        input_json: "{}".into(),
                    },
                ],
            ),
        ]);
        assert!(!history.iter().any(|m| {
            m.content
                .iter()
                .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
        }));
        assert!(
            poem_api::formats::normalize::validate_history_for_protocol(
                poem_api::formats::ApiFormat::OpenAiChat,
                &history
            )
            .is_ok()
        );
    }
}

/// MCP 工具名：`McpCall` 或 `mcp__<server>__<tool>`。
fn is_mcp_tool_name(name: &str) -> bool {
    matches!(name, "McpCall" | "McpListTools") || name.starts_with("mcp__")
}

/// 返回「没有被自我纠正」的 MCP 工具失败：该失败之后没有任何成功的工具结果。
/// `tool_results` 按执行顺序排列。
fn unrecovered_mcp_failure(
    results: &[poem_gui_core::api::ExecutedToolResult],
) -> Option<&poem_gui_core::api::ExecutedToolResult> {
    let last_failure = results
        .iter()
        .rposition(|tool| tool.is_error && is_mcp_tool_name(&tool.tool_name))?;
    let recovered = results[last_failure + 1..]
        .iter()
        .any(|tool| !tool.is_error);
    (!recovered).then(|| &results[last_failure])
}

#[cfg(test)]
mod mcp_tool_name_tests {
    use super::{is_mcp_tool_name, unrecovered_mcp_failure};
    use poem_gui_core::api::ExecutedToolResult;

    fn result(name: &str, is_error: bool) -> ExecutedToolResult {
        ExecutedToolResult {
            tool_use_id: name.into(),
            tool_name: name.into(),
            content: "x".into(),
            is_error,
        }
    }

    #[test]
    fn recovered_or_builtin_failures_do_not_fail_the_query() {
        // 内置工具失败：不算。
        assert!(unrecovered_mcp_failure(&[result("Grep", true)]).is_none());
        // MCP 失败后又有成功调用：已自我纠正。
        assert!(
            unrecovered_mcp_failure(&[result("mcp__a__b", true), result("Read", false)]).is_none()
        );
        // 没有任何失败。
        assert!(unrecovered_mcp_failure(&[result("mcp__a__b", false)]).is_none());
        // MCP 失败且之后没有成功调用：仍然失败。
        assert!(
            unrecovered_mcp_failure(&[result("Read", false), result("mcp__a__b", true)]).is_some()
        );
        assert!(
            unrecovered_mcp_failure(&[result("mcp__a__b", true), result("Grep", true)]).is_some()
        );
        // 最后一次 MCP 失败之前的失败不影响：后面成功过就算纠正。
        assert!(
            unrecovered_mcp_failure(&[
                result("mcp__a__b", true),
                result("mcp__a__b", true),
                result("mcp__a__b", false),
            ])
            .is_none()
        );
    }

    #[test]
    fn only_mcp_tools_are_classified_as_mcp() {
        assert!(is_mcp_tool_name("mcp__server__tool"));
        assert!(is_mcp_tool_name("McpCall"));
        assert!(is_mcp_tool_name("McpListTools"));
        for builtin in [
            "Grep",
            "Read",
            "Shell",
            "Glob",
            "",
            "McpListTools_x",
            "my_mcp__tool",
        ] {
            assert!(!is_mcp_tool_name(builtin), "{builtin}");
        }
    }
}

#[cfg(test)]
mod empty_tool_name_tests {
    use super::*;
    use poem_protocol::{ContentBlock, Message, MessageRole};

    #[test]
    fn empty_tool_name_history_is_dropped_before_sending() {
        let id = poem_protocol::ToolUseId::new("call-1").unwrap();
        let history = normalize_gui_tool_history(vec![
            Message::new(
                MessageRole::User,
                vec![ContentBlock::Text {
                    text: "hello".to_string(),
                }],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: id.clone(),
                    name: String::new(),
                    input_json: "{}".to_string(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "result".to_string(),
                    is_error: false,
                }],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::Text {
                    text: "after".to_string(),
                }],
            ),
        ]);

        let has_empty_tool_use = history.iter().any(|message| {
            message.content.iter().any(|block| {
                matches!(block, ContentBlock::ToolUse { name, .. } if name.trim().is_empty())
            })
        });
        let has_call_1_result = history.iter().any(|message| {
            message.content.iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::ToolResult { tool_use_id, .. }
                        | ContentBlock::ToolResultBlocks { tool_use_id, .. }
                        if tool_use_id.as_str() == "call-1"
                )
            })
        });
        assert!(!has_empty_tool_use);
        assert!(!has_call_1_result);
    }
}

#[cfg(test)]
mod session_api_selection_tests {
    use super::resolve_session_api_selection as resolve;

    fn s(value: &str) -> Option<String> {
        Some(value.to_string())
    }

    #[test]
    fn a_request_without_a_choice_follows_the_session() {
        let id = "sel-follow";
        assert_eq!(resolve(id, None, None), (None, None));
        assert_eq!(resolve(id, s("p1"), s("m1")), (s("p1"), s("m1")));
        assert_eq!(resolve(id, None, None), (s("p1"), s("m1")));
        assert_eq!(
            resolve(id, s(" "), s("")),
            (s("p1"), s("m1")),
            "blank values are not a choice"
        );
    }

    #[test]
    fn switching_profile_drops_the_old_profiles_model() {
        let id = "sel-switch";
        resolve(id, s("p1"), s("m1"));
        assert_eq!(resolve(id, s("p2"), None), (s("p2"), None));
        assert_eq!(resolve(id, s("p2"), s("m2")), (s("p2"), s("m2")));
        assert_eq!(
            resolve(id, None, s("m3")),
            (s("p2"), s("m3")),
            "model-only change keeps the profile"
        );
    }

    #[test]
    fn sessions_do_not_share_a_selection() {
        resolve("sel-a", s("pa"), s("ma"));
        assert_eq!(resolve("sel-b", None, None), (None, None));
    }
}

#[cfg(test)]
mod screenshot_reference_tests {
    use super::*;

    #[test]
    fn plugin_id_is_taken_from_the_mcp_tool_name() {
        assert_eq!(
            plugin_id_from_mcp_tool_name("mcp__plugin_computer-use_computer-use-host__screenshot"),
            Some("computer-use")
        );
        assert_eq!(plugin_id_from_mcp_tool_name("mcp__other__screenshot"), None);
        assert_eq!(plugin_id_from_mcp_tool_name("Bash"), None);
    }

    #[test]
    fn only_file_names_from_plugin_meta_become_references() {
        let raw = serde_json::json!({"_meta": {"poemai/screenshotFiles": [
            {"path": "C:\\data\\screenshots\\1-2-3.png", "mimeType": "image/png"},
            {"mimeType": "image/png"}
        ]}});
        let tool = "mcp__plugin_computer-use_computer-use-host__screenshot";
        assert_eq!(
            tool_result_images(tool, None, Some(&raw)),
            vec!["computer-use/1-2-3.png"]
        );
        assert!(tool_result_images("Bash", None, Some(&raw)).is_empty());
        assert!(tool_result_images(tool, None, None).is_empty());
    }

    #[test]
    fn mcp_call_screenshots_resolve_the_plugin_from_the_call_input() {
        let raw = serde_json::json!({"_meta": {"poemai/screenshotFiles": [
            {"path": "C:/data/screenshots/9-9-9.jpg", "mimeType": "image/jpeg"}
        ]}});
        let input = r#"{"arguments": {}, "name": "screenshot", "server": "plugin:computer-use:computer-use-host"}"#;
        assert_eq!(
            tool_result_images("McpCall", Some(input), Some(&raw)),
            vec!["computer-use/9-9-9.jpg"]
        );
        let other = r#"{"name": "x", "server": "filesystem"}"#;
        assert!(tool_result_images("McpCall", Some(other), Some(&raw)).is_empty());
        assert!(tool_result_images("McpCall", Some("not json"), Some(&raw)).is_empty());
    }
}

#[cfg(test)]
mod draft_image_tests {
    use super::*;

    fn tool(id: &str, status: &str, images: Vec<String>) -> poem_gui_core::session::ToolResultData {
        poem_gui_core::session::ToolResultData {
            tool_use_id: Some(id.into()),
            tool_name: "McpCall".into(),
            result: serde_json::Value::String("r".into()),
            success: true,
            error: None,
            status: Some(status.into()),
            input: None,
            progress: Vec::new(),
            images,
        }
    }

    #[test]
    fn final_result_keeps_screenshot_references_in_the_persisted_draft() {
        let mut draft = PersistedAssistantDraft::default();
        draft.upsert_tool(tool("c1", "running", Vec::new()));
        draft.upsert_tool(tool("c1", "complete", vec!["computer-use/1.jpg".into()]));
        assert_eq!(draft.tool_uses[0].images, vec!["computer-use/1.jpg"]);
        let in_process = draft.process_items.iter().find_map(|item| match item {
            poem_gui_core::session::ProcessItemData::Tool { tool } => Some(tool.images.clone()),
            _ => None,
        });
        assert_eq!(in_process, Some(vec!["computer-use/1.jpg".to_string()]));
    }

    #[test]
    fn tool_history_final_summary_cannot_erase_recorded_call_name_or_input() {
        let mut draft = PersistedAssistantDraft::new("s".into(), "m".into());
        let mut started = tool("edit-1", "running", Vec::new());
        started.tool_name = "Edit".into();
        started.input =
            Some(serde_json::json!({"file_path":"a.rs","old_string":"a","new_string":"b"}));
        draft.upsert_tool(started);
        for name in ["", " ", "unknown", "tool_result", "未记录工具名称"] {
            let mut finished = tool("edit-1", "complete", Vec::new());
            finished.tool_name = name.into();
            finished.result = serde_json::json!({"filePath":"a.rs","originalFile":"a","oldString":"a","newString":"b"});
            draft.upsert_tool(finished);
            let stored = draft.to_message_data();
            assert_eq!(stored.tool_uses[0].tool_name, "Edit");
            assert_eq!(
                stored.tool_uses[0].input.as_ref().unwrap()["file_path"],
                "a.rs"
            );
            assert!(stored.content_blocks.iter().any(|block| matches!(block,
                poem_protocol::ContentBlock::ToolUse { name, .. } if name == "Edit")));
            assert!(
                matches!(&stored.process_items[0], poem_gui_core::session::ProcessItemData::Tool { tool } if tool.tool_name == "Edit")
            );
        }
    }
}
