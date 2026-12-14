use crate::{CliContext, CliError};
use poem_i18n::t;
use std::path::Path;

/// 渲染 files 命令输出。
///
/// TS `/files` 使用 `cacheKeys(context.readFileState)`，只列出当前会话上下文里已经由
/// Read/Write/Edit 工具触达的文件。这里必须避免递归扫描工作区，因为那会伪造“上下文文件”。
pub fn render_files(context: &CliContext) -> Result<String, CliError> {
    let files = context.tool_read_file_state.cached_paths();
    if files.is_empty() {
        return Ok(t("cli.files.none"));
    }

    let workspace = &context.workspace_root;
    let file_list = files
        .iter()
        .map(|path| display_context_path(path, workspace))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!("Files in context:\n{file_list}"))
}

fn display_context_path(path: &Path, workspace: &Path) -> String {
    path.strip_prefix(workspace)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use poem_protocol::{ToolUse, ToolUseId};
    use poem_tools::{ToolRegistry, WorkspaceToolRuntimeOptions};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn files_reports_no_files_when_read_state_empty() {
        let context = CliContext::snapshot();
        let output = render_files(&context).unwrap();
        assert_eq!(output, "No files in context.");
    }

    #[test]
    fn files_lists_only_session_read_file_state_not_workspace_scan() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-files-context-{nonce}"));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("seen.rs"), "fn seen() {}\n").unwrap();
        std::fs::write(root.join("src").join("unseen.rs"), "fn unseen() {}\n").unwrap();

        let context = CliContext::snapshot().with_workspace_root(&root);
        let registry = ToolRegistry::with_workspace_tools_and_session_roots_runtime_options_and_read_file_state(
            root.clone(),
            None,
            poem_config::cache_migration::workspace_state_directory(&root).join("tool-results"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            WorkspaceToolRuntimeOptions::default(),
            context.tool_read_file_state.clone(),
        )
        .unwrap();
        registry
            .execute(
                &ToolUse::new(
                    ToolUseId::new("toolu_files_read").unwrap(),
                    "Read",
                    serde_json::json!({"file_path": root.join("src").join("seen.rs")}).to_string(),
                )
                .unwrap(),
            )
            .unwrap();

        let output = render_files(&context).unwrap();

        assert!(output.contains("Files in context:"));
        assert!(output.contains("src/seen.rs"));
        assert!(!output.contains("src/unseen.rs"));
        let _ = std::fs::remove_dir_all(root);
    }
}
