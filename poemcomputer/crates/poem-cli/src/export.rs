use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::{ContentBlock, Message, MessageRole, ToolResultContentBlock};
use poem_session::{
    LegacyProjectSessionStore, SessionBundleEnvelope, SessionBundleV1, Transcript,
    atomic_write_text,
};
use std::path::{Path, PathBuf};

const CURRENT_TRANSCRIPT_PATH_KEYS: &[&str] = &[
    "currentTranscriptPath",
    "current_session_transcript_path",
    "transcriptPath",
];

/// 渲染 export 命令输出。
///
/// `context` 是 CLI 上下文；`path` 是可选导出路径。
/// 旧 TS `/export` 是 `local-jsx`，使用 `renderMessagesToPlainText(context.messages, tools)`
/// 导出当前对话内容；有文件名时写入 cwd 下的 `.txt` 文件，无文件名时打开
/// `ExportDialog`。Rust 非交互命令在未给文件名时写入工作区 `.poemai/exports`，并从
/// 显式 current transcript 或当前会话的权威 context-state/legacy transcript 导出。
///
/// 导出格式由目标扩展名决定：`.json` → 结构化完整导出（可二次导入恢复，见
/// `SessionBundleEnvelope`）；其余 → 纯文本 `.txt`（对齐旧 TS
/// `renderMessagesToPlainText`）。
pub fn render_export(context: &CliContext, path: Option<&str>) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::Config {
            reason: t("cli.export.writesDisabled"),
        });
    }
    let target = path
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(default_export_target);

    let transcript_path = current_transcript_path(context);
    let messages = if let Some(transcript_path) = transcript_path.as_deref() {
        load_transcript_messages(transcript_path)?
    } else {
        crate::compact::load_session_messages_for_compact(context)?
    };
    if messages.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.export.noMessages"),
        });
    }

    // JSON 目标 → 结构化完整导出（保留内容块，可二次导入）。
    if target_is_json(&target) {
        let export_path =
            resolve_export_path_with_extension(&context.workspace_root, &target, "json");
        let content = build_portable_session_bundle(context, transcript_path.as_deref(), messages)?;
        write_export_file(&export_path, &content)?;
        return Ok(format!(
            "Conversation exported to: {}\nformat=json (session bundle schema v{}); checksum=sha256; render_source=canonical portable session bundle",
            export_path.display(),
            poem_session::SESSION_BUNDLE_SCHEMA_VERSION
        ));
    }

    // 其余 → 纯文本导出。
    let export_path = resolve_export_path(&context.workspace_root, &target);
    let content = render_transcript_messages_to_plain_text(&messages);
    write_export_file(&export_path, &content)?;

    Ok(format!(
        "Conversation exported to: {}\nformat=text; render_source=transcript-backed plain text (currentTranscriptPath)",
        export_path.display()
    ))
}

fn build_portable_session_bundle(
    context: &CliContext,
    transcript_path: Option<&Path>,
    messages: Vec<Message>,
) -> Result<String, CliError> {
    let session_id_text = context
        .config
        .get("currentSessionId")
        .or_else(|| context.config.get("sessionId"))
        .cloned()
        .or_else(|| context.sessions.last().cloned())
        .or_else(|| {
            transcript_path
                .and_then(Path::file_stem)
                .and_then(|value| value.to_str())
                .map(str::to_string)
        })
        .ok_or_else(|| CliError::Config {
            reason: t("cli.export.portableRequiresSessionId"),
        })?;
    let session_id =
        poem_protocol::SessionId::new(session_id_text).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.export.invalidPortableSessionId",
                &[("error", &error.to_string())],
            ),
        })?;
    let transcript = Transcript::from_messages(&messages).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.export.transcriptConstructionFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    let runtime = crate::runtime::portable_session_runtime_context(context, &session_id, messages)?;
    let mut bundle = SessionBundleV1::new(&session_id, transcript);
    bundle.system_prompt = Some(runtime.system_prompt);
    bundle.tool_schemas = runtime.tool_schemas;
    bundle.skills = runtime.skills;
    bundle.mcp_servers = runtime.mcp_servers;
    let trace_context = poem_telemetry::trace_context::TraceContext::from_env()
        .map(|value| {
            serde_json::json!({
                "traceId": value.trace_id,
                "parentSpanId": value.parent_span_id,
                "traceFlags": value.trace_flags,
                "traceState": value.trace_state,
            })
        })
        .unwrap_or(serde_json::Value::Null);
    let compact_generation =
        crate::context_state::load_session_context_state(context, &session_id)?
            .map(|state| state.compact_generation())
            .unwrap_or(0);
    bundle.metadata = serde_json::json!({
        "exportedAt": now_rfc3339(),
        "transcriptPath": transcript_path,
        "workspaceRoot": context.workspace_root,
        "provider": context.runtime_config.provider,
        "model": context.runtime_config.project.api.model,
        "permissionMode": context.runtime_config.permission_mode,
        "trace": trace_context,
        "mcpDiagnostics": runtime.mcp_diagnostics,
        "compression": {
            "transcriptEncoding": "canonical",
            "systemPromptIncluded": true,
            "toolSchemasIncluded": true,
            "compactGeneration": compact_generation,
        },
    });
    SessionBundleEnvelope::seal(bundle)
        .and_then(|envelope| envelope.to_json())
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.export.bundleSerializationFailed",
                &[("error", &error.to_string())],
            ),
        })
}

/// 判断导出目标是否为 JSON 格式（按扩展名，大小写不敏感）。
fn target_is_json(target: &str) -> bool {
    Path::new(target)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("json"))
        .unwrap_or(false)
}

/// 当前 UTC 时间的 RFC3339 字符串。
fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn default_export_target() -> String {
    format!(
        ".poemai/exports/conversation-{}.txt",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    )
}

fn current_transcript_path(context: &CliContext) -> Option<PathBuf> {
    CURRENT_TRANSCRIPT_PATH_KEYS.iter().find_map(|key| {
        context.config.get(*key).and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| Path::new(trimmed).to_path_buf())
        })
    })
}

fn load_transcript_messages(path: &Path) -> Result<Vec<Message>, CliError> {
    LegacyProjectSessionStore::new(".")
        .load_resumable_conversation_from_path(path)
        .map(|conversation| conversation.messages)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.export.loadTranscriptFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })
}

fn resolve_export_path(workspace_root: &Path, filename: &str) -> PathBuf {
    let final_filename = final_txt_filename(filename);
    let target = PathBuf::from(final_filename);
    if target.is_relative() {
        workspace_root.join(target)
    } else {
        target
    }
}

/// 解析导出路径并强制指定扩展名（如 `json`）。
///
/// 若已是目标扩展名则原样保留；否则替换/追加扩展名，规则与 [`final_txt_filename`]
/// 对齐（相对路径落在 workspace_root 下）。
fn resolve_export_path_with_extension(
    workspace_root: &Path,
    filename: &str,
    extension: &str,
) -> PathBuf {
    let final_filename = final_filename_with_extension(filename, extension);
    let target = PathBuf::from(final_filename);
    if target.is_relative() {
        workspace_root.join(target)
    } else {
        target
    }
}

/// 生成带指定扩展名的最终文件名。
fn final_filename_with_extension(filename: &str, extension: &str) -> String {
    let dotted = format!(".{extension}");
    if filename.ends_with(&dotted) {
        return filename.to_string();
    }
    let path = Path::new(filename);
    if path.extension().is_some() {
        let mut without_extension = path.to_path_buf();
        without_extension.set_extension("");
        let mut text = without_extension.to_string_lossy().to_string();
        while text.ends_with('.') {
            text.pop();
        }
        format!("{text}.{extension}")
    } else {
        format!("{filename}.{extension}")
    }
}

fn final_txt_filename(filename: &str) -> String {
    if filename.ends_with(".txt") {
        return filename.to_string();
    }
    let path = Path::new(filename);
    if path.extension().is_some() {
        let mut without_extension = path.to_path_buf();
        without_extension.set_extension("");
        let mut text = without_extension.to_string_lossy().to_string();
        while text.ends_with('.') {
            text.pop();
        }
        format!("{text}.txt")
    } else {
        format!("{filename}.txt")
    }
}

fn render_transcript_messages_to_plain_text(messages: &[Message]) -> String {
    let mut output = String::new();
    for message in messages.iter().filter(|message| !message.is_meta) {
        let role = match message.role {
            MessageRole::User => "User",
            MessageRole::Assistant => "Assistant",
            MessageRole::System => "System",
        };
        output.push_str(role);
        output.push_str(":\n");
        for block in &message.content {
            append_content_block(&mut output, block);
        }
        if !output.ends_with('\n') {
            output.push('\n');
        }
        output.push('\n');
    }
    output
}

fn append_content_block(output: &mut String, block: &ContentBlock) {
    match block {
        ContentBlock::Text { text } => {
            output.push_str(text);
            output.push('\n');
        }
        ContentBlock::ToolUse {
            id,
            name,
            input_json,
        } => {
            output.push_str("Tool use: ");
            output.push_str(name);
            output.push_str(" (");
            output.push_str(id.as_str());
            output.push_str(")\n");
            output.push_str(input_json);
            output.push('\n');
        }
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            output.push_str(if *is_error {
                "Tool result error"
            } else {
                "Tool result"
            });
            output.push_str(" (");
            output.push_str(tool_use_id.as_str());
            output.push_str("):\n");
            output.push_str(content);
            output.push('\n');
        }
        ContentBlock::ToolResultBlocks {
            tool_use_id,
            content,
            is_error,
        } => {
            output.push_str(if *is_error {
                "Tool result error"
            } else {
                "Tool result"
            });
            output.push_str(" (");
            output.push_str(tool_use_id.as_str());
            output.push_str("):\n");
            for block in content {
                match block {
                    ToolResultContentBlock::Text { text } => {
                        output.push_str(text);
                        output.push('\n');
                    }
                    ToolResultContentBlock::ToolReference { tool_name } => {
                        output.push_str("Tool reference: ");
                        output.push_str(tool_name);
                        output.push('\n');
                    }
                    ToolResultContentBlock::Image { media_type, .. } => {
                        output.push_str("[image: ");
                        output.push_str(media_type);
                        output.push_str("]\n");
                    }
                }
            }
        }
        ContentBlock::Image { media_type, .. } => {
            output.push_str("[image: ");
            output.push_str(media_type);
            output.push_str("]\n");
        }
        ContentBlock::Thinking { thinking, .. } => {
            output.push_str("Thinking:\n");
            output.push_str(thinking);
            output.push('\n');
        }
        ContentBlock::Audio { media_type, .. } | ContentBlock::Document { media_type, .. } => {
            output.push_str(if media_type.starts_with("audio/") {
                "[audio: "
            } else {
                "[document: "
            });
            output.push_str(media_type);
            output.push_str("]\n");
        }
    }
}

fn write_export_file(path: &Path, content: &str) -> Result<(), CliError> {
    atomic_write_text(path, content).map_err(|error| CliError::Config {
        reason: t_with_params("cli.export.writeFailed", &[("error", &error.to_string())]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn export_without_current_conversation_is_rejected() {
        let _no_config_dir =
            crate::test_env::EnvVarGuard::unset_many(&["POEM_CONFIG_DIR", "CLAUDE_CONFIG_DIR"]);
        let context = CliContext::snapshot();
        let error = render_export(&context, None).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no current conversation messages")
        );
        assert!(error.to_string().contains("resume a session"));
    }

    #[test]
    fn export_to_file_does_not_write_fake_session_catalog() {
        let _no_config_dir =
            crate::test_env::EnvVarGuard::unset_many(&["POEM_CONFIG_DIR", "CLAUDE_CONFIG_DIR"]);
        let context = CliContext::snapshot();
        let path = std::env::temp_dir().join("poem-export-fake-catalog.txt");
        let _ = std::fs::remove_file(&path);

        let error = render_export(&context, Some(path.to_str().unwrap())).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("no current conversation messages")
        );
        assert!(!path.exists());
    }

    #[test]
    fn export_without_sessions_reports_missing_conversation() {
        let mut context = CliContext::snapshot();
        context.sessions.clear();
        let error = render_export(&context, None).unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
        assert!(
            error
                .to_string()
                .contains("no current conversation messages")
        );
    }

    #[test]
    fn export_respects_write_policy_before_loading_history() {
        let mut context = CliContext::snapshot();
        context.allow_write = false;
        let error = render_export(&context, Some("chat.txt")).unwrap_err();
        assert!(error.to_string().contains("allow_write=false"));
    }

    #[test]
    fn export_without_filename_uses_workspace_default_for_current_transcript() {
        let root = temp_root("poem-export-default-target");
        let transcript_path = root.join("current.jsonl");
        fs::write(
            &transcript_path,
            r#"{"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"default export"}}"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.display().to_string(),
        );

        let output = render_export(&context, None).unwrap();

        let export_dir =
            poem_config::cache_migration::workspace_state_directory(&root).join("exports");
        let files = fs::read_dir(&export_dir)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].path().extension().and_then(|value| value.to_str()),
            Some("txt")
        );
        assert!(
            fs::read_to_string(files[0].path())
                .unwrap()
                .contains("default export")
        );
        assert!(output.contains("Conversation exported to:"));
    }

    #[test]
    fn export_with_current_transcript_path_writes_txt_file_like_ts_filename_rule() {
        let root = temp_root("poem-export-current-transcript");
        let transcript_path = root.join("current.jsonl");
        fs::write(
            &transcript_path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"export this prompt"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"export this answer"}}
"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.display().to_string(),
        );

        let output = render_export(&context, Some("exports/chat.md")).unwrap();

        let export_path = root.join("exports").join("chat.txt");
        let content = fs::read_to_string(&export_path).unwrap();
        assert!(output.contains("Conversation exported to:"));
        assert!(output.contains("format=text"));
        assert!(content.contains("User:\nexport this prompt"));
        assert!(content.contains("Assistant:\nexport this answer"));
    }

    #[test]
    fn export_with_current_transcript_keeps_txt_extension() {
        let root = temp_root("poem-export-keep-txt-extension");
        let transcript_path = root.join("current.jsonl");
        fs::write(
            &transcript_path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hello"}}
"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.config.insert(
            "transcriptPath".to_string(),
            transcript_path.display().to_string(),
        );

        render_export(&context, Some("already.txt")).unwrap();

        assert!(root.join("already.txt").is_file());
        assert!(!root.join("already.txt.txt").exists());
    }

    fn temp_root(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("{name}-{unique}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn export_json_target_writes_structured_bundle_and_roundtrips() {
        let root = temp_root("poem-export-json-bundle");
        let transcript_path = root.join("current.jsonl");
        fs::write(
            &transcript_path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"json export prompt"}}
{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"json export answer"}}
"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.config.insert(
            "currentTranscriptPath".to_string(),
            transcript_path.display().to_string(),
        );
        let output = render_export(&context, Some("exports/chat.json")).unwrap();
        assert!(output.contains("format=json"));
        assert!(output.contains("checksum=sha256"));

        // 文件写在 .json 路径
        let export_path = root.join("exports").join("chat.json");
        let content = fs::read_to_string(&export_path).unwrap();

        // 二次导入恢复
        let envelope = SessionBundleEnvelope::from_json(&content).unwrap();
        assert_eq!(
            envelope.bundle.schema_version,
            poem_session::SESSION_BUNDLE_SCHEMA_VERSION
        );
        assert!(
            envelope
                .bundle
                .system_prompt
                .as_deref()
                .is_some_and(|prompt| prompt.contains("You are Poem Code"))
        );
        assert!(!envelope.bundle.tool_schemas.is_empty());
        assert_eq!(
            envelope.bundle.metadata["compression"]["systemPromptIncluded"],
            serde_json::Value::Bool(true)
        );
        assert!(envelope.bundle.metadata["mcpDiagnostics"].is_array());
        let messages = envelope.bundle.transcript.restored_messages().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, MessageRole::User);
        assert_eq!(messages[1].role, MessageRole::Assistant);
    }

    #[test]
    fn export_json_includes_effective_runtime_context_without_custom_prompt() {
        let root = temp_root("poem-export-json-empty-fields");
        let transcript_path = root.join("current.jsonl");
        fs::write(
            &transcript_path,
            r#"
{"type":"user","uuid":"u1","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"hi"}}
"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.config.insert(
            "transcriptPath".to_string(),
            transcript_path.display().to_string(),
        );

        render_export(&context, Some("out.json")).unwrap();
        let content = fs::read_to_string(root.join("out.json")).unwrap();
        let envelope = SessionBundleEnvelope::from_json(&content).unwrap();

        assert!(
            envelope
                .bundle
                .system_prompt
                .as_deref()
                .is_some_and(|prompt| !prompt.trim().is_empty())
        );
        assert!(!envelope.bundle.tool_schemas.is_empty());
        let messages = envelope.bundle.transcript.restored_messages().unwrap();
        assert!(!messages.is_empty());
        assert!(
            messages
                .iter()
                .any(|message| message.role == MessageRole::User)
        );
    }

    #[test]
    fn export_bundle_json_roundtrip_is_lossless() {
        let session_id = poem_protocol::SessionId::new("portable-roundtrip").unwrap();
        let transcript = Transcript::from_messages(&[Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text {
                text: "hello".to_string(),
            }],
            is_meta: false,
            cache_control: None,
            skill_context: Vec::new(),
        }])
        .unwrap();
        let mut bundle = SessionBundleV1::new(&session_id, transcript);
        bundle.system_prompt = Some("sys".to_string());
        bundle.mcp_servers = vec!["srv-a".to_string()];
        let envelope = SessionBundleEnvelope::seal(bundle).unwrap();
        let restored = SessionBundleEnvelope::from_json(&envelope.to_json().unwrap()).unwrap();
        assert_eq!(
            restored
                .bundle
                .transcript
                .restored_messages()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(restored.bundle.mcp_servers, vec!["srv-a".to_string()]);
        assert_eq!(restored.bundle.system_prompt.as_deref(), Some("sys"));

        let mut tampered: serde_json::Value =
            serde_json::from_str(&envelope.to_json().unwrap()).unwrap();
        tampered["bundle"]["systemPrompt"] = serde_json::json!("tampered");
        assert!(SessionBundleEnvelope::from_json(&tampered.to_string()).is_err());
    }
}
