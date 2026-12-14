use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use std::path::{Path, PathBuf};

const CURRENT_TRANSCRIPT_PATH_KEYS: &[&str] = &[
    "currentTranscriptPath",
    "current_session_transcript_path",
    "transcriptPath",
];

/// `/branch --at N [title]` copies the first N protocol messages (one-based boundary).
pub(crate) fn branch_spec(value: Option<&str>) -> Result<(Option<usize>, Option<&str>), CliError> {
    let Some(value) = value else {
        return Ok((None, None));
    };
    let Some(rest) = value.trim().strip_prefix("--at ") else {
        return Ok((None, Some(value)));
    };
    let (number, title) = rest.split_once(' ').unwrap_or((rest, ""));
    let count = number
        .parse::<usize>()
        .ok()
        .filter(|count| *count > 0)
        .ok_or_else(|| CliError::InvalidInput {
            reason: t("cli.branch.usage"),
        })?;
    Ok((
        Some(count),
        (!title.trim().is_empty()).then_some(title.trim()),
    ))
}

/// 渲染对话分支命令输出。
///
/// `context` 是 CLI 上下文；`name` 是 `/branch [name]` 或旧版 `/fork [name]` 的可选标题基名。
/// 非交互 CLI 没有 TUI 的当前 transcript 状态，因此只在上层注入当前 transcript 路径时执行真实 fork；
/// 未注入时返回旧 TS 的“没有可分支的对话”错误，避免把对话分支命令误映射为 Git 分支操作。
pub fn render_branch(context: &CliContext, name: Option<&str>) -> Result<String, CliError> {
    let forked = fork_conversation(context, name)?;
    Ok(render_fork(&forked))
}

pub fn fork_conversation(
    context: &CliContext,
    name: Option<&str>,
) -> Result<crate::session::ForkedLegacyConversation, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let source_path = current_transcript_path(context)?;
    let target_session_id =
        SessionId::new(uuid::Uuid::new_v4().to_string()).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.generateBranchSessionIdFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let forked = if source_path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("jsonl"))
    {
        crate::session::fork_legacy_jsonl_conversation_with_custom_title(
            context,
            &source_path,
            target_session_id,
            name,
        )?
    } else {
        crate::session::fork_rust_transcript_conversation_with_custom_title(
            context,
            &source_path,
            target_session_id,
            name,
        )?
    };

    Ok(forked)
}

pub fn render_fork(forked: &crate::session::ForkedLegacyConversation) -> String {
    format!(
        "branch: forked\nsessionId={}\npath={}\ntitle={}\nmessages={}\nplanCopied={}",
        forked.session_id.as_str(),
        forked.fork_path.to_string_lossy(),
        forked.custom_title,
        forked.message_count,
        forked.copied_plan
    )
}

/// 从 CLI 上下文中读取当前 transcript 路径。
///
/// 旧版 TS `/branch` 直接读取当前进程的 `getTranscriptPath()`；Rust 非交互命令没有等价全局状态，
/// 因此迁移阶段通过配置快照注入路径，并在缺失或空值时保持旧版错误文案。
fn current_transcript_path(context: &CliContext) -> Result<PathBuf, CliError> {
    CURRENT_TRANSCRIPT_PATH_KEYS
        .iter()
        .find_map(|key| {
            context.config.get(*key).and_then(|value| {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| Path::new(trimmed).to_path_buf())
            })
        })
        .ok_or_else(|| CliError::Config {
            reason: t("cli.noConversationToBranch").to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use std::fs;

    fn temp_branch_context(name: &str) -> CliContext {
        let mut context = CliContext::snapshot();
        let root =
            std::env::temp_dir().join(format!("poem-cli-branch-{}-{}", name, std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(&root).unwrap();
        context.workspace_root = root;
        context
    }

    #[test]
    fn branch_without_current_transcript_uses_ts_no_conversation_error() {
        let context = CliContext::snapshot();
        let error = render_branch(&context, None).unwrap_err();
        assert_eq!(
            error,
            CliError::Config {
                reason: t("cli.noConversationToBranch").to_string()
            }
        );
    }

    #[test]
    fn branch_forks_injected_legacy_jsonl_transcript_like_ts_command() {
        let mut context = temp_branch_context("legacy-jsonl");
        let source_path = context
            .workspace_root
            .join(".poem")
            .join("projects")
            .join("workspace")
            .join("11111111-1111-4111-8111-111111111111.jsonl");
        fs::create_dir_all(source_path.parent().unwrap()).unwrap();
        fs::write(
            &source_path,
            r#"{"type":"user","uuid":"root","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","message":{"role":"user","content":"first cli prompt"}}
{"type":"assistant","uuid":"answer","parentUuid":"root","sessionId":"11111111-1111-4111-8111-111111111111","message":{"role":"assistant","content":"answer"}}
"#,
        )
        .unwrap();
        context.config.insert(
            "currentTranscriptPath".to_string(),
            source_path.to_string_lossy().to_string(),
        );

        let output = render_branch(&context, Some("CLI Fork")).unwrap();

        assert!(output.starts_with("branch: forked"));
        assert!(output.contains("title=CLI Fork (Branch)"));
        assert!(output.contains("messages=2"));
        assert!(output.contains("planCopied=false"));
        assert!(!output.contains("branch: created"));
        let fork_path = output
            .lines()
            .find_map(|line| line.strip_prefix("path="))
            .map(PathBuf::from)
            .expect("branch output path");
        assert!(fork_path.exists());
        assert_ne!(fork_path, source_path);
        fs::remove_dir_all(&context.workspace_root).unwrap();
    }
    #[test]
    fn canonical_branch_keeps_tools_and_display_metadata() {
        use poem_session::{FileSessionStore, SessionStore, Transcript, TranscriptEntry};
        let mut context = temp_branch_context("canonical-preserve");
        let id = SessionId::generated();
        let store = FileSessionStore::new(context.workspace_root.join(".poemai/sessions"));
        let message = poem_protocol::Message::new(
            poem_protocol::MessageRole::Assistant,
            vec![poem_protocol::ContentBlock::ToolUse {
                id: poem_protocol::ToolUseId::new("call-one").unwrap(),
                name: "Read".into(),
                input_json: "{}".into(),
            }],
        );
        let source = Transcript {
            entries: vec![
                TranscriptEntry::canonical_message(
                    message.clone(),
                    serde_json::json!({"id":"old-message","thinking":"working","process_items":[]}),
                )
                .unwrap(),
            ],
        };
        let path = store.save_transcript(&id, &source).unwrap();
        context.config.insert(
            "currentTranscriptPath".into(),
            path.to_string_lossy().into(),
        );
        let fork = fork_conversation(&context, Some("copy")).unwrap();
        let copied =
            Transcript::decode_text(&fs::read_to_string(&fork.fork_path).unwrap()).unwrap();
        assert_eq!(copied.restored_messages().unwrap(), vec![message]);
        let record = copied.entries[1]
            .canonical_message_record()
            .unwrap()
            .unwrap();
        assert_ne!(record.metadata["id"], "old-message");
        assert_eq!(record.metadata["thinking"], "working");
        assert_eq!(fs::read_to_string(&path).unwrap(), source.encode_text());
        crate::session::restore_workspace_session(&context, fork.session_id.as_str()).unwrap();
        let prefix = fork_conversation(&context, Some("--at 1 prefix")).unwrap();
        let prefix_transcript =
            Transcript::decode_text(&fs::read_to_string(prefix.fork_path).unwrap()).unwrap();
        assert_eq!(prefix_transcript.restored_messages().unwrap().len(), 1);
        assert!(fork_conversation(&context, Some("--at 99 invalid")).is_err());
        fs::remove_dir_all(context.workspace_root).unwrap();
    }
}
