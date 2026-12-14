//! apply_patch 工具实现。
//!
//! 提供基于 tree-sitter bash 的 heredoc 提取 + unified diff 解析：
//! - 从 shell 脚本中提取 `apply_patch <<'EOF'...\nEOF` heredoc
//! - 解析 `*** Begin Patch` 格式 + unified diff
//! - 应用 patch 到目标文件（真实文件 I/O）
//!
//! 参考：Codex `apply-patch/src/lib.rs`。

use poem_file_tools::{AppliedPatchDelta, FileChange};
use poem_i18n::t_with_params;
use poem_permission::PathGuard;
use poem_protocol::{ToolResult, ToolUse};
use poem_tools::{Tool, ToolError, ToolExecution};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::sync::LazyLock;
use tracing::{debug, warn};
use tree_sitter::{Parser, Query, QueryCursor};

// ─────────────────────────────────────────────────────────────────────────────
// Patch 解析结构
// ─────────────────────────────────────────────────────────────────────────────

/// Patch 操作类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PatchOperation {
    UpdateFile { path: String, hunks: Vec<Hunk> },
    CreateFile { path: String, content: String },
    DeleteFile { path: String },
}

/// Hunk 类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Hunk {
    Add { line: String },
    Delete { line: String },
    Context { line: String },
}

/// Patch 解析结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedPatch {
    pub operations: Vec<PatchOperation>,
}

// ─────────────────────────────────────────────────────────────────────────────
// Heredoc 提取（tree-sitter bash）
// ─────────────────────────────────────────────────────────────────────────────

/// tree-sitter bash Query：匹配 apply_patch heredoc。
static APPLY_PATCH_QUERY: LazyLock<Query> = LazyLock::new(|| {
    let language = tree_sitter_bash::language();
    Query::new(
        language,
        r#"
        (program
          .
          (redirected_statement
            body: (command
              name: (command_name (word) @cmd_name)
            )
            (#eq? @cmd_name "apply_patch")
            redirect: (heredoc_redirect
              (heredoc_body) @heredoc_body
              (heredoc_end)
            )
          )
        )
    "#,
    )
    .expect("valid tree-sitter bash query")
});

/// 从 shell 脚本中提取 apply_patch heredoc body。
///
/// 返回 `(heredoc_body, Option<workdir>)`，workdir 暂不提取。
pub fn extract_apply_patch_heredoc(script: &str) -> Option<(String, Option<String>)> {
    let mut parser = Parser::new();
    parser
        .set_language(tree_sitter_bash::language())
        .expect("valid bash language");

    let tree = parser.parse(script, None)?;
    let root = tree.root_node();

    let mut cursor = QueryCursor::new();
    let matches: Vec<_> = cursor
        .matches(&APPLY_PATCH_QUERY, root, script.as_bytes())
        .collect();

    for m in matches {
        for capture in m.captures {
            // @heredoc_body 是第二个 capture（index 1）
            if capture.index == 1 {
                let node = capture.node;
                let heredoc_text = node.utf8_text(script.as_bytes()).ok()?;
                return Some((heredoc_text.to_string(), None));
            }
        }
    }

    None
}

// ─────────────────────────────────────────────────────────────────────────────
// Patch 解析
// ─────────────────────────────────────────────────────────────────────────────

/// 解析 patch 文本（支持 `*** Begin Patch` 格式）。
pub fn parse_patch(patch_text: &str) -> Result<ParsedPatch, String> {
    let mut operations = Vec::new();
    let lines: Vec<&str> = patch_text.lines().collect();

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];

        // 检测 *** Begin Patch 格式
        if line.starts_with("*** Begin Patch") {
            i += 1;
            while i < lines.len() && !lines[i].starts_with("*** End Patch") {
                if lines[i].starts_with("*** Add File:") {
                    let path = lines[i]
                        .strip_prefix("*** Add File:")
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    i += 1;
                    let mut content = String::new();
                    while i < lines.len() && !lines[i].starts_with("***") {
                        let add_line = lines[i].strip_prefix('+').ok_or_else(|| {
                            format!(
                                "line {}: Add File body lines must start with '+', got {:?}",
                                i + 1,
                                lines[i]
                            )
                        })?;
                        content.push_str(add_line);
                        content.push('\n');
                        i += 1;
                    }
                    operations.push(PatchOperation::CreateFile { path, content });
                } else if lines[i].starts_with("*** Delete File:") {
                    let path = lines[i]
                        .strip_prefix("*** Delete File:")
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    operations.push(PatchOperation::DeleteFile { path });
                    i += 1;
                } else if lines[i].starts_with("*** Update File:") {
                    let path = lines[i]
                        .strip_prefix("*** Update File:")
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    i += 1;
                    let mut hunks = Vec::new();
                    while i < lines.len() && !lines[i].starts_with("***") {
                        let hunk_line = lines[i];
                        if let Some(add_line) = hunk_line.strip_prefix('+') {
                            hunks.push(Hunk::Add {
                                line: add_line.to_string(),
                            });
                        } else if let Some(del_line) = hunk_line.strip_prefix('-') {
                            hunks.push(Hunk::Delete {
                                line: del_line.to_string(),
                            });
                        } else if let Some(ctx_line) = hunk_line.strip_prefix(' ') {
                            hunks.push(Hunk::Context {
                                line: ctx_line.to_string(),
                            });
                        } else if hunk_line.is_empty() {
                            // 空行视为空上下文行（编辑器常会去掉行尾空格）。
                            hunks.push(Hunk::Context {
                                line: String::new(),
                            });
                        } else if hunk_line.starts_with("@@") || hunk_line.starts_with('\\') {
                            // 分隔标记 / "\ No newline at end of file" 不参与应用。
                        } else {
                            return Err(format!(
                                "line {}: Update File hunk line must start with ' ', '+', or '-', got {:?}",
                                i + 1,
                                hunk_line
                            ));
                        }
                        i += 1;
                    }
                    operations.push(PatchOperation::UpdateFile { path, hunks });
                } else {
                    i += 1;
                }
            }
            break;
        } else {
            i += 1;
        }
    }

    Ok(ParsedPatch { operations })
}

// ─────────────────────────────────────────────────────────────────────────────
// Tool 实现
// ─────────────────────────────────────────────────────────────────────────────

/// apply_patch 工具。
pub struct ApplyPatchTool {
    workspace: PathBuf,
    guard: PathGuard,
}

impl ApplyPatchTool {
    /// A tool must have an explicit, existing workspace before it can be registered.
    pub fn new(workspace: impl AsRef<std::path::Path>) -> Result<Self, ToolError> {
        let workspace =
            workspace
                .as_ref()
                .canonicalize()
                .map_err(|error| ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
        if !workspace.is_dir() {
            return Err(ToolError::InvalidInput {
                reason: "patch workspace must be a directory".into(),
            });
        }
        let guard =
            PathGuard::new([workspace.clone()]).map_err(|error| ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        Ok(Self { workspace, guard })
    }
}

impl Tool for ApplyPatchTool {
    fn name(&self) -> &str {
        "apply_patch"
    }

    fn description(&self) -> &str {
        "Apply a patch to files. Supports *** Begin Patch format."
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "patch": {
                    "type": "string",
                    "description": "Patch content in *** Begin Patch format"
                }
            },
            "required": ["patch"]
        })
    }

    fn is_read_only(&self, _tool_use: &ToolUse) -> bool {
        false
    }

    fn execute(&self, tool_use: &ToolUse) -> Result<ToolExecution, ToolError> {
        // 解析 input_json
        let input: serde_json::Value =
            serde_json::from_str(&tool_use.input_json).map_err(|e| ToolError::InvalidInput {
                reason: t_with_params(
                    "applyPatch.inputJsonParseFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

        let patch =
            input
                .get("patch")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ToolError::InvalidInput {
                    reason: "missing 'patch' field".to_string(),
                })?;

        // 解析 patch
        let mut parsed = parse_patch(patch).map_err(|e| ToolError::InvalidInput {
            reason: format!("Patch parse error: {}", e),
        })?;

        // Preflight the entire patch before the first write. Keep directory pins
        // alive through execution and rollback, including for newly created files.
        let mut pins = Vec::new();
        let mut originals = std::collections::BTreeMap::new();
        for operation in &mut parsed.operations {
            let path = match operation {
                PatchOperation::CreateFile { path, .. }
                | PatchOperation::UpdateFile { path, .. }
                | PatchOperation::DeleteFile { path } => path,
            };
            if path.trim().is_empty() {
                return Err(ToolError::InvalidInput {
                    reason: "empty patch path".into(),
                });
            }
            let raw = std::path::Path::new(path);
            let target = if raw.is_absolute() {
                raw.to_path_buf()
            } else {
                self.workspace.join(raw)
            };
            let guarded =
                self.guard
                    .guard_resolve(&target)
                    .map_err(|error| ToolError::PermissionDenied {
                        reason: error.to_string(),
                    })?;
            *path = guarded.normalized.to_string_lossy().into_owned();
            let original = match guarded.read_bytes() {
                Ok(bytes) => {
                    Some(
                        String::from_utf8(bytes).map_err(|error| ToolError::InvalidInput {
                            reason: error.to_string(),
                        })?,
                    )
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(ToolError::InvalidInput {
                        reason: error.to_string(),
                    });
                }
            };
            originals
                .entry(guarded.normalized.clone())
                .or_insert(original);
            pins.push(guarded);
        }
        for operation in &parsed.operations {
            let path = match operation {
                PatchOperation::CreateFile { path, .. }
                | PatchOperation::UpdateFile { path, .. }
                | PatchOperation::DeleteFile { path } => path,
            };
            pins.push(self.guard.guard_resolve_for_write(path).map_err(|error| {
                ToolError::PermissionDenied {
                    reason: error.to_string(),
                }
            })?);
        }

        // 应用 patch 到真实文件系统
        // 记录 AppliedPatchDelta 用于审计和回滚
        let mut delta = AppliedPatchDelta::new();
        let mut results = Vec::new();
        let mut had_error: Option<String> = None;

        for op in &parsed.operations {
            if had_error.is_some() {
                break;
            }
            match op {
                PatchOperation::CreateFile { path, content } => {
                    match create_file(path, content, &mut delta) {
                        Ok(summary) => {
                            results.push(summary);
                            debug!("Created file: {}", path);
                        }
                        Err(e) => {
                            had_error = Some(format!("CreateFile {}: {}", path, e));
                        }
                    }
                }
                PatchOperation::DeleteFile { path } => match delete_file(path, &mut delta) {
                    Ok(summary) => {
                        results.push(summary);
                        debug!("Deleted file: {}", path);
                    }
                    Err(e) => {
                        had_error = Some(format!("DeleteFile {}: {}", path, e));
                    }
                },
                PatchOperation::UpdateFile { path, hunks } => {
                    match update_file(path, hunks, &mut delta) {
                        Ok(summary) => {
                            results.push(summary);
                            debug!("Updated file: {}", path);
                        }
                        Err(e) => {
                            had_error = Some(format!("UpdateFile {}: {}", path, e));
                        }
                    }
                }
            }
        }

        if let Some(error_reason) = had_error {
            // 尝试回滚已应用的变更
            if let Err(rollback_err) = self.rollback(&delta, &originals) {
                warn!(
                    "{}",
                    t_with_params(
                        "applyPatch.rollbackFailed",
                        &[("error", &rollback_err.to_string())]
                    )
                );
            }
            // 使用 FileWriteError 作为通用执行失败错误
            return Err(ToolError::FileWriteError {
                path: "apply_patch".to_string(),
                reason: error_reason,
            });
        }

        let content = serde_json::json!({
            "success": true,
            "operations": parsed.operations.len(),
            "details": results
        })
        .to_string();

        Ok(ToolExecution {
            result: ToolResult {
                structured_output: None,
                tool_use_id: tool_use.id.clone(),
                content,
                is_error: false,
            },
            progress: Vec::new(),
            model_messages: Vec::new(),
            context_modifiers: Default::default(),
        })
    }
}

impl ApplyPatchTool {
    fn rollback(
        &self,
        delta: &AppliedPatchDelta,
        originals: &std::collections::BTreeMap<PathBuf, Option<String>>,
    ) -> Result<(), String> {
        let _pins = delta
            .exact
            .iter()
            .chain(delta.inexact.iter())
            .chain(delta.pending.iter())
            .map(|change| {
                self.guard
                    .guard_resolve_for_write(&change.path)
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut restored = std::collections::BTreeSet::new();
        for change in delta
            .exact
            .iter()
            .chain(delta.inexact.iter())
            .chain(delta.pending.iter())
        {
            if !restored.insert(&change.path) {
                continue;
            }
            match originals
                .get(&change.path)
                .ok_or("missing original patch state")?
            {
                Some(content) => atomic_patch_write(&change.path, content, false)?,
                None => match std::fs::remove_file(&change.path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.to_string()),
                },
            }
        }
        Ok(())
    }
}

fn atomic_patch_write(target: &std::path::Path, content: &str, create: bool) -> Result<(), String> {
    let parent = target.parent().ok_or("missing patch parent")?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    temporary
        .write_all(content.as_bytes())
        .map_err(|error| error.to_string())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    if create {
        temporary.persist_noclobber(target)
    } else {
        temporary.persist(target)
    }
    .map_err(|error| error.to_string())?;
    Ok(())
}

/// 创建文件（CreateFile 操作）。
///
/// 使用原子写入：先写入临时文件再 rename，避免部分写入。
/// 记录原始内容为空字符串（新文件）。
fn create_file(path: &str, content: &str, delta: &mut AppliedPatchDelta) -> Result<String, String> {
    let target = PathBuf::from(path);

    // 记录原始状态（新文件原本不存在）
    delta.record_original(&target, "");

    // 确保父目录存在
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent).map_err(|e| {
                t_with_params(
                    "applyPatch.createParentDirFailed",
                    &[("error", &e.to_string())],
                )
            })?;
        }
    }

    atomic_patch_write(&target, content, true)?;

    let change = FileChange::new(target.clone(), String::new(), content.to_string(), true);
    delta.add_exact(change);

    Ok(format!("Created: {} ({} bytes)", path, content.len()))
}

/// 删除文件（DeleteFile 操作）。
///
/// 先读取并记录原始内容用于回滚，再删除。
fn delete_file(path: &str, delta: &mut AppliedPatchDelta) -> Result<String, String> {
    let target = PathBuf::from(path);

    let original = std::fs::read_to_string(&target).map_err(|e| {
        t_with_params(
            "applyPatch.readDeleteFileFailed",
            &[("error", &e.to_string())],
        )
    })?;

    delta.record_original(&target, &original);

    std::fs::remove_file(&target)
        .map_err(|e| t_with_params("applyPatch.deleteFileFailed", &[("error", &e.to_string())]))?;

    let change = FileChange::new(target.clone(), original.clone(), String::new(), true);
    delta.add_exact(change);

    Ok(format!("Deleted: {} (was {} bytes)", path, original.len()))
}

/// 更新文件（UpdateFile 操作）。
///
/// 读取原始内容，按 hunk 顺序应用变更（Add 插入、Delete 删除匹配行），
/// 原子写回。Context 行用于定位但不修改。
fn update_file(
    path: &str,
    hunks: &[Hunk],
    delta: &mut AppliedPatchDelta,
) -> Result<String, String> {
    let target = PathBuf::from(path);

    let original = std::fs::read_to_string(&target).map_err(|e| {
        t_with_params(
            "applyPatch.readUpdateFileFailed",
            &[("error", &e.to_string())],
        )
    })?;

    delta.record_original(&target, &original);

    let updated = apply_hunks(&original, hunks)?;

    atomic_patch_write(&target, &updated, false)?;

    let is_exact = true; // 行级匹配视为精确
    let change = FileChange::new(target.clone(), original.clone(), updated.clone(), is_exact);
    delta.add_exact(change);

    Ok(format!(
        "Updated: {} ({} hunks, {} -> {} bytes)",
        path,
        hunks.len(),
        original.len(),
        updated.len()
    ))
}

/// 应用 hunk 列表到原始文本。
///
/// 采用上下文行定位 + 增删行的方式：
/// - Context 行：在原文中按顺序匹配定位，推进游标
/// - Add 行：在当前游标位置插入
/// - Delete 行：在原文中查找并删除匹配行
fn apply_hunks(original: &str, hunks: &[Hunk]) -> Result<String, String> {
    let mut lines: Vec<String> = original.lines().map(|l| l.to_string()).collect();

    // 保留原始末尾换行符状态
    let has_trailing_newline = original.ends_with('\n');

    let mut cursor = 0usize; // 当前在原文中的位置（行索引）

    for hunk in hunks {
        match hunk {
            Hunk::Context { line } => {
                // 在 cursor 之后查找匹配的上下文行，推进游标
                let found = lines[cursor..]
                    .iter()
                    .position(|l| l == line)
                    .map(|offset| cursor + offset);
                match found {
                    Some(idx) => {
                        cursor = idx + 1;
                    }
                    None => {
                        return Err(format!(
                            "context line not found after line {}: {:?}",
                            cursor, line
                        ));
                    }
                }
            }
            Hunk::Add { line } => {
                lines.insert(cursor, line.clone());
                cursor += 1;
            }
            Hunk::Delete { line } => {
                // 在 cursor 附近查找待删除行
                let search_start = cursor.saturating_sub(0);
                let found = lines[search_start..]
                    .iter()
                    .position(|l| l == line)
                    .map(|offset| search_start + offset);
                match found {
                    Some(idx) => {
                        lines.remove(idx);
                        if idx < cursor {
                            cursor = cursor.saturating_sub(1);
                        }
                    }
                    None => {
                        return Err(t_with_params(
                            "applyPatch.deleteHunkNotFound",
                            &[("line", line)],
                        ));
                    }
                }
            }
        }
    }

    let mut result = lines.join("\n");
    if has_trailing_newline && !result.is_empty() {
        result.push('\n');
    }
    Ok(result)
}

/// 回滚 delta 记录的变更（恢复原始文件内容）。
#[cfg(test)]
fn rollback_delta(delta: &AppliedPatchDelta) -> Result<(), String> {
    // AppliedPatchDelta 的 original_contents 是私有的，通过公共 API 无法直接回滚。
    // 这里通过 exact/inexact/pending 中的 FileChange 反向恢复：
    // - old_text 非空 + new_text 空 => 重新创建文件
    // - old_text 空 + new_text 非空 => 删除文件
    // - old_text 非空 + new_text 非空 => 恢复 old_text
    for change in delta
        .exact
        .iter()
        .chain(delta.inexact.iter())
        .chain(delta.pending.iter())
    {
        if change.old_text.is_empty() && !change.new_text.is_empty() {
            // 原本不存在，删除新建的文件
            if change.path.exists() {
                std::fs::remove_file(&change.path).map_err(|e| {
                    t_with_params(
                        "applyPatch.rollbackDeleteFailed",
                        &[
                            ("path", &change.path.display().to_string()),
                            ("error", &e.to_string()),
                        ],
                    )
                })?;
            }
        } else if !change.old_text.is_empty() && change.new_text.is_empty() {
            // 原本存在，被删除，恢复内容
            std::fs::write(&change.path, &change.old_text).map_err(|e| {
                t_with_params(
                    "applyPatch.rollbackRestoreFailed",
                    &[
                        ("path", &change.path.display().to_string()),
                        ("error", &e.to_string()),
                    ],
                )
            })?;
        } else if !change.old_text.is_empty() {
            // 修改，恢复旧内容
            std::fs::write(&change.path, &change.old_text).map_err(|e| {
                t_with_params(
                    "applyPatch.rollbackRestoreFailed",
                    &[
                        ("path", &change.path.display().to_string()),
                        ("error", &e.to_string()),
                    ],
                )
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(patch: &str) -> ToolUse {
        ToolUse::new(
            poem_protocol::ToolUseId::new("patch-security").unwrap(),
            "apply_patch",
            serde_json::json!({"patch": patch}).to_string(),
        )
        .unwrap()
    }

    #[test]
    fn rejects_entire_patch_before_writing_if_any_path_escapes() {
        let root = tempfile::tempdir().unwrap();
        let tool = ApplyPatchTool::new(root.path()).unwrap();
        let patch = "*** Begin Patch\n*** Add File: safe.txt\n+safe\n*** Add File: ../outside.txt\n+escape\n*** End Patch";
        assert!(matches!(
            tool.execute(&call(patch)),
            Err(ToolError::PermissionDenied { .. })
        ));
        assert!(!root.path().join("safe.txt").exists());
    }

    #[test]
    fn rollback_preserves_an_existing_empty_file_and_removes_new_empty_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("existing.txt"), "").unwrap();
        let tool = ApplyPatchTool::new(root.path()).unwrap();
        let patch = "*** Begin Patch\n*** Update File: existing.txt\n+changed\n*** Add File: new.txt\n*** Delete File: missing.txt\n*** End Patch";
        assert!(tool.execute(&call(patch)).is_err());
        assert_eq!(
            std::fs::read(root.path().join("existing.txt")).unwrap(),
            b""
        );
        assert!(!root.path().join("new.txt").exists());
    }

    #[test]
    fn patch_paths_are_relative_to_the_explicit_workspace_and_temp_names_are_unique() {
        let root = tempfile::tempdir().unwrap();
        let tool = ApplyPatchTool::new(root.path()).unwrap();
        std::fs::write(root.path().join("safe.poem_patch_tmp"), "unrelated").unwrap();
        tool.execute(&call(
            "*** Begin Patch\n*** Add File: safe.txt\n+hello\n*** End Patch",
        ))
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("safe.txt")).unwrap(),
            "hello\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("safe.poem_patch_tmp")).unwrap(),
            "unrelated"
        );
    }

    #[cfg(unix)]
    #[test]
    fn patch_cannot_follow_a_symlink_outside_the_workspace() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        let tool = ApplyPatchTool::new(root.path()).unwrap();
        assert!(matches!(
            tool.execute(&call(
                "*** Begin Patch\n*** Add File: link/escape.txt\n+secret\n*** End Patch"
            )),
            Err(ToolError::PermissionDenied { .. })
        ));
        assert!(!outside.path().join("escape.txt").exists());
    }

    #[test]
    fn test_parse_begin_patch() {
        let patch = "*** Begin Patch\n*** Add File: /tmp/test.txt\n+Hello, world!\n*** End Patch";
        let parsed = parse_patch(patch).unwrap();
        assert_eq!(parsed.operations.len(), 1);
        match &parsed.operations[0] {
            PatchOperation::CreateFile { path, content } => {
                assert_eq!(path, "/tmp/test.txt");
                assert_eq!(content, "Hello, world!\n");
            }
            _ => panic!("expected CreateFile"),
        }
    }

    #[test]
    fn add_file_body_lines_have_plus_stripped() {
        let patch = "*** Begin Patch\n*** Add File: a.txt\n+one\n++two\n+\n*** End Patch";
        let parsed = parse_patch(patch).unwrap();
        match &parsed.operations[0] {
            PatchOperation::CreateFile { content, .. } => {
                assert_eq!(content, "one\n+two\n\n");
            }
            _ => panic!("expected CreateFile"),
        }
    }

    #[test]
    fn add_file_body_without_plus_is_rejected() {
        let patch = "*** Begin Patch\n*** Add File: a.txt\nno plus here\n*** End Patch";
        let err = parse_patch(patch).unwrap_err();
        assert!(err.contains("must start with '+'"), "{err}");
    }

    #[test]
    fn update_context_lines_have_leading_space_stripped() {
        let patch =
            "*** Begin Patch\n*** Update File: a.txt\n keep\n-old\n+new\n\n tail\n*** End Patch";
        let parsed = parse_patch(patch).unwrap();
        match &parsed.operations[0] {
            PatchOperation::UpdateFile { hunks, .. } => {
                assert!(matches!(&hunks[0], Hunk::Context { line } if line == "keep"));
                assert!(matches!(&hunks[1], Hunk::Delete { line } if line == "old"));
                assert!(matches!(&hunks[2], Hunk::Add { line } if line == "new"));
                assert!(matches!(&hunks[3], Hunk::Context { line } if line.is_empty()));
                assert!(matches!(&hunks[4], Hunk::Context { line } if line == "tail"));
            }
            _ => panic!("expected UpdateFile"),
        }
    }

    #[test]
    fn update_hunk_line_without_prefix_is_rejected() {
        let patch = "*** Begin Patch\n*** Update File: a.txt\nbare\n*** End Patch";
        let err = parse_patch(patch).unwrap_err();
        assert!(err.contains("must start with"), "{err}");
    }

    #[test]
    fn missing_context_line_is_an_error() {
        let original = "a\nb\n";
        let hunks = vec![
            Hunk::Context {
                line: "a".to_string(),
            },
            Hunk::Context {
                line: "zzz".to_string(),
            },
        ];
        let err = apply_hunks(original, &hunks).unwrap_err();
        assert!(err.contains("context line not found"), "{err}");
    }

    #[test]
    fn missing_context_fails_the_whole_update_without_writing() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("f.txt"), "alpha\nbeta\n").unwrap();
        let tool = ApplyPatchTool::new(root.path()).unwrap();
        let patch = "*** Begin Patch\n*** Update File: f.txt\n nomatch\n+added\n*** End Patch";
        assert!(tool.execute(&call(patch)).is_err());
        assert_eq!(
            std::fs::read_to_string(root.path().join("f.txt")).unwrap(),
            "alpha\nbeta\n"
        );
    }

    #[test]
    fn test_extract_heredoc() {
        let script = "apply_patch <<'EOF'\n*** Begin Patch\n*** Add File: test.txt\ncontent\n*** End Patch\nEOF";
        let result = extract_apply_patch_heredoc(script);
        assert!(result.is_some());
        let (heredoc, _workdir) = result.unwrap();
        assert!(heredoc.contains("Begin Patch"));
    }

    #[test]
    fn test_apply_hunks_add_lines() {
        let original = "line1\nline2\nline3\n";
        let hunks = vec![
            Hunk::Context {
                line: "line1".to_string(),
            },
            Hunk::Add {
                line: "inserted".to_string(),
            },
            Hunk::Context {
                line: "line2".to_string(),
            },
        ];
        let result = apply_hunks(original, &hunks).unwrap();
        assert!(result.contains("line1\ninserted\nline2"));
    }

    #[test]
    fn test_apply_hunks_delete_lines() {
        let original = "line1\nline2\nline3\n";
        let hunks = vec![
            Hunk::Context {
                line: "line1".to_string(),
            },
            Hunk::Delete {
                line: "line2".to_string(),
            },
            Hunk::Context {
                line: "line3".to_string(),
            },
        ];
        let result = apply_hunks(original, &hunks).unwrap();
        assert_eq!(result, "line1\nline3\n");
    }

    #[test]
    fn test_apply_hunks_mixed() {
        let original = "a\nb\nc\n";
        let hunks = vec![
            Hunk::Context {
                line: "a".to_string(),
            },
            Hunk::Delete {
                line: "b".to_string(),
            },
            Hunk::Add {
                line: "b2".to_string(),
            },
            Hunk::Context {
                line: "c".to_string(),
            },
        ];
        let result = apply_hunks(original, &hunks).unwrap();
        assert_eq!(result, "a\nb2\nc\n");
    }

    #[test]
    fn test_create_and_delete_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir
            .path()
            .join("test_file.txt")
            .to_string_lossy()
            .to_string();

        let mut delta = AppliedPatchDelta::new();

        // Create file
        let content = "Hello, world!\n";
        let result = create_file(&file_path, content, &mut delta).unwrap();
        assert!(result.contains("Created"));

        // Verify file exists
        assert!(std::path::Path::new(&file_path).exists());
        let written = std::fs::read_to_string(&file_path).unwrap();
        assert_eq!(written, content);

        // Delta 应该有该更改
        assert_eq!(delta.exact.len(), 1);

        // Delete file
        let mut delta2 = AppliedPatchDelta::new();
        let result = delete_file(&file_path, &mut delta2).unwrap();
        assert!(result.contains("Deleted"));

        // 验证文件已删除
        assert!(!std::path::Path::new(&file_path).exists());
    }

    #[test]
    fn test_update_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir
            .path()
            .join("update_test.txt")
            .to_string_lossy()
            .to_string();

        // Create initial file
        std::fs::write(&file_path, "original line\nsecond line\nthird line\n").unwrap();

        let hunks = vec![
            Hunk::Context {
                line: "original line".to_string(),
            },
            Hunk::Delete {
                line: "second line".to_string(),
            },
            Hunk::Add {
                line: "new second line".to_string(),
            },
            Hunk::Context {
                line: "third line".to_string(),
            },
        ];

        let mut delta = AppliedPatchDelta::new();
        let result = update_file(&file_path, &hunks, &mut delta).unwrap();
        assert!(result.contains("Updated"));

        // Verify content changed
        let updated = std::fs::read_to_string(&file_path).unwrap();
        assert!(updated.contains("new second line"));
        // The original "second line" (without "new " prefix) should be gone
        assert!(!updated.contains("\nsecond line\n"));
        assert!(updated.contains("original line"));
        assert!(updated.contains("third line"));
    }

    #[test]
    fn test_rollback_create() {
        let temp_dir = tempfile::tempdir().unwrap();
        let file_path = temp_dir
            .path()
            .join("rollback_test.txt")
            .to_string_lossy()
            .to_string();

        // 通过 delta 创建文件
        let mut delta = AppliedPatchDelta::new();
        create_file(&file_path, "content", &mut delta).unwrap();

        assert!(std::path::Path::new(&file_path).exists());

        // Rollback
        rollback_delta(&delta).unwrap();

        // 文件应该已被删除
        assert!(!std::path::Path::new(&file_path).exists());
    }
}
