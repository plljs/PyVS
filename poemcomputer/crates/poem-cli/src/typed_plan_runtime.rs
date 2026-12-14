use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::{SessionId, ToolUse, ToolUseId};
use poem_session::{
    FileSessionStore, SessionEventLog, WorkflowContinuationAction,
    execute_workflow_continuation_action, load_workflow_continuation_projection,
    record_workflow_continuation_resume_result,
};
use poem_tools::{
    McpPaginationDescriptor, McpPaginationPage, ToolExecution, ToolExecutionControl, ToolRegistry,
};
use poem_workflow::{
    PlanIr, TaskContinuation, TaskDef, TaskExecutionControl as WorkflowTaskExecutionControl,
    TaskExecutionOutcome, TypedPlanEngine, TypedPlanExecutor, WorkflowCancellationToken,
    WorkflowCheckpoint, WorkflowCheckpointSink, WorkflowError, WorkflowResult, WorkflowState,
    WorkflowStatus,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const PLAN_DOCUMENT_VERSION: u32 = 1;
const MAX_PLAN_FILE_BYTES: u64 = 2 * 1024 * 1024;
const READ_CURSOR_KIND: &str = "read-page-v1";
const READ_CURSOR_PAGE_LINES: usize = 128;
const MAX_READ_CURSOR_LINES: usize = 8192;
const MCP_CURSOR_KIND: &str = "mcp-page-v1";
const MCP_PAGE_EVENT_KIND: &str = "workflow_mcp_page_confirmed";
const MAX_MCP_PAGES: usize = 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadContinuationCursor {
    kind: String,
    task_id: String,
    request_fingerprint: String,
    original_offset: usize,
    requested_limit: usize,
    next_offset: usize,
    page_lines: usize,
    prefix_sha256: String,
    file_path: String,
    file_version: String,
    total_lines: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpContinuationCursor {
    kind: String,
    task_id: String,
    request_fingerprint: String,
    descriptor_fingerprint: String,
    permission_snapshot_digest: String,
    server_name: String,
    remote_tool_name: String,
    connection_fingerprint: String,
    generation: u64,
    opaque_cursor: String,
    page_ledger_sequence: u64,
    confirmed_page_count: usize,
    confirmed_page_chain_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpPageLedgerPayload {
    task_id: String,
    request_fingerprint: String,
    descriptor_fingerprint: String,
    page_index: usize,
    input_cursor_sha256: String,
    next_opaque_cursor: Option<String>,
    page_output: String,
    page_sha256: String,
    previous_page_chain_sha256: String,
    page_chain_sha256: String,
}

#[derive(Debug, Clone)]
struct McpPageLedger {
    event_log: SessionEventLog,
}

#[derive(Debug, Clone)]
struct McpPageLedgerState {
    pages: Vec<String>,
    last_event_sequence: u64,
    page_chain_sha256: String,
}

#[derive(Debug)]
struct ReadPage {
    file_path: String,
    file_version: String,
    content: String,
    line_count: usize,
    start_line: usize,
    total_lines: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanDocument {
    version: u32,
    plan: PlanIr,
}

#[derive(Debug, Serialize)]
struct PlanExecutionReport {
    version: u32,
    session_id: String,
    workflow_id: String,
    status: WorkflowStatus,
    output: serde_json::Value,
    tasks: BTreeMap<String, poem_workflow::TaskResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredWorkflowCheckpoint {
    document_version: u32,
    checkpoint: WorkflowCheckpoint,
}

#[derive(Debug, Clone)]
struct SessionWorkflowCheckpointRepository {
    event_log: SessionEventLog,
    document_version: u32,
}

impl SessionWorkflowCheckpointRepository {
    fn new(context: &CliContext, session_id: &SessionId, document_version: u32) -> Self {
        let session_store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
                .join("sessions"),
        );
        Self {
            event_log: SessionEventLog::new(session_store.event_log_path(session_id)),
            document_version,
        }
    }

    fn load_latest(
        context: &CliContext,
        session_id: &SessionId,
    ) -> Result<StoredWorkflowCheckpoint, CliError> {
        let repository = Self::new(context, session_id, PLAN_DOCUMENT_VERSION);
        let events =
            repository
                .event_log
                .load_verified()
                .map_err(|error| CliError::SessionError {
                    reason: t_with_params(
                        "typedPlanRuntime.verifyCheckpointLogFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
        let event = events
            .iter()
            .rev()
            .find(|event| event.kind == "workflow_checkpoint_saved")
            .ok_or_else(|| CliError::SessionError {
                reason: t_with_params(
                    "typedPlanRuntime.sessionNoWorkflowCheckpoint",
                    &[("session_id", session_id.as_str())],
                ),
            })?;
        let stored: StoredWorkflowCheckpoint = serde_json::from_value(event.payload.clone())
            .map_err(|error| CliError::SessionError {
                reason: t_with_params(
                    "typedPlanRuntime.checkpointPayloadCorrupted",
                    &[("error", &error.to_string())],
                ),
            })?;
        if !stored.checkpoint.continuations.is_empty() {
            let projection =
                poem_session::project_workflow_continuations(&events).map_err(|error| {
                    CliError::SessionError {
                        reason: t_with_params(
                            "typedPlanRuntime.restoreWorkflowProjectionFailed",
                            &[("error", &error.to_string())],
                        ),
                    }
                })?;
            for task_id in stored.checkpoint.continuations.keys() {
                if !projection
                    .active
                    .iter()
                    .any(|item| item.task_id == task_id.as_str())
                {
                    return Err(CliError::SessionError {
                        reason: t_with_params(
                            "typedPlanRuntime.workflowContinuationCancelled",
                            &[("task_id", task_id.as_str())],
                        ),
                    });
                }
            }
        }
        Ok(stored)
    }
}

impl WorkflowCheckpointSink for SessionWorkflowCheckpointRepository {
    fn persist(&self, checkpoint: &WorkflowCheckpoint) -> WorkflowResult<()> {
        let payload = serde_json::to_value(StoredWorkflowCheckpoint {
            document_version: self.document_version,
            checkpoint: checkpoint.clone(),
        })?;
        self.event_log
            .append("workflow_checkpoint_saved", payload)
            .map(|_| ())
            .map_err(|error| WorkflowError::TaskFailed(error.to_string()))
    }
}

impl McpPageLedger {
    fn new(event_log: SessionEventLog) -> Self {
        Self { event_log }
    }

    fn load_state(
        &self,
        task: &TaskDef,
        request_fingerprint: &str,
        descriptor_fingerprint: &str,
        through_sequence: Option<u64>,
    ) -> WorkflowResult<McpPageLedgerState> {
        let mut pages = Vec::new();
        let mut previous_chain = String::new();
        let mut last_event_sequence = 0;
        for event in self
            .event_log
            .load_verified()
            .map_err(|error| WorkflowError::TaskFailed(error.to_string()))?
        {
            if through_sequence.is_some_and(|sequence| event.sequence > sequence)
                || event.kind != MCP_PAGE_EVENT_KIND
            {
                continue;
            }
            let payload: McpPageLedgerPayload = serde_json::from_value(event.payload.clone())
                .map_err(|error| {
                    WorkflowError::InvalidWorkflow(t_with_params(
                        "cli.typedPlanRuntime.mcpLedgerEventInvalid",
                        &[
                            ("sequence", &event.sequence.to_string()),
                            ("error", &error.to_string()),
                        ],
                    ))
                })?;
            if payload.task_id != task.id.as_str()
                || payload.request_fingerprint != request_fingerprint
                || payload.descriptor_fingerprint != descriptor_fingerprint
            {
                continue;
            }
            validate_mcp_page_payload(&payload, pages.len(), &previous_chain)?;
            previous_chain = payload.page_chain_sha256;
            pages.push(payload.page_output);
            last_event_sequence = event.sequence;
        }
        Ok(McpPageLedgerState {
            pages,
            last_event_sequence,
            page_chain_sha256: previous_chain,
        })
    }

    fn find_confirmed_page(
        &self,
        task: &TaskDef,
        request_fingerprint: &str,
        descriptor_fingerprint: &str,
        page_index: usize,
        input_cursor: Option<&str>,
        previous_page_chain_sha256: &str,
    ) -> WorkflowResult<Option<(u64, McpPageLedgerPayload)>> {
        let input_cursor_sha256 = opaque_cursor_sha256(input_cursor);
        for event in self
            .event_log
            .load_verified()
            .map_err(|error| WorkflowError::TaskFailed(error.to_string()))?
            .into_iter()
            .rev()
        {
            if event.kind != MCP_PAGE_EVENT_KIND {
                continue;
            }
            let payload: McpPageLedgerPayload = serde_json::from_value(event.payload.clone())
                .map_err(|error| {
                    WorkflowError::InvalidWorkflow(t_with_params(
                        "cli.typedPlanRuntime.mcpLedgerEventInvalid",
                        &[
                            ("sequence", &event.sequence.to_string()),
                            ("error", &error.to_string()),
                        ],
                    ))
                })?;
            if payload.task_id == task.id.as_str()
                && payload.request_fingerprint == request_fingerprint
                && payload.descriptor_fingerprint == descriptor_fingerprint
                && payload.page_index == page_index
                && payload.input_cursor_sha256 == input_cursor_sha256
                && payload.previous_page_chain_sha256 == previous_page_chain_sha256
            {
                validate_mcp_page_payload(&payload, page_index, previous_page_chain_sha256)?;
                return Ok(Some((event.sequence, payload)));
            }
        }
        Ok(None)
    }

    fn append_confirmed_page(
        &self,
        task: &TaskDef,
        request_fingerprint: &str,
        descriptor_fingerprint: &str,
        page_index: usize,
        input_cursor: Option<&str>,
        next_opaque_cursor: Option<String>,
        page_output: String,
        previous_page_chain_sha256: &str,
    ) -> WorkflowResult<(u64, McpPageLedgerPayload)> {
        let page_sha256 = sha256_bytes_hex(page_output.as_bytes());
        let input_cursor_sha256 = opaque_cursor_sha256(input_cursor);
        let page_chain_sha256 = mcp_page_chain_sha256(
            previous_page_chain_sha256,
            page_index,
            &input_cursor_sha256,
            next_opaque_cursor.as_deref(),
            &page_sha256,
        );
        let payload = McpPageLedgerPayload {
            task_id: task.id.as_str().to_string(),
            request_fingerprint: request_fingerprint.to_string(),
            descriptor_fingerprint: descriptor_fingerprint.to_string(),
            page_index,
            input_cursor_sha256,
            next_opaque_cursor,
            page_output,
            page_sha256,
            previous_page_chain_sha256: previous_page_chain_sha256.to_string(),
            page_chain_sha256,
        };
        let event = self
            .event_log
            .append(MCP_PAGE_EVENT_KIND, serde_json::to_value(&payload)?)
            .map_err(|error| WorkflowError::TaskFailed(error.to_string()))?;
        Ok((event.sequence, payload))
    }
}

fn validate_mcp_page_payload(
    payload: &McpPageLedgerPayload,
    expected_page_index: usize,
    previous_page_chain_sha256: &str,
) -> WorkflowResult<()> {
    let expected_page_sha256 = sha256_bytes_hex(payload.page_output.as_bytes());
    let expected_chain = mcp_page_chain_sha256(
        previous_page_chain_sha256,
        expected_page_index,
        &payload.input_cursor_sha256,
        payload.next_opaque_cursor.as_deref(),
        &expected_page_sha256,
    );
    if payload.page_index != expected_page_index
        || payload.previous_page_chain_sha256 != previous_page_chain_sha256
        || payload.page_sha256 != expected_page_sha256
        || payload.page_chain_sha256 != expected_chain
    {
        return Err(WorkflowError::InvalidWorkflow(t(
            "cli.typedPlanRuntime.mcpLedgerChainInvalid",
        )));
    }
    Ok(())
}

fn opaque_cursor_sha256(cursor: Option<&str>) -> String {
    sha256_bytes_hex(cursor.unwrap_or_default().as_bytes())
}

fn mcp_page_chain_sha256(
    previous_chain: &str,
    page_index: usize,
    input_cursor_sha256: &str,
    next_opaque_cursor: Option<&str>,
    page_sha256: &str,
) -> String {
    let material = serde_json::json!({
        "previous_chain": previous_chain,
        "page_index": page_index,
        "input_cursor_sha256": input_cursor_sha256,
        "next_cursor_sha256": opaque_cursor_sha256(next_opaque_cursor),
        "page_sha256": page_sha256,
    });
    sha256_bytes_hex(&serde_json::to_vec(&canonical_json(&material)).unwrap_or_default())
}

struct CliTypedPlanExecutor {
    registry: Arc<ToolRegistry>,
    control: ToolExecutionControl,
    sequence: AtomicU64,
    mcp_page_ledger: Option<McpPageLedger>,
}

/// Non-interactive plans may waive prompts only for an explicit whole-tool local
/// allow rule. Argument-specific/ask/deny policies need the interactive pipeline.
fn authorize_configured_read_only_mcp_tools(context: &CliContext, registry: &mut ToolRegistry) {
    let permissions = &context.runtime_config.project.permissions;
    if !permissions.deny.is_empty() || !permissions.ask.is_empty() {
        return;
    }
    let names: Vec<String> = registry
        .tool_names()
        .into_iter()
        .filter(|name| {
            name.starts_with("mcp__") && permissions.allow.iter().any(|rule| rule == name)
        })
        .map(str::to_string)
        .collect();
    for name in names {
        registry.authorize_read_only_mcp_tool(&name);
    }
}

impl CliTypedPlanExecutor {
    fn new(registry: ToolRegistry) -> Self {
        Self {
            registry: Arc::new(registry),
            control: ToolExecutionControl::new(),
            sequence: AtomicU64::new(1),
            mcp_page_ledger: None,
        }
    }

    fn with_mcp_page_ledger(mut self, event_log: SessionEventLog) -> Self {
        self.mcp_page_ledger = Some(McpPageLedger::new(event_log));
        self
    }

    fn next_tool_use(&self, name: &str, arguments: serde_json::Value) -> WorkflowResult<ToolUse> {
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        let tool_use_id = ToolUseId::new(format!("typed-plan-{sequence}"))
            .map_err(|error| WorkflowError::InvalidWorkflow(error.to_string()))?;
        ToolUse::new(tool_use_id, name, serde_json::to_string(&arguments)?)
            .map_err(|error| WorkflowError::InvalidWorkflow(error.to_string()))
    }

    fn dispatch_tool_use(&self, tool_use: ToolUse) -> WorkflowResult<serde_json::Value> {
        if self.control.is_cancelled() {
            return Err(WorkflowError::Cancelled);
        }
        if self.registry.requires_permission(&tool_use) {
            return Err(WorkflowError::TaskFailed(t_with_params(
                "cli.typedPlanRuntime.toolNeedsPermission",
                &[("tool", &tool_use.name)],
            )));
        }
        let execution = self
            .registry
            .execute_with_control(&tool_use, &self.control)
            .map_err(|error| WorkflowError::TaskFailed(error.to_string()))?;
        tool_execution_value(execution)
    }

    fn dispatch_read_page(&self, tool_use: ToolUse) -> WorkflowResult<ReadPage> {
        if self.control.is_cancelled() {
            return Err(WorkflowError::Cancelled);
        }
        if self.registry.requires_permission(&tool_use) {
            return Err(WorkflowError::TaskFailed(t_with_params(
                "cli.typedPlanRuntime.toolNeedsPermission",
                &[("tool", &tool_use.name)],
            )));
        }
        let control = self.control.clone().with_read_unchanged_cache_suppressed();
        let execution = self
            .registry
            .execute_with_control(&tool_use, &control)
            .map_err(|error| WorkflowError::TaskFailed(error.to_string()))?;
        parse_read_page(&tool_execution_value(execution)?)
    }

    async fn dispatch_mcp_page(
        &self,
        tool_use: ToolUse,
        opaque_cursor: Option<&str>,
    ) -> WorkflowResult<McpPaginationPage> {
        if self.control.is_cancelled() {
            return Err(WorkflowError::Cancelled);
        }
        if self.registry.requires_permission(&tool_use) {
            return Err(WorkflowError::TaskFailed(t_with_params(
                "cli.typedPlanRuntime.toolNeedsPermission",
                &[("tool", &tool_use.name)],
            )));
        }
        self.registry
            .execute_mcp_pagination_page_with_control_async(&tool_use, opaque_cursor, &self.control)
            .await
            .map_err(|error| WorkflowError::TaskFailed(error.to_string()))
    }

    fn mcp_pagination_descriptor(
        &self,
        name: &str,
        arguments: &serde_json::Value,
    ) -> Option<McpPaginationDescriptor> {
        let tool_use_id = ToolUseId::new("typed-plan-mcp-pagination-preflight").ok()?;
        let tool_use = ToolUse::new(tool_use_id, name, arguments.to_string()).ok()?;
        self.registry.mcp_pagination_descriptor(&tool_use)
    }

    fn is_safe_read_only_call(&self, name: &str, arguments: &serde_json::Value) -> bool {
        let Ok(tool_use_id) = ToolUseId::new("typed-plan-preflight") else {
            return false;
        };
        let Ok(tool_use) = ToolUse::new(tool_use_id, name, arguments.to_string()) else {
            return false;
        };
        self.registry.is_safe_read_only(&tool_use)
    }

    fn continuation_for_read_only_boundary(
        task: &TaskDef,
        tool_name: &str,
    ) -> WorkflowResult<TaskContinuation> {
        TaskContinuation::new(
            format!(
                "cli.typed-plan.read-only.{}.{}",
                task.id.as_str(),
                tool_name
            ),
            serde_json::json!({
                "kind": "read-only-tool-boundary",
                "task_id": task.id.as_str(),
                "tool_name": tool_name,
            }),
        )
    }

    async fn execute_paged_read_with_control(
        &self,
        task: &TaskDef,
        arguments: serde_json::Value,
        control: WorkflowTaskExecutionControl,
    ) -> WorkflowResult<Option<TaskExecutionOutcome>> {
        let Some((original_offset, requested_limit)) = paged_read_request(&arguments) else {
            return Ok(None);
        };
        let fingerprint = json_sha256(&arguments)?;
        let resume_cursor = if let Some(continuation) = control.resume_continuation() {
            parse_read_cursor(continuation, task, &fingerprint)?
        } else {
            None
        };

        let mut next_offset = original_offset;
        let mut hasher = Sha256::new();
        let mut output_parts = Vec::new();
        let mut returned_lines = 0usize;
        let mut file_path = resume_cursor
            .as_ref()
            .map(|cursor| cursor.file_path.clone());
        let mut file_version = resume_cursor
            .as_ref()
            .map(|cursor| cursor.file_version.clone());
        let mut total_lines = resume_cursor.as_ref().map(|cursor| cursor.total_lines);
        let replay_until = resume_cursor
            .as_ref()
            .map(|cursor| cursor.next_offset)
            .unwrap_or(original_offset);
        let requested_end = original_offset.saturating_add(requested_limit);

        while next_offset < requested_end {
            let page_limit = requested_end
                .saturating_sub(next_offset)
                .min(READ_CURSOR_PAGE_LINES);
            let page_arguments = read_page_arguments(&arguments, next_offset, page_limit)?;
            let page = self.dispatch_read_page(self.next_tool_use("Read", page_arguments)?)?;
            validate_read_page(
                &page,
                next_offset,
                file_path.as_deref(),
                file_version.as_deref(),
                total_lines,
            )?;
            file_path.get_or_insert_with(|| page.file_path.clone());
            file_version.get_or_insert_with(|| page.file_version.clone());
            total_lines.get_or_insert(page.total_lines);
            hash_read_part(&mut hasher, &page.content);
            returned_lines = returned_lines.saturating_add(page.line_count);
            output_parts.push(page.content);
            next_offset = next_offset.saturating_add(page.line_count);

            if page.line_count < page_limit || next_offset >= requested_end {
                break;
            }
            if next_offset <= replay_until {
                if next_offset == replay_until
                    && resume_cursor.as_ref().is_some_and(|cursor| {
                        sha256_digest_hex(hasher.clone()) != cursor.prefix_sha256
                    })
                {
                    return Err(WorkflowError::TaskFailed(t(
                        "cli.typedPlanRuntime.readContinuationPrefixChanged",
                    )));
                }
                continue;
            }
            if control.is_preemption_requested() {
                let cursor = ReadContinuationCursor {
                    kind: READ_CURSOR_KIND.to_string(),
                    task_id: task.id.as_str().to_string(),
                    request_fingerprint: fingerprint,
                    original_offset,
                    requested_limit,
                    next_offset,
                    page_lines: READ_CURSOR_PAGE_LINES,
                    prefix_sha256: sha256_digest_hex(hasher.clone()),
                    file_path: file_path.unwrap_or_default(),
                    file_version: file_version.unwrap_or_default(),
                    total_lines: total_lines.unwrap_or_default(),
                };
                return Ok(Some(TaskExecutionOutcome::Suspended {
                    continuation: TaskContinuation::new(
                        format!("cli.typed-plan.read.cursor.{}", task.id.as_str()),
                        serde_json::to_value(cursor)?,
                    )?,
                }));
            }
            tokio::task::yield_now().await;
        }

        if let Some(cursor) = resume_cursor
            && next_offset < cursor.next_offset
        {
            return Err(WorkflowError::TaskFailed(t(
                "cli.typedPlanRuntime.readEndedBeforeCursor",
            )));
        }

        let content = output_parts.join("\n");
        let output = serde_json::json!({
            "content": {
                "type": "text",
                "file": {
                    "filePath": file_path.unwrap_or_default(),
                    "content": content,
                    "numLines": returned_lines,
                    "startLine": original_offset,
                    "totalLines": total_lines.unwrap_or_default(),
                }
            },
            "progress": ["read:completed"],
            "context_modifiers": {
                "allowed_tools": [],
                "main_loop_model": null,
                "effort": null,
            },
            "model_message_count": 0,
        });
        Ok(Some(TaskExecutionOutcome::Completed(
            poem_workflow::TaskResult::success(task.id.clone(), output, 0.0),
        )))
    }

    async fn execute_paged_mcp_with_control(
        &self,
        task: &TaskDef,
        name: &str,
        arguments: serde_json::Value,
        control: WorkflowTaskExecutionControl,
    ) -> WorkflowResult<Option<TaskExecutionOutcome>> {
        let Some(descriptor) = self.mcp_pagination_descriptor(name, &arguments) else {
            if control.resume_continuation().is_some_and(|continuation| {
                continuation
                    .payload()
                    .get("kind")
                    .and_then(serde_json::Value::as_str)
                    == Some(MCP_CURSOR_KIND)
            }) {
                return Err(WorkflowError::InvalidWorkflow(t(
                    "cli.typedPlanRuntime.mcpContinuationNotResumable",
                )));
            }
            return Ok(None);
        };
        let request_fingerprint = json_sha256(&arguments)?;
        let descriptor_value = serde_json::to_value(&descriptor)?;
        let descriptor_fingerprint = json_sha256(&descriptor_value)?;
        let permission_snapshot_digest = json_sha256(&serde_json::json!({
            "tool_name": name,
            "safe_read_only": self.is_safe_read_only_call(name, &arguments),
            "descriptor": descriptor_value,
        }))?;
        let resume_cursor = control
            .resume_continuation()
            .map(|continuation| {
                parse_mcp_cursor(
                    continuation,
                    task,
                    &request_fingerprint,
                    &descriptor_fingerprint,
                    &permission_snapshot_digest,
                    &descriptor,
                )
            })
            .transpose()?
            .flatten();
        let Some(page_ledger) = self.mcp_page_ledger.as_ref() else {
            if resume_cursor.is_some() {
                return Err(WorkflowError::InvalidWorkflow(t(
                    "cli.typedPlanRuntime.mcpContinuationNeedsLedger",
                )));
            }
            return Ok(None);
        };
        let mut opaque_cursor = resume_cursor
            .as_ref()
            .map(|cursor| cursor.opaque_cursor.clone());
        let ledger_state = page_ledger.load_state(
            task,
            &request_fingerprint,
            &descriptor_fingerprint,
            resume_cursor
                .as_ref()
                .map(|cursor| cursor.page_ledger_sequence),
        )?;
        if let Some(cursor) = resume_cursor.as_ref()
            && (ledger_state.last_event_sequence != cursor.page_ledger_sequence
                || ledger_state.pages.len() != cursor.confirmed_page_count
                || ledger_state.page_chain_sha256 != cursor.confirmed_page_chain_sha256)
        {
            return Err(WorkflowError::InvalidWorkflow(t(
                "cli.typedPlanRuntime.mcpContinuationMismatch",
            )));
        }
        let mut confirmed_pages = ledger_state.pages;
        let mut page_chain_sha256 = ledger_state.page_chain_sha256;
        let mut seen_cursors = std::collections::BTreeSet::new();
        if let Some(cursor) = opaque_cursor.as_ref() {
            seen_cursors.insert(sha256_bytes_hex(cursor.as_bytes()));
        }

        for page_index in confirmed_pages.len()..MAX_MCP_PAGES {
            let confirmed = page_ledger.find_confirmed_page(
                task,
                &request_fingerprint,
                &descriptor_fingerprint,
                page_index,
                opaque_cursor.as_deref(),
                &page_chain_sha256,
            )?;
            let (event_sequence, payload) = if let Some(confirmed) = confirmed {
                confirmed
            } else {
                let tool_use = self.next_tool_use(name, arguments.clone())?;
                let page = self
                    .dispatch_mcp_page(tool_use, opaque_cursor.as_deref())
                    .await?;
                if page.execution.result.is_error {
                    return Err(WorkflowError::TaskFailed(page.execution.result.content));
                }
                page_ledger.append_confirmed_page(
                    task,
                    &request_fingerprint,
                    &descriptor_fingerprint,
                    page_index,
                    opaque_cursor.as_deref(),
                    page.next_cursor,
                    page.execution.result.content,
                    &page_chain_sha256,
                )?
            };
            page_chain_sha256 = payload.page_chain_sha256.clone();
            confirmed_pages.push(payload.page_output);
            let Some(next_cursor) = payload.next_opaque_cursor else {
                let output = serde_json::json!({
                    "content": confirmed_pages.join("\n"),
                    "progress": ["mcp:pagination-completed"],
                    "context_modifiers": {
                        "allowed_tools": [],
                        "main_loop_model": null,
                        "effort": null,
                    },
                    "model_message_count": 0,
                });
                return Ok(Some(TaskExecutionOutcome::Completed(
                    poem_workflow::TaskResult::success(task.id.clone(), output, 0.0),
                )));
            };
            let cursor_digest = sha256_bytes_hex(next_cursor.as_bytes());
            if !seen_cursors.insert(cursor_digest) {
                return Err(WorkflowError::TaskFailed(t(
                    "cli.typedPlanRuntime.mcpCursorRepeated",
                )));
            }
            opaque_cursor = Some(next_cursor);
            if control.is_preemption_requested() {
                let cursor = McpContinuationCursor {
                    kind: MCP_CURSOR_KIND.to_string(),
                    task_id: task.id.as_str().to_string(),
                    request_fingerprint: request_fingerprint.clone(),
                    descriptor_fingerprint: descriptor_fingerprint.clone(),
                    permission_snapshot_digest: permission_snapshot_digest.clone(),
                    server_name: descriptor.server_name.clone(),
                    remote_tool_name: descriptor.remote_tool_name.clone(),
                    connection_fingerprint: descriptor.connection_fingerprint.clone(),
                    generation: descriptor.generation,
                    opaque_cursor: opaque_cursor.clone().unwrap_or_default(),
                    page_ledger_sequence: event_sequence,
                    confirmed_page_count: confirmed_pages.len(),
                    confirmed_page_chain_sha256: page_chain_sha256,
                };
                return Ok(Some(TaskExecutionOutcome::Suspended {
                    continuation: TaskContinuation::new(
                        format!("cli.typed-plan.mcp.cursor.{}", task.id.as_str()),
                        serde_json::to_value(cursor)?,
                    )?,
                }));
            }
            tokio::task::yield_now().await;
        }
        Err(WorkflowError::TaskFailed(t_with_params(
            "cli.typedPlanRuntime.mcpPaginationExceeded",
            &[("pages", &MAX_MCP_PAGES.to_string())],
        )))
    }
}

fn paged_read_request(arguments: &serde_json::Value) -> Option<(usize, usize)> {
    let object = arguments.as_object()?;
    if object.contains_key("pages") {
        return None;
    }
    let limit = usize::try_from(object.get("limit")?.as_u64()?).ok()?;
    if !(READ_CURSOR_PAGE_LINES < limit && limit <= MAX_READ_CURSOR_LINES) {
        return None;
    }
    let offset = object
        .get("offset")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(1)
        .max(1);
    Some((offset, limit))
}

fn read_page_arguments(
    arguments: &serde_json::Value,
    offset: usize,
    limit: usize,
) -> WorkflowResult<serde_json::Value> {
    let mut object = arguments.as_object().cloned().ok_or_else(|| {
        WorkflowError::InvalidWorkflow(t("cli.typedPlanRuntime.readArgsNotObject"))
    })?;
    object.insert("offset".to_string(), serde_json::json!(offset));
    object.insert("limit".to_string(), serde_json::json!(limit));
    Ok(serde_json::Value::Object(object))
}

fn parse_read_page(output: &serde_json::Value) -> WorkflowResult<ReadPage> {
    let file = output
        .get("content")
        .and_then(|content| content.get("file"))
        .ok_or_else(|| WorkflowError::TaskFailed(t("cli.typedPlanRuntime.readNoTextPayload")))?;
    let string_field = |name: &str| {
        file.get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                WorkflowError::TaskFailed(t_with_params(
                    "cli.typedPlanRuntime.readMissingString",
                    &[("name", name)],
                ))
            })
    };
    let number_field = |name: &str| {
        file.get(name)
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| {
                WorkflowError::TaskFailed(t_with_params(
                    "cli.typedPlanRuntime.readMissingNumber",
                    &[("name", name)],
                ))
            })
    };
    let file_path = string_field("filePath")?;
    Ok(ReadPage {
        file_version: read_file_version(&file_path)?,
        file_path,
        content: string_field("content")?,
        line_count: number_field("numLines")?,
        start_line: number_field("startLine")?,
        total_lines: number_field("totalLines")?,
    })
}

fn validate_read_page(
    page: &ReadPage,
    expected_start_line: usize,
    expected_path: Option<&str>,
    expected_file_version: Option<&str>,
    expected_total_lines: Option<usize>,
) -> WorkflowResult<()> {
    if page.start_line != expected_start_line {
        return Err(WorkflowError::TaskFailed(t(
            "cli.typedPlanRuntime.readUnexpectedStartLine",
        )));
    }
    if expected_path.is_some_and(|path| path != page.file_path)
        || expected_file_version.is_some_and(|version| version != page.file_version)
        || expected_total_lines.is_some_and(|total| total != page.total_lines)
    {
        return Err(WorkflowError::TaskFailed(t(
            "cli.typedPlanRuntime.readIdentityChanged",
        )));
    }
    Ok(())
}

fn read_file_version(path: &str) -> WorkflowResult<String> {
    let metadata = fs::metadata(path).map_err(|error| {
        WorkflowError::TaskFailed(t_with_params(
            "cli.typedPlanRuntime.readStatFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    let modified = metadata
        .modified()
        .map_err(|error| {
            WorkflowError::TaskFailed(t_with_params(
                "cli.typedPlanRuntime.readMtimeFailed",
                &[("error", &error.to_string())],
            ))
        })?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    Ok(format!("{}:{modified}", metadata.len()))
}

fn parse_read_cursor(
    continuation: &TaskContinuation,
    task: &TaskDef,
    request_fingerprint: &str,
) -> WorkflowResult<Option<ReadContinuationCursor>> {
    if continuation
        .payload()
        .get("kind")
        .and_then(serde_json::Value::as_str)
        != Some(READ_CURSOR_KIND)
    {
        return Ok(None);
    }
    let cursor: ReadContinuationCursor = serde_json::from_value(continuation.payload().clone())
        .map_err(|error| {
            WorkflowError::InvalidWorkflow(t_with_params(
                "cli.typedPlanRuntime.readCursorInvalid",
                &[("error", &error.to_string())],
            ))
        })?;
    if cursor.task_id != task.id.as_str()
        || cursor.request_fingerprint != request_fingerprint
        || cursor.page_lines != READ_CURSOR_PAGE_LINES
        || cursor.next_offset < cursor.original_offset
        || cursor.next_offset
            > cursor
                .original_offset
                .saturating_add(cursor.requested_limit)
    {
        return Err(WorkflowError::InvalidWorkflow(t(
            "cli.typedPlanRuntime.readCursorMismatch",
        )));
    }
    Ok(Some(cursor))
}

fn parse_mcp_cursor(
    continuation: &TaskContinuation,
    task: &TaskDef,
    request_fingerprint: &str,
    descriptor_fingerprint: &str,
    permission_snapshot_digest: &str,
    descriptor: &McpPaginationDescriptor,
) -> WorkflowResult<Option<McpContinuationCursor>> {
    if continuation
        .payload()
        .get("kind")
        .and_then(serde_json::Value::as_str)
        != Some(MCP_CURSOR_KIND)
    {
        return Ok(None);
    }
    let cursor: McpContinuationCursor = serde_json::from_value(continuation.payload().clone())
        .map_err(|error| {
            WorkflowError::InvalidWorkflow(t_with_params(
                "cli.typedPlanRuntime.mcpCursorInvalid",
                &[("error", &error.to_string())],
            ))
        })?;
    if cursor.task_id != task.id.as_str()
        || cursor.request_fingerprint != request_fingerprint
        || cursor.descriptor_fingerprint != descriptor_fingerprint
        || cursor.permission_snapshot_digest != permission_snapshot_digest
        || cursor.server_name != descriptor.server_name
        || cursor.remote_tool_name != descriptor.remote_tool_name
        || cursor.connection_fingerprint != descriptor.connection_fingerprint
        || cursor.generation != descriptor.generation
        || cursor.opaque_cursor.is_empty()
        || cursor.page_ledger_sequence == 0
        || cursor.confirmed_page_count == 0
        || cursor.confirmed_page_count >= MAX_MCP_PAGES
        || cursor.confirmed_page_chain_sha256.len() != 64
    {
        return Err(WorkflowError::InvalidWorkflow(t(
            "cli.typedPlanRuntime.mcpCursorSnapshotMismatch",
        )));
    }
    Ok(Some(cursor))
}

fn json_sha256(value: &serde_json::Value) -> WorkflowResult<String> {
    let encoded = serde_json::to_vec(&canonical_json(value))?;
    Ok(sha256_bytes_hex(&encoded))
}

fn canonical_json(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.iter().map(canonical_json).collect())
        }
        serde_json::Value::Object(values) => serde_json::Value::Object(
            values
                .iter()
                .map(|(key, value)| (key.clone(), canonical_json(value)))
                .collect(),
        ),
        scalar => scalar.clone(),
    }
}

fn hash_read_part(hasher: &mut Sha256, content: &str) {
    hasher.update((content.len() as u64).to_be_bytes());
    hasher.update(content.as_bytes());
}

fn sha256_digest_hex(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    sha256_digest_hex(Sha256::new_with_prefix(bytes))
}

#[async_trait::async_trait]
impl TypedPlanExecutor for CliTypedPlanExecutor {
    async fn execute_tool(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> WorkflowResult<serde_json::Value> {
        if name == "Agent" {
            return Err(WorkflowError::InvalidWorkflow(t(
                "cli.typedPlanRuntime.agentNodeRequired",
            )));
        }
        self.dispatch_tool_use(self.next_tool_use(name, arguments)?)
    }

    async fn execute_agent(
        &self,
        agent_id: &str,
        prompt: &str,
    ) -> WorkflowResult<serde_json::Value> {
        let sequence = self.sequence.load(Ordering::Relaxed);
        let arguments = serde_json::json!({
            "description": format!("Plan agent {agent_id}"),
            "prompt": prompt,
            "subagent_type": agent_id,
            "name": format!("plan-{agent_id}-{sequence}"),
            "run_in_background": false
        });
        self.dispatch_tool_use(self.next_tool_use("Agent", arguments)?)
    }

    async fn execute_tool_with_control(
        &self,
        task: &TaskDef,
        name: &str,
        arguments: serde_json::Value,
        control: WorkflowTaskExecutionControl,
    ) -> WorkflowResult<TaskExecutionOutcome> {
        if name == "Read"
            && self.is_safe_read_only_call(name, &arguments)
            && let Some(outcome) = self
                .execute_paged_read_with_control(task, arguments.clone(), control.clone())
                .await?
        {
            return Ok(outcome);
        }
        if let Some(outcome) = self
            .execute_paged_mcp_with_control(task, name, arguments.clone(), control.clone())
            .await?
        {
            return Ok(outcome);
        }
        let tool_use = self.next_tool_use(name, arguments.clone())?;
        if control.resume_continuation().is_none()
            && control.is_preemption_requested()
            && self.is_safe_read_only_call(name, &arguments)
        {
            return Ok(TaskExecutionOutcome::Suspended {
                continuation: Self::continuation_for_read_only_boundary(task, name)?,
            });
        }
        self.dispatch_tool_use(tool_use).map(|output| {
            TaskExecutionOutcome::Completed(poem_workflow::TaskResult::success(
                task.id.clone(),
                output,
                0.0,
            ))
        })
    }

    fn supports_cooperative_preemption(&self, task: &TaskDef) -> bool {
        if task.task_type != "tool" {
            return false;
        }
        let Some(name) = task.input.get("name").and_then(serde_json::Value::as_str) else {
            return false;
        };
        let arguments = task.input.get("arguments").cloned().unwrap_or_default();
        self.mcp_pagination_descriptor(name, &arguments).is_some()
            || self.is_safe_read_only_call(name, &arguments)
    }

    fn cancel(&self) {
        self.control.cancel();
    }
}

fn tool_execution_value(execution: ToolExecution) -> WorkflowResult<serde_json::Value> {
    if execution.result.is_error {
        return Err(WorkflowError::TaskFailed(execution.result.content));
    }
    let content = serde_json::from_str(&execution.result.content)
        .unwrap_or_else(|_| serde_json::Value::String(execution.result.content));
    Ok(serde_json::json!({
        "content": content,
        "progress": execution.progress.into_iter().map(|item| item.message).collect::<Vec<_>>(),
        "context_modifiers": {
            "allowed_tools": execution.context_modifiers.allowed_tools,
            "main_loop_model": execution.context_modifiers.main_loop_model,
            "effort": execution.context_modifiers.effort.map(|effort| format!("{effort:?}"))
        },
        "model_message_count": execution.model_messages.len()
    }))
}

pub fn execute_plan_file(
    context: &CliContext,
    path: &str,
    requested_session_id: Option<&str>,
) -> Result<String, CliError> {
    let plan_path = resolve_plan_path(&context.workspace_root, path)?;
    let document = load_plan_document(&plan_path)?;
    let session_id = requested_session_id
        .map(str::to_string)
        .unwrap_or_else(|| format!("typed-plan-{}", uuid::Uuid::now_v7()));
    let session_id = SessionId::new(session_id).map_err(|error| CliError::Config {
        reason: t_with_params(
            "typedPlanRuntime.planSessionIdInvalid",
            &[("error", &error.to_string())],
        ),
    })?;
    let mut registry = crate::runtime::try_default_tool_registry(context, &session_id, None)?;
    authorize_configured_read_only_mcp_tools(context, &mut registry);
    let checkpoint_repository = Arc::new(SessionWorkflowCheckpointRepository::new(
        context,
        &session_id,
        document.version,
    ));
    let executor = Arc::new(
        CliTypedPlanExecutor::new(registry)
            .with_mcp_page_ledger(checkpoint_repository.event_log.clone()),
    );
    let cancellation = WorkflowCancellationToken::new();
    if context.cancelled {
        cancellation.cancel();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.createTypedPlanFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let state = runtime
        .block_on(TypedPlanEngine::new(executor).execute_with_controls(
            &document.plan,
            cancellation,
            Some(checkpoint_repository.clone()),
        ))
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.executeTypedPlanFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    match &state.status {
        WorkflowStatus::Completed => render_report(document.version, &session_id, state),
        WorkflowStatus::Cancelled => Err(CliError::Cancelled),
        WorkflowStatus::Failed(reason) => {
            let report = render_report(document.version, &session_id, state.clone())?;
            Err(CliError::Config {
                reason: t_with_params(
                    "typedPlanRuntime.executeTypedPlanFailedWithReport",
                    &[("reason", reason), ("report", &report)],
                ),
            })
        }
        status => Err(CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.typedPlanNonTerminalStatus",
                &[("status", &format!("{status:?}"))],
            ),
        }),
    }
}

pub fn resume_plan_session(context: &CliContext, raw_session_id: &str) -> Result<String, CliError> {
    let session_id =
        SessionId::new(raw_session_id.to_string()).map_err(|error| CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.planSessionIdInvalid",
                &[("error", &error.to_string())],
            ),
        })?;
    let stored = SessionWorkflowCheckpointRepository::load_latest(context, &session_id)?;
    if stored.document_version != PLAN_DOCUMENT_VERSION {
        return Err(CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.unsupportedCheckpointVersion",
                &[
                    ("actual", &stored.document_version.to_string()),
                    ("expected", &PLAN_DOCUMENT_VERSION.to_string()),
                ],
            ),
        });
    }
    let mut registry = crate::runtime::try_default_tool_registry(context, &session_id, None)?;
    authorize_configured_read_only_mcp_tools(context, &mut registry);
    let checkpoint_repository = Arc::new(SessionWorkflowCheckpointRepository::new(
        context,
        &session_id,
        stored.document_version,
    ));
    let executor = Arc::new(
        CliTypedPlanExecutor::new(registry)
            .with_mcp_page_ledger(checkpoint_repository.event_log.clone()),
    );
    let projection = load_workflow_continuation_projection(&checkpoint_repository.event_log)
        .map_err(|error| CliError::SessionError {
            reason: t_with_params(
                "typedPlanRuntime.loadWorkflowActionFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let active = projection
        .active
        .iter()
        .filter(|item| {
            stored
                .checkpoint
                .continuations
                .keys()
                .any(|task_id| task_id.as_str() == item.task_id)
        })
        .cloned()
        .collect::<Vec<_>>();
    for item in &active {
        execute_workflow_continuation_action(
            &checkpoint_repository.event_log,
            &item.task_id,
            item.checkpoint_sequence,
            WorkflowContinuationAction::Resume,
        )
        .map_err(|error| CliError::SessionError {
            reason: t_with_params(
                "typedPlanRuntime.submitWorkflowResumeFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.createTypedPlanResumeFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let state = match runtime.block_on(TypedPlanEngine::new(executor).resume_from_checkpoint(
        &stored.checkpoint,
        WorkflowCancellationToken::new(),
        Some(checkpoint_repository.clone()),
    )) {
        Ok(state) => {
            let (success, resume_error) = match &state.status {
                WorkflowStatus::Completed => (true, None),
                WorkflowStatus::Failed(reason) => (false, Some(reason.as_str())),
                WorkflowStatus::Cancelled => (false, Some("workflow cancelled")),
                _ => (false, Some("workflow returned non-terminal status")),
            };
            for item in &active {
                record_workflow_continuation_resume_result(
                    &checkpoint_repository.event_log,
                    &item.task_id,
                    item.checkpoint_sequence,
                    success,
                    resume_error,
                )
                .map_err(|error| CliError::SessionError {
                    reason: t_with_params(
                        "typedPlanRuntime.recordWorkflowResumeFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
            }
            state
        }
        Err(error) => {
            for item in &active {
                let _ = record_workflow_continuation_resume_result(
                    &checkpoint_repository.event_log,
                    &item.task_id,
                    item.checkpoint_sequence,
                    false,
                    Some(&error.to_string()),
                );
            }
            return Err(CliError::Config {
                reason: t_with_params(
                    "typedPlanRuntime.typedPlanResumeFailed",
                    &[("error", &error.to_string())],
                ),
            });
        }
    };
    match &state.status {
        WorkflowStatus::Completed => render_report(stored.document_version, &session_id, state),
        WorkflowStatus::Cancelled => Err(CliError::Cancelled),
        WorkflowStatus::Failed(reason) => Err(CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.typedPlanResumeFailedWithReason",
                &[("reason", reason)],
            ),
        }),
        status => Err(CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.typedPlanResumeNonTerminalStatus",
                &[("status", &format!("{status:?}"))],
            ),
        }),
    }
}

fn resolve_plan_path(workspace_root: &Path, raw_path: &str) -> Result<PathBuf, CliError> {
    let root = fs::canonicalize(workspace_root).map_err(|error| CliError::DirectoryError {
        path: workspace_root.display().to_string(),
        reason: error.to_string(),
    })?;
    let candidate = Path::new(raw_path);
    let candidate = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };
    let canonical = fs::canonicalize(&candidate).map_err(|error| CliError::FileError {
        path: candidate.display().to_string(),
        reason: error.to_string(),
    })?;
    if canonical != root && !canonical.starts_with(&root) {
        return Err(CliError::PermissionDenied);
    }
    if canonical.extension().and_then(|value| value.to_str()) != Some("json") {
        return Err(CliError::Config {
            reason: t("typedPlanRuntime.typedPlanFileMustBeJson"),
        });
    }
    Ok(canonical)
}

fn load_plan_document(path: &Path) -> Result<PlanDocument, CliError> {
    let metadata = fs::metadata(path).map_err(|error| CliError::FileError {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    if !metadata.is_file() || metadata.len() > MAX_PLAN_FILE_BYTES {
        return Err(CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.typedPlanFileSizeLimit",
                &[("max_bytes", &MAX_PLAN_FILE_BYTES.to_string())],
            ),
        });
    }
    let bytes = fs::read(path).map_err(|error| CliError::FileError {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    let document: PlanDocument =
        serde_json::from_slice(&bytes).map_err(|error| CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.typedPlanInvalidJson",
                &[("error", &error.to_string())],
            ),
        })?;
    if document.version != PLAN_DOCUMENT_VERSION {
        return Err(CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.unsupportedTypedPlanVersion",
                &[
                    ("actual", &document.version.to_string()),
                    ("expected", &PLAN_DOCUMENT_VERSION.to_string()),
                ],
            ),
        });
    }
    document
        .plan
        .to_workflow()
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "typedPlanRuntime.typedPlanValidationFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    Ok(document)
}

fn render_report(
    version: u32,
    session_id: &SessionId,
    state: WorkflowState,
) -> Result<String, CliError> {
    let tasks = state
        .task_results
        .into_iter()
        .map(|(task_id, result)| (task_id.as_str().to_string(), result))
        .collect();
    serde_json::to_string_pretty(&PlanExecutionReport {
        version,
        session_id: session_id.as_str().to_string(),
        workflow_id: state.workflow_id.as_str().to_string(),
        status: state.status,
        output: state.output,
        tasks,
    })
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "typedPlanRuntime.serializeTypedPlanResultFailed",
            &[("error", &error.to_string())],
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use poem_mcp::{
        McpConnectionIdentity, McpError, McpProvider, McpRequestControl, McpTool, RealMcpProvider,
        ToolAnnotations, ToolCallResult,
    };
    use poem_tools::EchoTool;
    use poem_workflow::{PlanNode, PlanNodeKind, TaskId};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::thread;

    struct RecordingCheckpointSink {
        checkpoints: Arc<Mutex<Vec<WorkflowCheckpoint>>>,
    }

    impl WorkflowCheckpointSink for RecordingCheckpointSink {
        fn persist(&self, checkpoint: &WorkflowCheckpoint) -> WorkflowResult<()> {
            self.checkpoints.lock().unwrap().push(checkpoint.clone());
            Ok(())
        }
    }

    struct IdentifiedRealMcpProvider {
        inner: RealMcpProvider,
        identity: McpConnectionIdentity,
    }

    impl McpProvider for IdentifiedRealMcpProvider {
        fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError> {
            self.inner.call_tool(name, input_json)
        }

        fn call_tool_result_with_control(
            &self,
            name: &str,
            input_json: &str,
            control: &McpRequestControl,
        ) -> Result<ToolCallResult, McpError> {
            self.inner
                .call_tool_result_with_control(name, input_json, control)
        }

        fn read_resource(&self, uri: &str) -> Result<String, McpError> {
            self.inner.read_resource(uri)
        }

        fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
            self.inner.list_tools_metadata()
        }

        fn get_prompt(&self, name: &str) -> Result<String, McpError> {
            self.inner.get_prompt(name)
        }

        fn connection_identity(&self) -> Option<McpConnectionIdentity> {
            Some(self.identity.clone())
        }

        fn shutdown(&self) -> Result<(), McpError> {
            self.inner.shutdown()
        }
    }

    fn find_python_command() -> Option<String> {
        ["python", "py"].into_iter().find_map(|command| {
            Command::new(command)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
                .filter(|status| status.success())
                .map(|_| command.to_string())
        })
    }

    fn write_paged_stdio_mcp_server(root: &Path) -> PathBuf {
        let script = root.join("paged_stdio_mcp.py");
        fs::write(
            &script,
            r#"import json
import pathlib
import sys

marker = pathlib.Path(sys.argv[1])
calls = pathlib.Path(sys.argv[2])
page_count = int(sys.argv[3])
fault_cursor = sys.argv[4]

for line in sys.stdin:
    try:
        request = json.loads(line)
    except Exception:
        continue
    method = request.get("method")
    if "id" not in request:
        continue
    if method == "initialize":
        result = {
            "protocolVersion": request.get("params", {}).get("protocolVersion", "2025-06-18"),
            "serverInfo": {"name": "paged-stdio", "version": "1.0.0"},
            "capabilities": {"tools": {}}
        }
    elif method == "tools/list":
        result = {"tools": [{
            "name": "list_items",
            "description": "List paged items",
            "inputSchema": {
                "type": "object",
                "properties": {"query": {"type": "string"}, "cursor": {"type": "string"}}
            },
            "annotations": {
                "readOnlyHint": True,
                "idempotentHint": True,
                "destructiveHint": False
            },
            "_meta": {
                "poemai/resumablePagination": {
                    "inputCursor": "cursor",
                    "outputCursor": "nextCursor"
                }
            }
        }]}
    elif method == "tools/call":
        arguments = request.get("params", {}).get("arguments", {})
        cursor = arguments.get("cursor", "initial")
        with calls.open("a", encoding="utf-8") as handle:
            handle.write(cursor + "\n")
            handle.flush()
        if cursor == fault_cursor and not marker.exists():
            marker.write_text("failed-once", encoding="utf-8")
            sys.exit(0)
        page_index = 0 if cursor == "initial" else int(cursor.split("-", 1)[1])
        result = {"content": [{"type": "text", "text": f"page-{page_index + 1}"}]}
        if page_index + 1 < page_count:
            result["_meta"] = {"nextCursor": f"cursor-{page_index + 1}"}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "error": {"code": -32601, "message": "unknown"}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "result": result}), flush=True)
"#,
        )
        .unwrap();
        script
    }

    struct TestHttpRequest {
        method: String,
        body: String,
    }

    fn read_test_http_request(stream: &mut std::net::TcpStream) -> TestHttpRequest {
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let read = stream.read(&mut chunk).unwrap();
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            let Some(header_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n")
            else {
                continue;
            };
            let header = String::from_utf8_lossy(&buffer[..header_end]);
            let content_length = header
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let body_start = header_end + 4;
            if buffer.len().saturating_sub(body_start) < content_length {
                continue;
            }
            return TestHttpRequest {
                method: header
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().next())
                    .unwrap_or("")
                    .to_string(),
                body: String::from_utf8(buffer[body_start..body_start + content_length].to_vec())
                    .unwrap(),
            };
        }
        TestHttpRequest {
            method: String::new(),
            body: String::new(),
        }
    }

    fn write_test_http_response(
        stream: &mut std::net::TcpStream,
        status: &str,
        content_type: &str,
        body: &str,
    ) {
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
        stream.flush().unwrap();
    }

    fn paged_mcp_fixture_result(
        method: &str,
        request: &serde_json::Value,
        page_count: usize,
    ) -> serde_json::Value {
        match method {
            "initialize" => serde_json::json!({
                "protocolVersion": request["params"]["protocolVersion"].clone(),
                "serverInfo": {"name": "paged-sse", "version": "1.0.0"},
                "capabilities": {"tools": {}}
            }),
            "tools/list" => serde_json::json!({
                "tools": [{
                    "name": "list_items",
                    "description": "List paged items",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": {"type": "string"},
                            "cursor": {"type": "string"}
                        }
                    },
                    "annotations": {
                        "readOnlyHint": true,
                        "idempotentHint": true,
                        "destructiveHint": false
                    },
                    "_meta": {
                        "poemai/resumablePagination": {
                            "inputCursor": "cursor",
                            "outputCursor": "nextCursor"
                        }
                    }
                }]
            }),
            "tools/call" => {
                let cursor = request["params"]["arguments"]["cursor"]
                    .as_str()
                    .unwrap_or("initial");
                let page_index = if cursor == "initial" {
                    0
                } else {
                    cursor
                        .strip_prefix("cursor-")
                        .unwrap()
                        .parse::<usize>()
                        .unwrap()
                };
                let mut result = serde_json::json!({
                    "content": [{"type": "text", "text": format!("page-{}", page_index + 1)}]
                });
                if page_index + 1 < page_count {
                    result["_meta"] =
                        serde_json::json!({"nextCursor": format!("cursor-{}", page_index + 1)});
                }
                result
            }
            _ => serde_json::json!({}),
        }
    }

    fn spawn_paged_sse_mcp_server(
        page_count: usize,
        fault_cursor: &'static str,
    ) -> (
        String,
        Arc<Mutex<Vec<String>>>,
        Arc<AtomicBool>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/sse", listener.local_addr().unwrap());
        let get_count = Arc::new(AtomicUsize::new(0));
        let faulted = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let stop = finished.clone();
        let stream_state = Arc::new((Mutex::new(()), Condvar::new()));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let calls_for_server = calls.clone();
        let handle = thread::spawn(move || {
            let mut workers = Vec::new();
            while !finished.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("paged SSE accept failed: {error}"),
                };
                stream.set_nonblocking(false).unwrap();
                let get_count = get_count.clone();
                let faulted = faulted.clone();
                let finished = finished.clone();
                let stream_state = stream_state.clone();
                let calls = calls_for_server.clone();
                workers.push(thread::spawn(move || {
                    let request = read_test_http_request(&mut stream);
                    if request.method == "GET" {
                        let generation = get_count.fetch_add(1, Ordering::SeqCst) + 1;
                        if generation % 2 == 1 {
                            write_test_http_response(
                                &mut stream,
                                "200 OK",
                                "text/event-stream",
                                "event: endpoint\ndata: /message\n\n",
                            );
                            return;
                        }
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                        )
                        .unwrap();
                        stream.flush().unwrap();
                        let (lock, wake) = &*stream_state;
                        let mut guard = lock.lock().unwrap();
                        while if generation == 2 {
                            !faulted.load(Ordering::SeqCst)
                        } else {
                            !finished.load(Ordering::SeqCst)
                        } {
                            guard = wake.wait(guard).unwrap();
                        }
                        return;
                    }

                    let request: serde_json::Value =
                        serde_json::from_str(&request.body).unwrap_or_else(|_| serde_json::json!({}));
                    if request.get("id").is_none() {
                        write_test_http_response(&mut stream, "202 Accepted", "application/json", "");
                        return;
                    }
                    let method = request["method"].as_str().unwrap_or("");
                    if method == "tools/call" {
                        let cursor = request["params"]["arguments"]["cursor"]
                            .as_str()
                            .unwrap_or("initial")
                            .to_string();
                        calls.lock().unwrap().push(cursor.clone());
                        if cursor == fault_cursor && !faulted.swap(true, Ordering::SeqCst) {
                            stream_state.1.notify_all();
                            write_test_http_response(
                                &mut stream,
                                "200 OK",
                                "text/event-stream",
                                "",
                            );
                            return;
                        }
                    }
                    let result = paged_mcp_fixture_result(method, &request, page_count);
                    let response = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": request["id"].clone(),
                        "result": result
                    })
                    .to_string();
                    write_test_http_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &response,
                    );
                    if method == "tools/call"
                        && request["params"]["arguments"]["cursor"]
                            .as_str()
                            .is_some_and(|cursor| cursor == format!("cursor-{}", page_count - 1))
                    {
                        finished.store(true, Ordering::SeqCst);
                        stream_state.1.notify_all();
                    }
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        (url, calls, stop, handle)
    }

    struct PagedMcpProvider {
        generation: u64,
        idempotent: bool,
        schema_extra: bool,
        page_count: usize,
        cancel_on_cursor: Option<String>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl PagedMcpProvider {
        fn new(generation: u64, calls: Arc<Mutex<Vec<String>>>) -> Self {
            Self {
                generation,
                idempotent: true,
                schema_extra: false,
                page_count: 3,
                cancel_on_cursor: None,
                calls,
            }
        }

        fn with_page_count(mut self, page_count: usize) -> Self {
            self.page_count = page_count.max(1);
            self
        }

        fn cancelling_on(mut self, cursor: &str) -> Self {
            self.cancel_on_cursor = Some(cursor.to_string());
            self
        }

        fn tool(&self) -> McpTool {
            let schema = if self.schema_extra {
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "cursor": {"type": "string"},
                        "locale": {"type": "string"}
                    }
                })
            } else {
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "cursor": {"type": "string"}
                    }
                })
            };
            McpTool::new("list_items", "List items", schema.to_string())
                .with_annotations(ToolAnnotations {
                    read_only: true,
                    idempotent: self.idempotent,
                    destructive: false,
                    requires_confirmation: false,
                    open_world: false,
                })
                .with_meta(
                    serde_json::json!({
                        "poemai/resumablePagination": {
                            "inputCursor": "cursor",
                            "outputCursor": "nextCursor"
                        }
                    })
                    .as_object()
                    .unwrap()
                    .clone(),
                )
        }
    }

    impl McpProvider for PagedMcpProvider {
        fn call_tool(&self, name: &str, input_json: &str) -> Result<String, McpError> {
            let control = McpRequestControl::with_timeout(
                poem_mcp::McpCancellationToken::new(),
                std::time::Duration::from_secs(1),
            );
            self.call_tool_result_with_control(name, input_json, &control)
                .map(|result| result.visible_text())
        }

        fn call_tool_result_with_control(
            &self,
            name: &str,
            input_json: &str,
            _control: &McpRequestControl,
        ) -> Result<ToolCallResult, McpError> {
            assert_eq!(name, "list_items");
            let input: serde_json::Value = serde_json::from_str(input_json).unwrap();
            let cursor = input
                .get("cursor")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("initial")
                .to_string();
            self.calls.lock().unwrap().push(cursor.clone());
            if self.cancel_on_cursor.as_deref() == Some(cursor.as_str()) {
                return Err(McpError::Cancelled);
            }
            let page_index = if cursor == "initial" {
                0
            } else {
                cursor
                    .strip_prefix("cursor-")
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|value| *value < self.page_count)
                    .ok_or_else(|| McpError::InvalidInput {
                        reason: format!("unexpected cursor {cursor}"),
                    })?
            };
            let text = format!("page-{}", page_index + 1);
            let next_cursor =
                (page_index + 1 < self.page_count).then(|| format!("cursor-{}", page_index + 1));
            let meta = next_cursor.map(|next_cursor| {
                serde_json::json!({"nextCursor": next_cursor})
                    .as_object()
                    .unwrap()
                    .clone()
            });
            Ok(ToolCallResult::text(text).with_meta(meta))
        }

        fn read_resource(&self, _uri: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "unused".to_string(),
            })
        }

        fn list_tools_metadata(&self) -> Result<Vec<McpTool>, McpError> {
            Ok(vec![self.tool()])
        }

        fn get_prompt(&self, _name: &str) -> Result<String, McpError> {
            Err(McpError::InvalidInput {
                reason: "unused".to_string(),
            })
        }

        fn connection_identity(&self) -> Option<McpConnectionIdentity> {
            Some(McpConnectionIdentity {
                server_name: "docs".to_string(),
                fingerprint: "connection-fingerprint".to_string(),
                generation: self.generation,
            })
        }
    }

    fn paged_mcp_executor(
        provider: PagedMcpProvider,
        event_log: SessionEventLog,
    ) -> CliTypedPlanExecutor {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        registry.register_connected_mcp_provider("docs", Arc::new(provider));
        assert!(registry.authorize_read_only_mcp_tool("mcp__docs__list_items"));
        CliTypedPlanExecutor::new(registry).with_mcp_page_ledger(event_log)
    }

    #[test]
    fn noninteractive_mcp_requires_a_whole_tool_local_allow_and_no_ask_or_deny() {
        for (allow, deny, ask, authorized) in [
            ("", "", "", false),
            ("mcp__docs__list_items", "", "", true),
            ("mcp__docs__list_items(query:*)", "", "", false),
            ("mcp__docs__list_items", "mcp__docs__list_items", "", false),
            ("mcp__docs__list_items", "", "mcp__docs__list_items", false),
        ] {
            let mut registry = ToolRegistry::new();
            registry.register_connected_mcp_provider(
                "docs",
                Arc::new(PagedMcpProvider::new(1, Arc::new(Mutex::new(Vec::new())))),
            );
            let mut context = CliContext::snapshot();
            let permissions = &mut context.runtime_config.project.permissions;
            permissions.allow = (!allow.is_empty())
                .then(|| allow.to_string())
                .into_iter()
                .collect();
            permissions.deny = (!deny.is_empty())
                .then(|| deny.to_string())
                .into_iter()
                .collect();
            permissions.ask = (!ask.is_empty())
                .then(|| ask.to_string())
                .into_iter()
                .collect();
            authorize_configured_read_only_mcp_tools(&context, &mut registry);
            let call = ToolUse::new(
                ToolUseId::new("local-plan-policy").unwrap(),
                "mcp__docs__list_items",
                r#"{"query":"rust"}"#,
            )
            .unwrap();
            assert_eq!(
                !registry.requires_permission(&call),
                authorized,
                "allow={allow} deny={deny} ask={ask}"
            );
        }
    }

    fn paged_mcp_checkpoint(
        executor: &CliTypedPlanExecutor,
        confirmed_page: &str,
    ) -> WorkflowCheckpoint {
        let tool_name = poem_mcp::build_mcp_tool_name("docs", "list_items");
        let arguments = serde_json::json!({"query": "rust"});
        let descriptor = executor
            .mcp_pagination_descriptor(&tool_name, &arguments)
            .unwrap();
        let descriptor_value = serde_json::to_value(&descriptor).unwrap();
        let mut task = TaskDef::new("mcp", "mcp", "tool");
        task.input = serde_json::json!({
            "name": tool_name,
            "arguments": arguments,
        });
        let workflow = poem_workflow::WorkflowDef::new("mcp-resume").with_task(task.clone());
        let request_fingerprint = json_sha256(&arguments).unwrap();
        let descriptor_fingerprint = json_sha256(&descriptor_value).unwrap();
        let (page_ledger_sequence, page_payload) = executor
            .mcp_page_ledger
            .as_ref()
            .unwrap()
            .append_confirmed_page(
                &task,
                &request_fingerprint,
                &descriptor_fingerprint,
                0,
                None,
                Some("cursor-1".to_string()),
                confirmed_page.to_string(),
                "",
            )
            .unwrap();
        let cursor = McpContinuationCursor {
            kind: MCP_CURSOR_KIND.to_string(),
            task_id: task.id.as_str().to_string(),
            request_fingerprint,
            descriptor_fingerprint,
            permission_snapshot_digest: json_sha256(&serde_json::json!({
                "tool_name": tool_name,
                "safe_read_only": true,
                "descriptor": descriptor_value,
            }))
            .unwrap(),
            server_name: descriptor.server_name,
            remote_tool_name: descriptor.remote_tool_name,
            connection_fingerprint: descriptor.connection_fingerprint,
            generation: descriptor.generation,
            opaque_cursor: "cursor-1".to_string(),
            page_ledger_sequence,
            confirmed_page_count: 1,
            confirmed_page_chain_sha256: page_payload.page_chain_sha256,
        };
        WorkflowCheckpoint::from_execution_with_continuations(
            &workflow,
            &WorkflowState::new(workflow.id.clone()),
            &std::collections::HashMap::from([(
                TaskId::from_string("mcp"),
                TaskContinuation::new("test.mcp.cursor", serde_json::to_value(cursor).unwrap())
                    .unwrap(),
            )]),
        )
        .unwrap()
    }

    #[test]
    fn mcp_resume_skips_confirmed_pages_and_preserves_complete_output() {
        let temp = tempfile::tempdir().unwrap();
        let event_log = SessionEventLog::new(temp.path().join("events.jsonl"));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let executor = Arc::new(paged_mcp_executor(
            PagedMcpProvider::new(7, calls.clone()),
            event_log,
        ));
        let checkpoint = paged_mcp_checkpoint(&executor, "page-1");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).resume_from_checkpoint(
                &checkpoint,
                WorkflowCancellationToken::new(),
                None,
            ))
            .unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &["cursor-1".to_string(), "cursor-2".to_string()]
        );
        let output = state.task_results[&TaskId::from_string("mcp")].output["content"]
            .as_str()
            .unwrap();
        assert_eq!(output, "page-1\npage-2\npage-3");
        let continuation = checkpoint
            .continuations
            .get(&TaskId::from_string("mcp"))
            .unwrap();
        assert!(continuation.payload().get("opaque_cursor").is_some());
        assert!(continuation.payload().get("token").is_none());
        assert!(continuation.payload().get("authorization").is_none());
        assert!(continuation.payload().get("credentials").is_none());
        assert!(continuation.payload().get("confirmed_pages").is_none());
        assert!(continuation.payload().get("page_output").is_none());
    }

    #[test]
    fn mcp_resume_reuses_page_confirmed_before_checkpoint_persist() {
        let temp = tempfile::tempdir().unwrap();
        let event_log = SessionEventLog::new(temp.path().join("events.jsonl"));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let executor = Arc::new(paged_mcp_executor(
            PagedMcpProvider::new(7, calls.clone()),
            event_log,
        ));
        let checkpoint = paged_mcp_checkpoint(&executor, "page-1");
        let cursor: McpContinuationCursor = serde_json::from_value(
            checkpoint.continuations[&TaskId::from_string("mcp")]
                .payload()
                .clone(),
        )
        .unwrap();
        let task = TaskDef::new("mcp", "mcp", "tool");
        executor
            .mcp_page_ledger
            .as_ref()
            .unwrap()
            .append_confirmed_page(
                &task,
                &cursor.request_fingerprint,
                &cursor.descriptor_fingerprint,
                1,
                Some("cursor-1"),
                Some("cursor-2".to_string()),
                "page-2".to_string(),
                &cursor.confirmed_page_chain_sha256,
            )
            .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).resume_from_checkpoint(
                &checkpoint,
                WorkflowCancellationToken::new(),
                None,
            ))
            .unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        assert_eq!(calls.lock().unwrap().as_slice(), &["cursor-2".to_string()]);
        assert_eq!(
            state.task_results[&TaskId::from_string("mcp")].output["content"],
            "page-1\npage-2\npage-3"
        );
    }

    #[test]
    fn scheduler_preempts_real_mcp_pagination_and_persists_ledger_cursor() {
        let _env = crate::test_env::lock();
        let temp = tempfile::tempdir().unwrap();
        let event_log = SessionEventLog::new(temp.path().join("events.jsonl"));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let executor = Arc::new(paged_mcp_executor(
            PagedMcpProvider::new(7, calls.clone()).with_page_count(256),
            event_log,
        ));
        let mcp_name = poem_mcp::build_mcp_tool_name("docs", "list_items");
        let plan = PlanIr {
            name: "preempt-real-mcp-pagination".to_string(),
            nodes: vec![
                PlanNode {
                    id: TaskId::from_string("gate"),
                    name: "gate".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::json!({"message": "gate"}),
                    },
                    dependencies: Vec::new(),
                    priority: 5,
                    resources: Vec::new(),
                },
                PlanNode {
                    id: TaskId::from_string("mcp"),
                    name: "mcp".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: mcp_name,
                        arguments: serde_json::json!({"query": "rust"}),
                    },
                    dependencies: Vec::new(),
                    priority: 1,
                    resources: vec!["network".to_string()],
                },
                PlanNode {
                    id: TaskId::from_string("high"),
                    name: "high".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::json!({"message": "high"}),
                    },
                    dependencies: vec![TaskId::from_string("gate")],
                    priority: 10,
                    resources: vec!["network".to_string()],
                },
            ],
            input: serde_json::Value::Null,
            max_parallel: 2,
        };
        let checkpoints = Arc::new(Mutex::new(Vec::new()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).execute_with_controls(
                &plan,
                WorkflowCancellationToken::new(),
                Some(Arc::new(RecordingCheckpointSink {
                    checkpoints: checkpoints.clone(),
                })),
            ))
            .unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        let checkpoint_guard = checkpoints.lock().unwrap();
        let cursor_checkpoint = checkpoint_guard.iter().find(|checkpoint| {
            checkpoint
                .continuations
                .get(&TaskId::from_string("mcp"))
                .is_some_and(|continuation| {
                    continuation.payload()["kind"] == MCP_CURSOR_KIND
                        && continuation.payload().get("confirmed_pages").is_none()
                        && continuation.payload()["page_ledger_sequence"]
                            .as_u64()
                            .unwrap_or_default()
                            > 0
                })
        });
        assert!(cursor_checkpoint.is_some());
        assert_eq!(calls.lock().unwrap().len(), 256);
        let output = state.task_results[&TaskId::from_string("mcp")].output["content"]
            .as_str()
            .unwrap();
        assert!(output.starts_with("page-1\npage-2"));
        assert!(output.ends_with("page-256"));
    }

    #[test]
    fn scheduler_stops_on_unknown_real_stdio_page_outcome_without_replay() {
        let Some(python) = find_python_command() else {
            eprintln!("skip: python executable not found");
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let script = write_paged_stdio_mcp_server(temp.path());
        let marker = temp.path().join("fault.marker");
        let calls_path = temp.path().join("calls.txt");
        let mut real = RealMcpProvider::stdio_with_args(
            python,
            vec![
                script.to_string_lossy().to_string(),
                marker.to_string_lossy().to_string(),
                calls_path.to_string_lossy().to_string(),
                "256".to_string(),
                "cursor-127".to_string(),
            ],
        );
        real.connect().unwrap();
        let provider = Arc::new(IdentifiedRealMcpProvider {
            inner: real,
            identity: McpConnectionIdentity {
                server_name: "docs".to_string(),
                fingerprint: "real-stdio-paged-fixture".to_string(),
                generation: 1,
            },
        });
        let event_log = SessionEventLog::new(temp.path().join("events.jsonl"));
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        registry.register_connected_mcp_provider("docs", provider.clone());
        assert!(registry.authorize_read_only_mcp_tool("mcp__docs__list_items"));
        let executor =
            Arc::new(CliTypedPlanExecutor::new(registry).with_mcp_page_ledger(event_log.clone()));
        let mcp_name = poem_mcp::build_mcp_tool_name("docs", "list_items");
        let plan = PlanIr {
            name: "real-stdio-page-fault".to_string(),
            nodes: vec![
                PlanNode {
                    id: TaskId::from_string("gate"),
                    name: "gate".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::json!({"message": "gate"}),
                    },
                    dependencies: Vec::new(),
                    priority: 5,
                    resources: Vec::new(),
                },
                PlanNode {
                    id: TaskId::from_string("mcp"),
                    name: "mcp".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: mcp_name,
                        arguments: serde_json::json!({"query": "rust"}),
                    },
                    dependencies: Vec::new(),
                    priority: 1,
                    resources: vec!["network".to_string()],
                },
                PlanNode {
                    id: TaskId::from_string("high"),
                    name: "high".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::json!({"message": "high"}),
                    },
                    dependencies: vec![TaskId::from_string("gate")],
                    priority: 10,
                    resources: vec!["network".to_string()],
                },
            ],
            input: serde_json::Value::Null,
            max_parallel: 2,
        };
        let checkpoints = Arc::new(Mutex::new(Vec::new()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).execute_with_controls(
                &plan,
                WorkflowCancellationToken::new(),
                Some(Arc::new(RecordingCheckpointSink {
                    checkpoints: checkpoints.clone(),
                })),
            ))
            .unwrap();
        // A server's readOnly/idempotent hints do not authorize replay after
        // a disconnect: the previous call may already have had side effects.
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
        assert!(
            matches!(&state.task_results[&TaskId::from_string("mcp")].status,
            poem_workflow::TaskStatus::Failed(reason) if reason.contains("outcome_unknown"))
        );
        assert!(checkpoints.lock().unwrap().iter().any(|checkpoint| {
            checkpoint
                .continuations
                .get(&TaskId::from_string("mcp"))
                .is_some_and(|continuation| continuation.payload()["kind"] == MCP_CURSOR_KIND)
        }));
        let events = event_log.load_verified().unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == MCP_PAGE_EVENT_KIND)
                .count(),
            127
        );
        let calls = fs::read_to_string(&calls_path).unwrap();
        let calls = calls.lines().collect::<Vec<_>>();
        assert_eq!(calls.len(), 128);
        assert_eq!(
            calls
                .iter()
                .filter(|cursor| **cursor == "cursor-127")
                .count(),
            1
        );
        assert!(
            state.task_results[&TaskId::from_string("mcp")]
                .output
                .is_null()
        );
        provider.shutdown().unwrap();
    }

    #[test]
    fn scheduler_stops_on_unknown_real_sse_page_outcome_without_replay() {
        let temp = tempfile::tempdir().unwrap();
        let (url, calls, stop_server, server) = spawn_paged_sse_mcp_server(256, "cursor-127");
        let mut real = RealMcpProvider::sse(url).with_timeout(std::time::Duration::from_secs(5));
        real.connect().unwrap();
        let provider = Arc::new(IdentifiedRealMcpProvider {
            inner: real,
            identity: McpConnectionIdentity {
                server_name: "docs".to_string(),
                fingerprint: "real-sse-paged-fixture".to_string(),
                generation: 1,
            },
        });
        let event_log = SessionEventLog::new(temp.path().join("events.jsonl"));
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        registry.register_connected_mcp_provider("docs", provider.clone());
        assert!(registry.authorize_read_only_mcp_tool("mcp__docs__list_items"));
        let executor =
            Arc::new(CliTypedPlanExecutor::new(registry).with_mcp_page_ledger(event_log.clone()));
        let mcp_name = poem_mcp::build_mcp_tool_name("docs", "list_items");
        let plan = PlanIr {
            name: "real-sse-page-fault".to_string(),
            nodes: vec![
                PlanNode {
                    id: TaskId::from_string("gate"),
                    name: "gate".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::json!({"message": "gate"}),
                    },
                    dependencies: Vec::new(),
                    priority: 5,
                    resources: Vec::new(),
                },
                PlanNode {
                    id: TaskId::from_string("mcp"),
                    name: "mcp".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: mcp_name,
                        arguments: serde_json::json!({"query": "rust"}),
                    },
                    dependencies: Vec::new(),
                    priority: 1,
                    resources: vec!["network".to_string()],
                },
                PlanNode {
                    id: TaskId::from_string("high"),
                    name: "high".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Echo".to_string(),
                        arguments: serde_json::json!({"message": "high"}),
                    },
                    dependencies: vec![TaskId::from_string("gate")],
                    priority: 10,
                    resources: vec!["network".to_string()],
                },
            ],
            input: serde_json::Value::Null,
            max_parallel: 2,
        };
        let checkpoints = Arc::new(Mutex::new(Vec::new()));
        // 同步的 RealMcpProvider 会阻塞等待；在 current_thread 运行时里 poem-mcp 会拒绝这种调用
        // （避免死锁），所以这里必须用多线程运行时，调用才会真正发出去。
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).execute_with_controls(
                &plan,
                WorkflowCancellationToken::new(),
                Some(Arc::new(RecordingCheckpointSink {
                    checkpoints: checkpoints.clone(),
                })),
            ))
            .unwrap();
        // A server's readOnly/idempotent hints do not authorize replay after
        // a disconnect: the previous call may already have had side effects.
        // 调用必须真的发出过：否则“失败”可能只是被运行时保护拦下，并没有验证到断开后的行为。
        assert!(
            !calls.lock().unwrap().is_empty(),
            "the MCP call was never sent"
        );
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
        assert!(
            matches!(&state.task_results[&TaskId::from_string("mcp")].status,
            poem_workflow::TaskStatus::Failed(reason) if reason.contains("outcome_unknown"))
        );
        assert!(checkpoints.lock().unwrap().iter().any(|checkpoint| {
            checkpoint
                .continuations
                .get(&TaskId::from_string("mcp"))
                .is_some_and(|continuation| continuation.payload()["kind"] == MCP_CURSOR_KIND)
        }));
        assert_eq!(
            event_log
                .load_verified()
                .unwrap()
                .iter()
                .filter(|event| event.kind == MCP_PAGE_EVENT_KIND)
                .count(),
            127
        );
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 128);
        assert_eq!(
            calls
                .iter()
                .filter(|cursor| cursor.as_str() == "cursor-127")
                .count(),
            1
        );
        assert!(
            state.task_results[&TaskId::from_string("mcp")]
                .output
                .is_null()
        );
        drop(calls);
        stop_server.store(true, Ordering::SeqCst);
        provider.shutdown().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn cancelled_mcp_page_is_never_confirmed_in_page_ledger() {
        let temp = tempfile::tempdir().unwrap();
        let event_log = SessionEventLog::new(temp.path().join("events.jsonl"));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let executor = Arc::new(paged_mcp_executor(
            PagedMcpProvider::new(7, calls.clone()).cancelling_on("initial"),
            event_log.clone(),
        ));
        let plan = PlanIr {
            name: "cancel-unconfirmed-mcp-page".to_string(),
            nodes: vec![PlanNode {
                id: TaskId::from_string("mcp"),
                name: "mcp".to_string(),
                kind: PlanNodeKind::Tool {
                    name: poem_mcp::build_mcp_tool_name("docs", "list_items"),
                    arguments: serde_json::json!({"query": "rust"}),
                },
                dependencies: Vec::new(),
                priority: 1,
                resources: vec!["network".to_string()],
            }],
            input: serde_json::Value::Null,
            max_parallel: 1,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).execute_with_controls(
                &plan,
                WorkflowCancellationToken::new(),
                None,
            ))
            .unwrap();
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
        assert_eq!(calls.lock().unwrap().as_slice(), &["initial".to_string()]);
        assert!(
            event_log
                .load_verified()
                .unwrap()
                .iter()
                .all(|event| event.kind != MCP_PAGE_EVENT_KIND)
        );
    }

    #[test]
    fn mcp_resume_rejects_generation_schema_permission_and_page_tampering() {
        let temp = tempfile::tempdir().unwrap();
        let event_log = SessionEventLog::new(temp.path().join("events.jsonl"));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let baseline =
            paged_mcp_executor(PagedMcpProvider::new(7, calls.clone()), event_log.clone());
        let checkpoint = paged_mcp_checkpoint(&baseline, "page-1");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let changed_generation = Arc::new(paged_mcp_executor(
            PagedMcpProvider::new(8, calls.clone()),
            event_log.clone(),
        ));
        let state = runtime
            .block_on(
                TypedPlanEngine::new(changed_generation).resume_from_checkpoint(
                    &checkpoint,
                    WorkflowCancellationToken::new(),
                    None,
                ),
            )
            .unwrap();
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));

        let mut schema_provider = PagedMcpProvider::new(7, calls.clone());
        schema_provider.schema_extra = true;
        let state = runtime
            .block_on(
                TypedPlanEngine::new(Arc::new(paged_mcp_executor(
                    schema_provider,
                    event_log.clone(),
                )))
                .resume_from_checkpoint(
                    &checkpoint,
                    WorkflowCancellationToken::new(),
                    None,
                ),
            )
            .unwrap();
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));

        let mut permission_provider = PagedMcpProvider::new(7, calls.clone());
        permission_provider.idempotent = false;
        let state = runtime
            .block_on(
                TypedPlanEngine::new(Arc::new(paged_mcp_executor(
                    permission_provider,
                    event_log.clone(),
                )))
                .resume_from_checkpoint(
                    &checkpoint,
                    WorkflowCancellationToken::new(),
                    None,
                ),
            )
            .unwrap();
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));

        let mut tampered = checkpoint.clone();
        let continuation = tampered
            .continuations
            .get_mut(&TaskId::from_string("mcp"))
            .unwrap();
        let mut payload = continuation.payload().clone();
        payload["confirmed_page_chain_sha256"] = serde_json::json!("0".repeat(64));
        *continuation = TaskContinuation::new("test.mcp.cursor", payload).unwrap();
        let state = runtime
            .block_on(
                TypedPlanEngine::new(Arc::new(paged_mcp_executor(
                    PagedMcpProvider::new(7, calls),
                    event_log,
                )))
                .resume_from_checkpoint(
                    &tampered,
                    WorkflowCancellationToken::new(),
                    None,
                ),
            )
            .unwrap();
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
    }

    #[test]
    fn executor_dispatches_real_registry_tool() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let executor = CliTypedPlanExecutor::new(registry);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let output = runtime
            .block_on(executor.execute_tool("Echo", serde_json::json!({"message": "hello"})))
            .unwrap();
        assert!(output.to_string().contains("hello"));
    }

    #[test]
    fn production_preemption_capability_is_limited_to_safe_read_only_tools() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let executor = CliTypedPlanExecutor::new(registry);

        let mut read_only = TaskDef::new("echo", "echo", "tool");
        read_only.input = serde_json::json!({
            "name": "Echo",
            "arguments": {"message": "safe"}
        });
        assert!(executor.supports_cooperative_preemption(&read_only));

        let mut unknown = TaskDef::new("unknown", "unknown", "tool");
        unknown.input = serde_json::json!({"name": "Missing", "arguments": {}});
        assert!(!executor.supports_cooperative_preemption(&unknown));

        let mut agent = TaskDef::new("agent", "agent", "agent");
        agent.input = serde_json::json!({"agent_id": "reviewer", "prompt": "review"});
        assert!(!executor.supports_cooperative_preemption(&agent));
    }

    #[test]
    fn read_only_boundary_continuation_excludes_tool_arguments() {
        let task = TaskDef::new("echo", "echo", "tool");
        let continuation =
            CliTypedPlanExecutor::continuation_for_read_only_boundary(&task, "Echo").unwrap();
        assert_eq!(continuation.payload()["kind"], "read-only-tool-boundary");
        assert_eq!(continuation.payload()["tool_name"], "Echo");
        assert!(continuation.payload().get("arguments").is_none());
    }

    #[test]
    fn read_cursor_rejects_request_mismatch_without_persisting_content() {
        let task = TaskDef::new("read", "read", "tool");
        let arguments = serde_json::json!({
            "file_path": "src/main.rs",
            "offset": 1,
            "limit": 300
        });
        let cursor = ReadContinuationCursor {
            kind: READ_CURSOR_KIND.to_string(),
            task_id: task.id.as_str().to_string(),
            request_fingerprint: json_sha256(&arguments).unwrap(),
            original_offset: 1,
            requested_limit: 300,
            next_offset: 129,
            page_lines: READ_CURSOR_PAGE_LINES,
            prefix_sha256: "a".repeat(64),
            file_path: "src/main.rs".to_string(),
            file_version: "1:1".to_string(),
            total_lines: 300,
        };
        let continuation =
            TaskContinuation::new("test.read.cursor", serde_json::to_value(cursor).unwrap())
                .unwrap();
        assert!(continuation.payload().get("content").is_none());
        assert!(continuation.payload().get("authorization").is_none());
        assert!(
            parse_read_cursor(
                &continuation,
                &task,
                &json_sha256(&serde_json::json!({
                    "file_path": "src/main.rs",
                    "offset": 1,
                    "limit": 301
                }))
                .unwrap(),
            )
            .is_err()
        );
    }

    #[test]
    fn resume_paged_read_replays_prefix_and_rejects_file_change() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("large.txt");
        let original = (1..=300)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&file, &original).unwrap();
        let arguments = serde_json::json!({
            "file_path": file.to_string_lossy().to_string(),
            "offset": 1,
            "limit": 300
        });
        let plan = PlanIr {
            name: "resumable-read".to_string(),
            nodes: vec![PlanNode {
                id: TaskId::from_string("read"),
                name: "read".to_string(),
                kind: PlanNodeKind::Tool {
                    name: "Read".to_string(),
                    arguments: arguments.clone(),
                },
                dependencies: Vec::new(),
                priority: 0,
                resources: Vec::new(),
            }],
            input: serde_json::Value::Null,
            max_parallel: 1,
        };
        let workflow = plan.to_workflow().unwrap();
        let executor = Arc::new(CliTypedPlanExecutor::new(
            ToolRegistry::with_workspace_tools(temp.path().to_path_buf()).unwrap(),
        ));
        let first_page = executor
            .dispatch_read_page(
                executor
                    .next_tool_use("Read", read_page_arguments(&arguments, 1, 128).unwrap())
                    .unwrap(),
            )
            .unwrap();
        let mut hasher = Sha256::new();
        hash_read_part(&mut hasher, &first_page.content);
        let cursor = ReadContinuationCursor {
            kind: READ_CURSOR_KIND.to_string(),
            task_id: "read".to_string(),
            request_fingerprint: json_sha256(&arguments).unwrap(),
            original_offset: 1,
            requested_limit: 300,
            next_offset: 129,
            page_lines: READ_CURSOR_PAGE_LINES,
            prefix_sha256: sha256_digest_hex(hasher),
            file_path: first_page.file_path,
            file_version: first_page.file_version,
            total_lines: first_page.total_lines,
        };
        let mut continuations = std::collections::HashMap::new();
        continuations.insert(
            TaskId::from_string("read"),
            TaskContinuation::new("test.read.cursor", serde_json::to_value(cursor).unwrap())
                .unwrap(),
        );
        let checkpoint = WorkflowCheckpoint::new_with_continuations(
            workflow.clone(),
            WorkflowState::new(workflow.id.clone()),
            continuations,
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(
                TypedPlanEngine::new(executor.clone()).resume_from_checkpoint(
                    &checkpoint,
                    WorkflowCancellationToken::new(),
                    None,
                ),
            )
            .unwrap();
        assert_eq!(
            state.status,
            WorkflowStatus::Completed,
            "task results: {:?}",
            state.task_results
        );
        let content =
            &state.task_results[&TaskId::from_string("read")].output["content"]["file"]["content"];
        assert!(content.as_str().unwrap().contains("line 1"));
        assert!(content.as_str().unwrap().contains("line 300"));

        fs::write(&file, original.replacen("line 1", "changed", 1)).unwrap();
        let changed = runtime
            .block_on(TypedPlanEngine::new(executor).resume_from_checkpoint(
                &checkpoint,
                WorkflowCancellationToken::new(),
                None,
            ))
            .unwrap();
        assert!(matches!(changed.status, WorkflowStatus::Failed(_)));
    }

    #[test]
    fn scheduler_preempts_real_paged_read_and_persists_cursor() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("large.txt");
        let gate_file = temp.path().join("gate.txt");
        let high_file = temp.path().join("high.txt");
        let content = (1..=8192)
            .map(|line| format!("line {line} {}", "x".repeat(128)))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&file, content).unwrap();
        fs::write(&gate_file, "gate").unwrap();
        fs::write(&high_file, "high").unwrap();
        let plan = PlanIr {
            name: "preempt-real-read".to_string(),
            nodes: vec![
                PlanNode {
                    id: TaskId::from_string("gate"),
                    name: "gate".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Read".to_string(),
                        arguments: serde_json::json!({
                            "file_path": gate_file.to_string_lossy().to_string()
                        }),
                    },
                    dependencies: Vec::new(),
                    priority: 5,
                    resources: Vec::new(),
                },
                PlanNode {
                    id: TaskId::from_string("read"),
                    name: "read".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Read".to_string(),
                        arguments: serde_json::json!({
                            "file_path": file.to_string_lossy().to_string(),
                            "offset": 1,
                            "limit": 8192
                        }),
                    },
                    dependencies: Vec::new(),
                    priority: 1,
                    resources: vec!["workspace".to_string()],
                },
                PlanNode {
                    id: TaskId::from_string("high"),
                    name: "high".to_string(),
                    kind: PlanNodeKind::Tool {
                        name: "Read".to_string(),
                        arguments: serde_json::json!({
                            "file_path": high_file.to_string_lossy().to_string()
                        }),
                    },
                    dependencies: vec![TaskId::from_string("gate")],
                    priority: 10,
                    resources: vec!["workspace".to_string()],
                },
            ],
            input: serde_json::Value::Null,
            max_parallel: 2,
        };
        let executor = Arc::new(CliTypedPlanExecutor::new(
            ToolRegistry::with_workspace_tools(temp.path().to_path_buf()).unwrap(),
        ));
        let checkpoints = Arc::new(Mutex::new(Vec::new()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).execute_with_controls(
                &plan,
                WorkflowCancellationToken::new(),
                Some(Arc::new(RecordingCheckpointSink {
                    checkpoints: checkpoints.clone(),
                })),
            ))
            .unwrap();
        assert_eq!(
            state.status,
            WorkflowStatus::Completed,
            "task results: {:?}",
            state.task_results
        );
        let cursor_checkpoint = checkpoints
            .lock()
            .unwrap()
            .iter()
            .find(|checkpoint| {
                checkpoint
                    .continuations
                    .get(&TaskId::from_string("read"))
                    .is_some_and(|continuation| {
                        continuation.payload()["kind"] == READ_CURSOR_KIND
                            && continuation.payload()["next_offset"]
                                .as_u64()
                                .unwrap_or_default()
                                > 1
                    })
            })
            .cloned();
        assert!(cursor_checkpoint.is_some());
        let read_output =
            state.task_results[&TaskId::from_string("read")].output["content"]["file"]["content"]
                .as_str()
                .unwrap();
        assert!(read_output.contains("line 1 "));
        assert!(read_output.contains("line 8192 "));
    }

    #[test]
    fn cancelled_plan_does_not_dispatch_nodes() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let executor = Arc::new(CliTypedPlanExecutor::new(registry));
        let cancellation = WorkflowCancellationToken::new();
        cancellation.cancel();
        let plan = PlanIr {
            name: "cancelled".to_string(),
            nodes: vec![PlanNode {
                id: TaskId::from_string("echo"),
                name: "echo".to_string(),
                kind: PlanNodeKind::Tool {
                    name: "Echo".to_string(),
                    arguments: serde_json::json!({"message": "never"}),
                },
                dependencies: Vec::new(),
                priority: 0,
                resources: Vec::new(),
            }],
            input: serde_json::Value::Null,
            max_parallel: 1,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let state = runtime
            .block_on(TypedPlanEngine::new(executor).execute_with_cancellation(&plan, cancellation))
            .unwrap();
        assert_eq!(state.status, WorkflowStatus::Cancelled);
        assert!(state.task_results.is_empty());
    }

    #[test]
    fn versioned_plan_file_executes_through_cli_registry() {
        let temp = tempfile::tempdir().unwrap();
        let plan_path = temp.path().join("plan.json");
        fs::write(
            &plan_path,
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "plan": {
                    "name": "cli-real-registry",
                    "nodes": [{
                    "id": "read",
                    "name": "read plan",
                    "kind": {
                        "kind": "tool",
                        "name": "Read",
                        "arguments": {"file_path": "plan.json"}
                        },
                        "dependencies": [],
                        "priority": 10,
                        "resources": ["stdout"]
                    }],
                    "input": null,
                    "max_parallel": 1
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let output = execute_plan_file(&context, "plan.json", Some("plan-session")).unwrap();
        assert!(output.contains("cli-real-registry"), "{output}");
        assert!(output.contains("Completed"), "{output}");
        let resumed = resume_plan_session(&context, "plan-session").unwrap();
        assert!(resumed.contains("cli-real-registry"), "{resumed}");
        let event_log = SessionWorkflowCheckpointRepository::new(
            &context,
            &SessionId::new("plan-session").unwrap(),
            1,
        )
        .event_log;
        assert_eq!(
            event_log
                .load_verified()
                .unwrap()
                .iter()
                .filter(|event| event.kind == "workflow_checkpoint_saved")
                .count(),
            1
        );
    }

    #[test]
    fn resume_fails_closed_on_tampered_session_event_log() {
        let temp = tempfile::tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("tampered-plan").unwrap();
        let repository = SessionWorkflowCheckpointRepository::new(&context, &session_id, 1);
        fs::create_dir_all(repository.event_log.path().parent().unwrap()).unwrap();
        fs::write(repository.event_log.path(), "{\"broken\":true}\n").unwrap();
        let error = resume_plan_session(&context, session_id.as_str()).unwrap_err();
        assert_eq!(error.error_code(), "0xP0003052");
        assert!(matches!(error, CliError::SessionError { .. }));
    }

    #[test]
    fn canonical_session_event_roundtrips_durable_continuation() {
        let temp = tempfile::tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("durable-continuation").unwrap();
        let repository = SessionWorkflowCheckpointRepository::new(&context, &session_id, 1);
        let workflow = poem_workflow::WorkflowDef::new("durable")
            .with_task(TaskDef::new("read", "read", "tool"));
        let checkpoint = WorkflowCheckpoint::from_execution_with_continuations(
            &workflow,
            &WorkflowState::new(workflow.id.clone()),
            &std::collections::HashMap::from([(
                TaskId::from_string("read"),
                TaskContinuation::new(
                    "cli.typed-plan.read-only.read.Read",
                    serde_json::json!({
                        "kind": "read-only-tool-boundary",
                        "task_id": "read",
                        "tool_name": "Read"
                    }),
                )
                .unwrap(),
            )]),
        )
        .unwrap();
        repository.persist(&checkpoint).unwrap();
        let stored =
            SessionWorkflowCheckpointRepository::load_latest(&context, &session_id).unwrap();
        stored.checkpoint.validate().unwrap();
        assert_eq!(stored.document_version, 1);
        assert_eq!(
            stored.checkpoint.continuations[&TaskId::from_string("read")].payload()["tool_name"],
            "Read"
        );
    }

    fn persist_continuation_checkpoint(
        context: &CliContext,
        session_id: &SessionId,
        tool_name: &str,
        arguments: serde_json::Value,
    ) -> SessionWorkflowCheckpointRepository {
        let repository = SessionWorkflowCheckpointRepository::new(context, session_id, 1);
        let mut task = TaskDef::new("task", "task", "tool");
        task.input = serde_json::json!({"name": tool_name, "arguments": arguments});
        let workflow = poem_workflow::WorkflowDef::new("two-phase").with_task(task);
        let checkpoint = WorkflowCheckpoint::from_execution_with_continuations(
            &workflow,
            &WorkflowState::new(workflow.id.clone()),
            &std::collections::HashMap::from([(
                TaskId::from_string("task"),
                TaskContinuation::new(
                    format!("cli.typed-plan.read-only.task.{tool_name}"),
                    serde_json::json!({
                        "kind": "read-only-tool-boundary",
                        "task_id": "task",
                        "tool_name": tool_name
                    }),
                )
                .unwrap(),
            )]),
        )
        .unwrap();
        repository.persist(&checkpoint).unwrap();
        repository
    }

    #[test]
    fn resume_two_phase_records_success() {
        let _env = crate::test_env::lock();
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("input.txt"), "hello").unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("resume-success").unwrap();
        let repository = persist_continuation_checkpoint(
            &context,
            &session_id,
            "Read",
            serde_json::json!({"file_path": "input.txt"}),
        );
        let output = resume_plan_session(&context, session_id.as_str()).unwrap();
        assert!(output.contains("Completed"));
        let projection = load_workflow_continuation_projection(&repository.event_log).unwrap();
        assert!(projection.transitions.iter().any(|transition| {
            transition.status == poem_session::WorkflowContinuationStatus::ResumeRequested
        }));
        assert!(projection.transitions.iter().any(|transition| {
            transition.status == poem_session::WorkflowContinuationStatus::ResumeSucceeded
        }));
    }

    #[test]
    fn resume_two_phase_records_failure() {
        let temp = tempfile::tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("resume-failure").unwrap();
        let repository = persist_continuation_checkpoint(
            &context,
            &session_id,
            "MissingTool",
            serde_json::json!({}),
        );
        assert!(resume_plan_session(&context, session_id.as_str()).is_err());
        let projection = load_workflow_continuation_projection(&repository.event_log).unwrap();
        assert!(projection.transitions.iter().any(|transition| {
            transition.status == poem_session::WorkflowContinuationStatus::ResumeFailed
        }));
    }

    #[test]
    fn terminal_action_rejects_old_checkpoint_resume() {
        let temp = tempfile::tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("discarded-resume").unwrap();
        let repository = persist_continuation_checkpoint(
            &context,
            &session_id,
            "Read",
            serde_json::json!({"file_path": "input.txt"}),
        );
        execute_workflow_continuation_action(
            &repository.event_log,
            "task",
            1,
            WorkflowContinuationAction::Discard,
        )
        .unwrap();
        let error = resume_plan_session(&context, session_id.as_str()).unwrap_err();
        assert!(matches!(error, CliError::SessionError { .. }));
    }
}
