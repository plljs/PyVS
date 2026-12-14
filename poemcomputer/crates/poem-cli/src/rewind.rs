//! 回退对话命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_permission::PathGuard;
use poem_protocol::{ContentBlock, Message, ToolResultContentBlock};
use poem_session::{RollbackReversibility, RollbackWarning};
use poem_session::{atomic_write_bytes, atomic_write_text};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// 渲染回退命令输出。
///
/// TS `/rewind` 是本地交互命令：调用 `context.openMessageSelector()` 并返回 `skip`。
/// 非 TUI CLI 没有 MessageSelector/AppState 回调，因此保持 fail-closed。
pub fn render_rewind(_context: &mut CliContext, steps: Option<u32>) -> Result<String, CliError> {
    if steps.is_some() {
        return Err(CliError::Config {
            reason: t("cli.rewind.stepsNotAccepted"),
        });
    }
    Err(CliError::Config {
        reason: t("cli.rewind.requiresTui"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FileState {
    Absent,
    Content {
        text: String,
        encoding: FileEncoding,
        line_endings: FileLineEndings,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileEncoding {
    Utf8,
    Utf16Le,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileLineEndings {
    Lf,
    Crlf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CheckpointState {
    Absent,
    Content(String),
}

#[derive(Debug)]
struct FileCheckpoint {
    path: PathBuf,
    before: CheckpointState,
    after: CheckpointState,
}

#[derive(Debug, Clone)]
struct ToolResultRecord {
    content: String,
    is_error: bool,
}

#[derive(Debug, Default)]
struct RemovedToolRecords {
    names: HashMap<String, String>,
    inputs: HashMap<String, String>,
    results: HashMap<String, ToolResultRecord>,
    order: Vec<String>,
}

/// Read-only analysis used by both the TUI and GUI before any state is changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackAnalysis {
    /// Number of distinct file resources with a verified checkpoint.
    pub restorable_file_count: usize,
    /// Operations that cannot be restored automatically.
    pub warnings: Vec<RollbackWarning>,
}

impl RollbackAnalysis {
    /// Whether strict rollback must stop before mutating anything.
    pub fn requires_manual_intervention(&self) -> bool {
        !self.warnings.is_empty()
    }
}

/// Files changed by a completed restore, retaining enough state to compensate
/// the restore if transcript persistence fails afterwards.
#[derive(Debug)]
pub struct FileRestoreReport {
    original_states: HashMap<PathBuf, FileState>,
    restored_states: HashMap<PathBuf, FileState>,
}

impl FileRestoreReport {
    /// Number of files whose content/existence changed.
    pub fn changed_file_count(&self) -> usize {
        self.original_states
            .iter()
            .filter(|(path, before)| {
                self.restored_states
                    .get(*path)
                    .is_some_and(|after| !same_file_content(before, after))
            })
            .count()
    }

    /// Compensate a successful restore when a later transaction step fails.
    pub fn compensate(&self) -> Result<(), CliError> {
        let mut errors = Vec::new();
        for (path, state) in &self.original_states {
            if let Err(error) = write_file_state(path, state) {
                errors.push(error.to_string());
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(rewind_error(t_with_params(
                "cli.rewind.compensateFailed",
                &[("errors", errors.join("; ").as_str())],
            )))
        }
    }
}

/// Analyze the effects represented by a range of protocol messages.
///
/// This is deliberately conservative. A tool is considered automatically
/// restorable only when the file tool result contains a complete checkpoint.
/// Unknown tools are surfaced to the user instead of being silently ignored.
pub fn analyze_removed_messages(removed_messages: &[Message]) -> RollbackAnalysis {
    let records = collect_tool_records(removed_messages);

    let mut warnings = Vec::new();
    let mut restorable_paths = HashSet::new();
    for tool_id in &records.order {
        let Some(tool_name) = records.names.get(tool_id) else {
            continue;
        };
        if is_read_only_tool(tool_name) {
            continue;
        }

        if is_file_mutation_tool(tool_name) {
            let Some(result) = records.results.get(tool_id) else {
                warnings.push(RollbackWarning::new(
                    tool_name,
                    tool_resource(records.inputs.get(tool_id).map(String::as_str)),
                    t("cli.rewind.fileResultMissing"),
                    t("cli.rewind.inspectAndRestore"),
                    RollbackReversibility::Unknown,
                ));
                continue;
            };
            if result.is_error {
                continue;
            }
            match parse_file_checkpoint(tool_name, &result.content) {
                Ok(checkpoint) => {
                    restorable_paths.insert(checkpoint.path);
                }
                Err(error) => warnings.push(RollbackWarning::new(
                    tool_name,
                    tool_resource(records.inputs.get(tool_id).map(String::as_str)),
                    error.to_string(),
                    t("cli.rewind.inspectAndRestore"),
                    RollbackReversibility::Unknown,
                )),
            }
            continue;
        }

        let reversibility = if is_known_irreversible_tool(tool_name) {
            RollbackReversibility::Irreversible
        } else {
            RollbackReversibility::Unknown
        };
        warnings.push(RollbackWarning::new(
            tool_name,
            tool_resource(records.inputs.get(tool_id).map(String::as_str)),
            irreversible_reason(tool_name),
            manual_action(tool_name),
            reversibility,
        ));
    }

    RollbackAnalysis {
        restorable_file_count: restorable_paths.len(),
        warnings,
    }
}

fn collect_tool_records(messages: &[Message]) -> RemovedToolRecords {
    let mut records = RemovedToolRecords::default();
    for message in messages {
        for block in &message.content {
            match block {
                ContentBlock::ToolUse {
                    id,
                    name,
                    input_json,
                } => {
                    let id = id.as_str().to_string();
                    if !records.names.contains_key(&id) {
                        records.order.push(id.clone());
                    }
                    records.names.insert(id.clone(), name.clone());
                    records.inputs.insert(id, input_json.clone());
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    records.results.insert(
                        tool_use_id.as_str().to_string(),
                        ToolResultRecord {
                            content: content.clone(),
                            is_error: *is_error,
                        },
                    );
                }
                ContentBlock::ToolResultBlocks {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let text = content
                        .iter()
                        .filter_map(|block| match block {
                            ToolResultContentBlock::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    records.results.insert(
                        tool_use_id.as_str().to_string(),
                        ToolResultRecord {
                            content: text,
                            is_error: *is_error,
                        },
                    );
                }
                _ => {}
            }
        }
    }
    records
}

/// 恢复将被 `/rewind` 丢弃的文件工具调用。
///
/// 只有显式启用 `fileCheckpointingEnabled` 时才执行。所有目标都会先经过与工具相同的
/// 路径边界校验，并验证磁盘内容仍等于工具执行后的内容；用户在工具执行后手动修改过
/// 文件时会拒绝回退，避免覆盖用户工作。
pub fn restore_file_checkpoints(
    context: &CliContext,
    removed_messages: &[Message],
) -> Result<usize, CliError> {
    Ok(restore_file_checkpoints_transaction(context, removed_messages)?.changed_file_count())
}

/// Restore file checkpoints and retain a compensation record for the caller's
/// larger transcript transaction.
pub fn restore_file_checkpoints_transaction(
    context: &CliContext,
    removed_messages: &[Message],
) -> Result<FileRestoreReport, CliError> {
    if !context
        .runtime_config
        .project
        .file_checkpointing_enabled
        .unwrap_or(true)
    {
        return Ok(FileRestoreReport {
            original_states: HashMap::new(),
            restored_states: HashMap::new(),
        });
    }

    let records = collect_tool_records(removed_messages);

    let guard = rewind_path_guard(context)?;
    let mut checkpoints = Vec::new();
    for tool_id in &records.order {
        let Some(tool_name) = records.names.get(tool_id) else {
            continue;
        };
        if !is_file_mutation_tool(tool_name) {
            continue;
        }
        let Some(result) = records.results.get(tool_id) else {
            continue;
        };
        if result.is_error {
            continue;
        }
        let checkpoint = parse_file_checkpoint(tool_name, &result.content)?;
        let guarded = guard.guard_resolve(&checkpoint.path).map_err(|error| {
            rewind_error(t_with_params(
                "cli.rewind.pathOutsideRoots",
                &[
                    ("path", checkpoint.path.display().to_string().as_str()),
                    ("error", error.to_string().as_str()),
                ],
            ))
        })?;
        checkpoints.push(FileCheckpoint {
            path: guarded.normalized,
            ..checkpoint
        });
    }
    if checkpoints.is_empty() {
        return Ok(FileRestoreReport {
            original_states: HashMap::new(),
            restored_states: HashMap::new(),
        });
    }

    // 先在内存中反向重放并校验整个链，保证不会只恢复一半才发现外部修改。
    let mut current_states = HashMap::<PathBuf, FileState>::new();
    let mut target_states = HashMap::<PathBuf, FileState>::new();
    for checkpoint in checkpoints.iter().rev() {
        if !target_states.contains_key(&checkpoint.path) {
            let state = read_file_state(&checkpoint.path)?;
            current_states.insert(checkpoint.path.clone(), state.clone());
            target_states.insert(checkpoint.path.clone(), state);
        }
        let Some(state) = target_states.get_mut(&checkpoint.path) else {
            return Err(rewind_error(t("cli.rewind.stateNotInitialized")));
        };
        if !checkpoint_matches_file_state(&checkpoint.after, state) {
            return Err(rewind_error(t_with_params(
                "cli.rewind.fileChangedAfterOperation",
                &[("path", checkpoint.path.display().to_string().as_str())],
            )));
        }
        *state = checkpoint_state_to_file_state(&checkpoint.before, state);
    }

    let mut applied = Vec::<PathBuf>::new();
    for (path, target) in &target_states {
        if current_states
            .get(path)
            .is_some_and(|current| same_file_content(current, target))
        {
            continue;
        }
        if let Err(error) = write_file_state(path, target) {
            for rollback_path in applied.iter().rev() {
                if let Some(original) = current_states.get(rollback_path) {
                    let _ = write_file_state(rollback_path, original);
                }
            }
            return Err(error);
        }
        applied.push(path.clone());
    }
    Ok(FileRestoreReport {
        original_states: current_states,
        restored_states: target_states,
    })
}

fn is_file_mutation_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "write" | "edit" | "multiedit"
    )
}

fn is_read_only_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "read"
            | "glob"
            | "grep"
            | "lsp"
            | "websearch"
            | "webfetch"
            | "fetch"
            | "taskoutput"
            | "taskget"
            | "tasklist"
            | "todoread"
            | "configread"
            | "toolsearch"
    )
}

fn is_known_irreversible_tool(tool_name: &str) -> bool {
    let lower = tool_name.to_ascii_lowercase();
    lower.contains("bash")
        || lower.contains("shell")
        || lower.contains("powershell")
        || lower.contains("repl")
        || lower.contains("browser")
        || lower.contains("mcp")
        || lower.contains("remote")
        || lower.contains("agent")
        || lower.contains("notebookedit")
        || matches!(
            lower.as_str(),
            "todowrite"
                | "config"
                | "configwrite"
                | "task"
                | "taskcreate"
                | "taskupdate"
                | "taskstop"
                | "teamcreate"
                | "teamdelete"
                | "teamrename"
                | "sendmessage"
                | "enterplanmode"
                | "exitplanmode"
        )
}

fn irreversible_reason(tool_name: &str) -> String {
    if is_known_irreversible_tool(tool_name) {
        t_with_params("cli.rewind.mayChangeOutside", &[("tool", tool_name)])
    } else {
        t_with_params("cli.rewind.noUndoRecord", &[("tool", tool_name)])
    }
}

fn manual_action(tool_name: &str) -> String {
    if is_known_irreversible_tool(tool_name) {
        t_with_params("cli.rewind.undoExternalManually", &[("tool", tool_name)])
    } else {
        t("cli.rewind.determineResourceManually")
    }
}

fn tool_resource(input_json: Option<&str>) -> String {
    let Some(input_json) = input_json else {
        return t("cli.rewind.resourceNotReported");
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(input_json) else {
        return t("cli.rewind.resourceNotReported");
    };
    for key in [
        "file_path",
        "filePath",
        "path",
        "command",
        "url",
        "uri",
        "id",
    ] {
        if let Some(value) = value.get(key).and_then(serde_json::Value::as_str) {
            if !value.trim().is_empty() {
                return value.to_string();
            }
        }
    }
    t("cli.rewind.resourceNotReported")
}

fn rewind_path_guard(context: &CliContext) -> Result<PathGuard, CliError> {
    let mut roots = vec![context.workspace_root.clone()];
    roots.extend(context.additional_working_dirs.iter().map(|root| {
        let path = PathBuf::from(root);
        if path.is_absolute() {
            path
        } else {
            context.workspace_root.join(path)
        }
    }));
    PathGuard::new(roots).map_err(|error| rewind_error(error.to_string()))
}

fn parse_file_checkpoint(tool_name: &str, content: &str) -> Result<FileCheckpoint, CliError> {
    let output: serde_json::Value = serde_json::from_str(content).map_err(|error| {
        rewind_error(t_with_params(
            "cli.rewind.resultNotRestorable",
            &[("tool", tool_name), ("error", error.to_string().as_str())],
        ))
    })?;
    let path = output
        .get("filePath")
        .and_then(serde_json::Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            rewind_error(t_with_params(
                "cli.rewind.checkpointMissingFilePath",
                &[("tool", tool_name)],
            ))
        })?;
    let lower_name = tool_name.to_ascii_lowercase();

    let before = match output.get("originalFile") {
        Some(serde_json::Value::String(content)) => {
            CheckpointState::Content(normalize_text(content))
        }
        Some(serde_json::Value::Null) => CheckpointState::Absent,
        None => {
            return Err(rewind_error(t_with_params(
                "cli.rewind.checkpointMissingOriginal",
                &[("tool", tool_name)],
            )));
        }
        _ => {
            return Err(rewind_error(t_with_params(
                "cli.rewind.checkpointInvalidOriginal",
                &[("tool", tool_name)],
            )));
        }
    };

    let after = match lower_name.as_str() {
        "write" => CheckpointState::Content(normalize_text(
            output
                .get("content")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| rewind_error(t("cli.rewind.writeMissingContent")))?,
        )),
        "edit" => CheckpointState::Content(apply_edit_checkpoint(
            content_from_checkpoint_state(&before),
            &output,
        )?),
        "multiedit" => {
            let mut updated = content_from_checkpoint_state(&before).to_string();
            let edits = output
                .get("edits")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| rewind_error(t("cli.rewind.multiEditMissingEdits")))?;
            for edit in edits {
                updated = apply_multi_edit_checkpoint(&updated, edit)?;
            }
            CheckpointState::Content(normalize_text(&updated))
        }
        _ => {
            return Err(rewind_error(t_with_params(
                "cli.rewind.unsupportedTool",
                &[("tool", tool_name)],
            )));
        }
    };
    Ok(FileCheckpoint {
        path,
        before,
        after,
    })
}

fn content_from_checkpoint_state(state: &CheckpointState) -> &str {
    match state {
        CheckpointState::Absent => "",
        CheckpointState::Content(content) => content,
    }
}

fn apply_edit_checkpoint(original: &str, edit: &serde_json::Value) -> Result<String, CliError> {
    let old = edit
        .get("oldString")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| rewind_error(t("cli.rewind.editMissingOld")))?;
    let new = edit
        .get("newString")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| rewind_error(t("cli.rewind.editMissingNew")))?;
    if old.is_empty() {
        if original.trim().is_empty() {
            return Ok(new.to_string());
        }
        return Err(rewind_error(t("cli.rewind.editEmptyOldNonEmptyFile")));
    }
    if !original.contains(old) {
        return Err(rewind_error(t("cli.rewind.editCannotReproduce")));
    }
    if edit
        .get("replaceAll")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        Ok(original.replace(old, new))
    } else {
        Ok(original.replacen(old, new, 1))
    }
}

fn apply_multi_edit_checkpoint(
    original: &str,
    edit: &serde_json::Value,
) -> Result<String, CliError> {
    let old = edit
        .get("oldString")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| rewind_error(t("cli.rewind.multiEditMissingOld")))?;
    let new = edit
        .get("newString")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| rewind_error(t("cli.rewind.multiEditMissingNew")))?;
    if old.is_empty() {
        return Ok(new.to_string());
    }
    if !original.contains(old) {
        return Err(rewind_error(t("cli.rewind.multiEditCannotReproduce")));
    }
    if edit
        .get("replaceAll")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        Ok(original.replace(old, new))
    } else {
        Ok(original.replacen(old, new, 1))
    }
}

fn normalize_text(content: &str) -> String {
    content.replace("\r\n", "\n")
}

fn checkpoint_matches_file_state(checkpoint: &CheckpointState, state: &FileState) -> bool {
    match (checkpoint, state) {
        (CheckpointState::Absent, FileState::Absent) => true,
        (CheckpointState::Content(expected), FileState::Content { text, .. }) => expected == text,
        _ => false,
    }
}

fn checkpoint_state_to_file_state(
    checkpoint: &CheckpointState,
    current_state: &FileState,
) -> FileState {
    match checkpoint {
        CheckpointState::Absent => FileState::Absent,
        CheckpointState::Content(text) => {
            let (encoding, line_endings) = match current_state {
                FileState::Content {
                    encoding,
                    line_endings,
                    ..
                } => (*encoding, *line_endings),
                FileState::Absent => (FileEncoding::Utf8, FileLineEndings::Lf),
            };
            FileState::Content {
                text: text.clone(),
                encoding,
                line_endings,
            }
        }
    }
}

fn read_file_state(path: &Path) -> Result<FileState, CliError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FileState::Absent);
        }
        Err(error) => {
            return Err(rewind_error(t_with_params(
                "cli.rewind.cannotReadTarget",
                &[
                    ("path", path.display().to_string().as_str()),
                    ("error", error.to_string().as_str()),
                ],
            )));
        }
    };
    decode_file_state(&bytes, path)
}

fn decode_file_state(bytes: &[u8], path: &Path) -> Result<FileState, CliError> {
    let (encoding, raw_text) = if bytes.starts_with(&[0xff, 0xfe]) {
        let body = &bytes[2..];
        if !body.len().is_multiple_of(2) {
            return Err(rewind_error(t_with_params(
                "cli.rewind.utf16OddLength",
                &[("path", path.display().to_string().as_str())],
            )));
        }
        let units = body
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        let text = String::from_utf16(&units).map_err(|_| {
            rewind_error(t_with_params(
                "cli.rewind.utf16InvalidText",
                &[("path", path.display().to_string().as_str())],
            ))
        })?;
        (FileEncoding::Utf16Le, text)
    } else {
        (
            FileEncoding::Utf8,
            String::from_utf8(bytes.to_vec()).map_err(|_| {
                rewind_error(t_with_params(
                    "cli.rewind.utf8InvalidText",
                    &[("path", path.display().to_string().as_str())],
                ))
            })?,
        )
    };
    let line_endings = detect_line_endings(&raw_text);
    Ok(FileState::Content {
        text: normalize_text(&raw_text),
        encoding,
        line_endings,
    })
}

fn detect_line_endings(content: &str) -> FileLineEndings {
    let mut crlf_count = 0usize;
    let mut lf_count = 0usize;
    let mut previous = None;
    for character in content.chars() {
        if character == '\n' {
            if previous == Some('\r') {
                crlf_count += 1;
            } else {
                lf_count += 1;
            }
        }
        previous = Some(character);
    }
    if crlf_count > lf_count {
        FileLineEndings::Crlf
    } else {
        FileLineEndings::Lf
    }
}

fn render_line_endings(content: &str, line_endings: FileLineEndings) -> String {
    let normalized = normalize_text(content);
    match line_endings {
        FileLineEndings::Lf => normalized,
        FileLineEndings::Crlf => normalized.replace('\n', "\r\n"),
    }
}

fn same_file_content(left: &FileState, right: &FileState) -> bool {
    match (left, right) {
        (FileState::Absent, FileState::Absent) => true,
        (FileState::Content { text: left, .. }, FileState::Content { text: right, .. }) => {
            left == right
        }
        _ => false,
    }
}

fn write_file_state(path: &Path, state: &FileState) -> Result<(), CliError> {
    match state {
        FileState::Content {
            text,
            encoding,
            line_endings,
        } => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    rewind_error(t_with_params(
                        "cli.rewind.cannotCreateDirectory",
                        &[
                            ("path", parent.display().to_string().as_str()),
                            ("error", error.to_string().as_str()),
                        ],
                    ))
                })?;
            }
            let content = render_line_endings(text, *line_endings);
            match encoding {
                FileEncoding::Utf8 => atomic_write_text(path, &content).map_err(|error| {
                    rewind_error(t_with_params(
                        "cli.rewind.cannotRestore",
                        &[
                            ("path", path.display().to_string().as_str()),
                            ("error", error.to_string().as_str()),
                        ],
                    ))
                }),
                FileEncoding::Utf16Le => {
                    let mut bytes = vec![0xff, 0xfe];
                    for unit in content.encode_utf16() {
                        bytes.extend_from_slice(&unit.to_le_bytes());
                    }
                    atomic_write_bytes(path, &bytes).map_err(|error| {
                        rewind_error(t_with_params(
                            "cli.rewind.cannotRestore",
                            &[
                                ("path", path.display().to_string().as_str()),
                                ("error", error.to_string().as_str()),
                            ],
                        ))
                    })
                }
            }
        }
        FileState::Absent => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(rewind_error(t_with_params(
                "cli.rewind.cannotRemove",
                &[
                    ("path", path.display().to_string().as_str()),
                    ("error", error.to_string().as_str()),
                ],
            ))),
        },
    }
}

fn rewind_error(reason: impl Into<String>) -> CliError {
    let reason: String = reason.into();
    CliError::Config {
        reason: t_with_params("cli.rewind.errorPrefix", &[("reason", reason.as_str())]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{MessageRole, ToolResultContentBlock, ToolUseId};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn checkpoint_context() -> (CliContext, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "poem-rewind-checkpoint-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(&root);
        context.runtime_config.project.file_checkpointing_enabled = Some(true);
        (context, root)
    }

    fn tool_use_message(id: &str, name: &str) -> Message {
        Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id: ToolUseId::new(id).unwrap(),
                name: name.to_string(),
                input_json: "{}".to_string(),
            }],
        )
    }

    fn tool_result_message(id: &str, content: serde_json::Value) -> Message {
        Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new(id).unwrap(),
                content: content.to_string(),
                is_error: false,
            }],
        )
    }

    fn structured_tool_result_message(id: &str, text: &str) -> Message {
        Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResultBlocks {
                tool_use_id: ToolUseId::new(id).unwrap(),
                content: vec![ToolResultContentBlock::Text {
                    text: text.to_string(),
                }],
                is_error: false,
            }],
        )
    }

    fn utf16le_bom_bytes(content: &str) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xfe];
        for unit in content.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn rewind_rejects_step_arguments() {
        let mut context = CliContext::snapshot();
        let error = render_rewind(&mut context, Some(1)).unwrap_err();
        assert!(error.to_string().contains("does not accept step"));
    }

    #[test]
    fn rewind_non_tui_fails_closed() {
        let mut context = CliContext::snapshot();
        let error = render_rewind(&mut context, None).unwrap_err();
        assert!(error.to_string().contains("MessageSelector"));
        assert!(error.to_string().contains("will not claim"));
    }

    #[test]
    fn rewind_restores_chained_write_and_edit_to_absent_file() {
        let (context, root) = checkpoint_context();
        let path = root.join("created.txt");
        std::fs::write(&path, "goodbye").unwrap();
        let messages = vec![
            tool_use_message("write-1", "Write"),
            tool_result_message(
                "write-1",
                serde_json::json!({
                    "type": "create",
                    "filePath": path,
                    "content": "hello",
                    "originalFile": null
                }),
            ),
            tool_use_message("edit-1", "Edit"),
            tool_result_message(
                "edit-1",
                serde_json::json!({
                    "filePath": path,
                    "originalFile": "hello",
                    "oldString": "hello",
                    "newString": "goodbye",
                    "replaceAll": false
                }),
            ),
        ];

        assert_eq!(restore_file_checkpoints(&context, &messages).unwrap(), 1);
        assert!(!path.exists());
    }

    #[test]
    fn rewind_refuses_to_overwrite_user_changes() {
        let (context, root) = checkpoint_context();
        let path = root.join("changed.txt");
        std::fs::write(&path, "user change").unwrap();
        let messages = vec![
            tool_use_message("write-1", "Write"),
            tool_result_message(
                "write-1",
                serde_json::json!({
                    "type": "update",
                    "filePath": path,
                    "content": "tool output",
                    "originalFile": "before"
                }),
            ),
        ];

        let error = restore_file_checkpoints(&context, &messages).unwrap_err();
        assert!(error.to_string().contains("changed after"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "user change");
    }

    #[test]
    fn rollback_analysis_requires_manual_intervention_for_shell_effects() {
        let messages = vec![
            tool_use_message("shell-1", "PowerShell"),
            tool_result_message(
                "shell-1",
                serde_json::json!({
                    "stdout": "created external resource",
                    "exitCode": 0
                }),
            ),
        ];
        let analysis = analyze_removed_messages(&messages);
        assert!(analysis.requires_manual_intervention());
        assert_eq!(analysis.warnings.len(), 1);
        assert_eq!(
            analysis.warnings[0].reversibility,
            RollbackReversibility::Irreversible
        );
    }

    #[test]
    fn rollback_analysis_counts_verified_file_checkpoints() {
        let messages = vec![
            tool_use_message("write-1", "Write"),
            tool_result_message(
                "write-1",
                serde_json::json!({
                    "type": "create",
                    "filePath": "notes.txt",
                    "content": "hello",
                    "originalFile": null
                }),
            ),
        ];
        let analysis = analyze_removed_messages(&messages);
        assert_eq!(analysis.restorable_file_count, 1);
        assert!(analysis.warnings.is_empty());
    }

    #[test]
    fn rollback_analysis_preserves_tool_use_order_and_reads_structured_results() {
        let first = serde_json::json!({
            "type": "create",
            "filePath": "first.txt",
            "content": "first",
            "originalFile": null
        });
        let second = serde_json::json!({
            "type": "create",
            "filePath": "second.txt",
            "content": "second",
            "originalFile": null
        });
        let messages = vec![
            tool_use_message("write-1", "Write"),
            structured_tool_result_message("write-1", &first.to_string()),
            tool_use_message("shell-1", "Shell"),
            tool_result_message("shell-1", serde_json::json!({"command": "touch"})),
            tool_use_message("write-2", "write"),
            structured_tool_result_message("write-2", &second.to_string()),
        ];

        let analysis = analyze_removed_messages(&messages);
        assert_eq!(analysis.restorable_file_count, 2);
        assert_eq!(analysis.warnings.len(), 1);
        assert_eq!(analysis.warnings[0].tool_name, "Shell");
    }

    #[test]
    fn edit_checkpoint_can_recreate_a_file_from_empty_old_text() {
        let (context, root) = checkpoint_context();
        let path = root.join("created-by-edit.txt");
        std::fs::write(&path, "created").unwrap();
        let messages = vec![
            tool_use_message("edit-1", "edit"),
            tool_result_message(
                "edit-1",
                serde_json::json!({
                    "filePath": path,
                    "originalFile": null,
                    "oldString": "",
                    "newString": "created",
                    "replaceAll": false
                }),
            ),
        ];

        assert_eq!(restore_file_checkpoints(&context, &messages).unwrap(), 1);
        assert!(!path.exists());
    }

    #[test]
    fn multi_edit_checkpoint_can_recreate_a_file_from_empty_old_text() {
        let (context, root) = checkpoint_context();
        let path = root.join("created-by-multi-edit.txt");
        std::fs::write(&path, "created").unwrap();
        let messages = vec![
            tool_use_message("multi-1", "MULTIEDIT"),
            tool_result_message(
                "multi-1",
                serde_json::json!({
                    "filePath": path,
                    "originalFile": "",
                    "edits": [{
                        "oldString": "",
                        "newString": "created",
                        "replaceAll": false
                    }]
                }),
            ),
        ];

        assert_eq!(restore_file_checkpoints(&context, &messages).unwrap(), 1);
        assert!(path.exists());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "");
    }

    #[test]
    fn rewind_preserves_utf16le_and_crlf_when_restoring_text() {
        let (context, root) = checkpoint_context();
        let path = root.join("encoded.txt");
        std::fs::write(&path, utf16le_bom_bytes("after\r\nvalue")).unwrap();
        let messages = vec![
            tool_use_message("edit-1", "Edit"),
            tool_result_message(
                "edit-1",
                serde_json::json!({
                    "filePath": path,
                    "originalFile": "before\nvalue",
                    "oldString": "before",
                    "newString": "after",
                    "replaceAll": false
                }),
            ),
        ];

        assert_eq!(restore_file_checkpoints(&context, &messages).unwrap(), 1);
        let bytes = std::fs::read(path).unwrap();
        assert!(bytes.starts_with(&[0xff, 0xfe]));
        let restored = decode_utf16le_for_test(&bytes);
        assert_eq!(restored, "before\r\nvalue");
    }

    #[test]
    fn changed_file_count_ignores_encoding_and_line_ending_metadata() {
        let before = FileState::Content {
            text: "same\ntext".to_string(),
            encoding: FileEncoding::Utf8,
            line_endings: FileLineEndings::Lf,
        };
        let after = FileState::Content {
            text: "same\ntext".to_string(),
            encoding: FileEncoding::Utf16Le,
            line_endings: FileLineEndings::Crlf,
        };
        assert!(same_file_content(&before, &after));
    }

    fn decode_utf16le_for_test(bytes: &[u8]) -> String {
        assert!(bytes.starts_with(&[0xff, 0xfe]));
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        String::from_utf16(&units).unwrap()
    }
}
