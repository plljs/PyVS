//! 复制到剪贴板命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::{ContentBlock, Message, MessageRole};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const MAX_LOOKBACK: usize = 20;
const RESPONSE_FILENAME: &str = "response.md";
const CODE_COPY_PREFIX: &str = "copy";

/// 渲染复制命令输出。
///
/// 旧 TS `/copy [N]` 从当前 `ToolUseContext.messages` 中最多回看 20 条 assistant
/// 文本消息，跳过 API 错误和纯 tool-use turn；`N=1` 表示最新 assistant 消息。
/// 命中文本后解析 markdown code blocks，按 `copyFullResponse` 决定直接复制全文还是
/// 打开 CopyPicker。实际复制走 OSC52/native clipboard，并同时写 `tmp/poem` 下的
/// `response.md` 或 `copy.<lang>` fallback 文件。非交互 CLI 从当前会话的权威
/// context-state/legacy transcript 加载消息，与 `/context` 和 `/compact` 使用同一来源。
pub fn render_copy(context: &CliContext, args: &str) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::Config {
            reason: t("cli.copy.writesDisabled"),
        });
    }
    if args.trim() == "link" {
        let id = context
            .config
            .get("currentSessionId")
            .ok_or_else(|| CliError::InvalidInput {
                reason: t("cli.copy.noCurrentSession"),
            })?;
        let link = poem_session::session_url::build_local_session_link(
            id,
            &context.workspace_root.to_string_lossy(),
        )
        .map_err(|reason| CliError::InvalidInput { reason })?;
        return copy_text_with_fallback(&link);
    }
    let messages = crate::compact::load_session_messages_for_compact(context)?;
    if messages.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.copy.noConversationMessages"),
        });
    }
    let copy_full_response = context
        .runtime_config
        .project
        .legacy_extra
        .get("copyFullResponse")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    render_copy_from_messages(args, &messages, copy_full_response)
}

pub fn render_copy_from_messages(
    args: &str,
    messages: &[Message],
    copy_full_response: bool,
) -> Result<String, CliError> {
    if matches!(args.trim(), "md" | "markdown" | "--markdown") {
        let mut text = String::from("# Conversation\n\n");
        for message in messages.iter().filter(|message| !message.is_meta) {
            text.push_str(&format!(
                "## {:?}\n\n{}\n\n",
                message.role,
                message.text_content()
            ));
            for block in &message.content {
                match block {
                    ContentBlock::Thinking { thinking, .. } => text.push_str(&format!(
                        "<details><summary>Thinking</summary>\n\n{thinking}\n\n</details>\n\n"
                    )),
                    ContentBlock::ToolUse {
                        name, input_json, ..
                    } => text.push_str(&format!("### Tool: {name}\n\n{input_json}\n\n")),
                    ContentBlock::ToolResult { content, .. } => {
                        text.push_str(&format!("### Tool result\n\n{content}\n\n"))
                    }
                    ContentBlock::Image { media_type, .. }
                    | ContentBlock::Audio { media_type, .. }
                    | ContentBlock::Document { media_type, .. } => {
                        text.push_str(&format!("[Attachment: {media_type}]\n\n"))
                    }
                    _ => {}
                }
            }
        }
        return copy_text_with_fallback(&text);
    }
    let texts = collect_recent_assistant_texts(messages);
    if texts.is_empty() {
        return Ok(t("cli.copy.noAssistantMessage"));
    }

    let age = parse_copy_age(args, texts.len())?;
    let text = &texts[age];
    let code_blocks = extract_code_blocks(text);
    let copy_selection = copy_selection_for_fallback(text, &code_blocks, copy_full_response);
    let clipboard = write_native_clipboard(copy_selection.text);
    let file_path = write_to_fallback_file(copy_selection.text, &copy_selection.filename)?;
    let line_count = count_lines(text);
    let char_count = text.chars().count();
    Ok(format!(
        "copy\nlegacy_type=local-jsx\nsource=ToolUseContext.messages\nselection=assistant_message\nmessage_age={age}\nmax_lookback={MAX_LOOKBACK}\nselected_characters={char_count}\nselected_lines={line_count}\ncode_blocks={}\ncopy_full_response={}\ncopy_selection={}\nclipboard_runtime={}\nclipboard_written={}\nclipboard_error={}\nfallback_file={}\nresult={}\nnote=The selected assistant content was persisted to the fallback file even when the host clipboard was unavailable",
        code_blocks.len(),
        copy_selection.full_response,
        copy_selection.kind,
        clipboard.provider,
        clipboard.written,
        clipboard.error.as_deref().unwrap_or("none"),
        file_path.display(),
        if clipboard.written {
            "clipboard-and-fallback-written"
        } else {
            "written-fallback-only"
        }
    ))
}

struct ClipboardWriteResult {
    provider: &'static str,
    written: bool,
    error: Option<String>,
}

fn write_native_clipboard(text: &str) -> ClipboardWriteResult {
    #[cfg(windows)]
    let candidates: &[(&str, &[&str], &str)] = &[(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-Command", "Set-Clipboard"],
        "windows-set-clipboard",
    )];
    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str], &str)] = &[("pbcopy", &[], "macos-pbcopy")];
    #[cfg(all(unix, not(target_os = "macos")))]
    let candidates: &[(&str, &[&str], &str)] = &[
        ("wl-copy", &[], "wayland-wl-copy"),
        ("xclip", &["-selection", "clipboard"], "x11-xclip"),
    ];
    #[cfg(not(any(windows, unix)))]
    let candidates: &[(&str, &[&str], &str)] = &[];

    let mut errors = Vec::new();
    for (program, args, provider) in candidates {
        let mut child = match Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                errors.push(format!("{provider}: {error}"));
                continue;
            }
        };
        let write_result = child
            .stdin
            .take()
            .ok_or_else(|| t("cli.copy.stdinUnavailable"))
            .and_then(|mut stdin| {
                stdin
                    .write_all(text.as_bytes())
                    .map_err(|error| error.to_string())
            });
        let output = child.wait_with_output();
        match (write_result, output) {
            (Ok(()), Ok(output)) if output.status.success() => {
                return ClipboardWriteResult {
                    provider,
                    written: true,
                    error: None,
                };
            }
            (write, wait) => {
                let detail = write
                    .err()
                    .or_else(|| wait.as_ref().err().map(ToString::to_string))
                    .or_else(|| {
                        wait.ok().map(|output| {
                            String::from_utf8_lossy(&output.stderr).trim().to_string()
                        })
                    })
                    .filter(|detail| !detail.is_empty())
                    .unwrap_or_else(|| t("cli.copy.processFailed"));
                errors.push(format!("{provider}: {detail}"));
            }
        }
    }

    ClipboardWriteResult {
        provider: "unavailable",
        written: false,
        error: Some(errors.join("; ")),
    }
}

fn collect_recent_assistant_texts(messages: &[Message]) -> Vec<String> {
    let mut texts = Vec::new();
    for message in messages.iter().rev() {
        if texts.len() >= MAX_LOOKBACK {
            break;
        }
        if message.role != MessageRole::Assistant {
            continue;
        }
        let text = message
            .content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        if !text.trim().is_empty() {
            texts.push(text);
        }
    }
    texts
}

fn parse_copy_age(args: &str, available: usize) -> Result<usize, CliError> {
    let arg = args.trim();
    if arg.is_empty() {
        return Ok(0);
    }
    let n = arg.parse::<usize>().map_err(|_| CliError::Config {
        reason: t_with_params("cli.copy.usage", &[("arg", arg)]),
    })?;
    if n < 1 {
        return Err(CliError::Config {
            reason: t_with_params("cli.copy.usage", &[("arg", arg)]),
        });
    }
    if n > available {
        let available = available.to_string();
        let reason = if available == "1" {
            t_with_params(
                "cli.copy.onlyOneAvailable",
                &[("available", available.as_str())],
            )
        } else {
            t_with_params(
                "cli.copy.onlyManyAvailable",
                &[("available", available.as_str())],
            )
        };
        return Err(CliError::Config { reason });
    }
    Ok(n - 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CodeBlock {
    code: String,
    lang: Option<String>,
}

fn extract_code_blocks(markdown: &str) -> Vec<CodeBlock> {
    let mut blocks = Vec::new();
    let mut current: Option<CodeBlock> = None;
    let stripped = strip_prompt_xml_tags(markdown);
    for event in Parser::new(&stripped) {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let first = info.split_whitespace().next().unwrap_or("").trim();
                        (!first.is_empty()).then(|| first.to_string())
                    }
                    CodeBlockKind::Indented => None,
                };
                current = Some(CodeBlock {
                    code: String::new(),
                    lang,
                });
            }
            Event::Text(text) => {
                if let Some(block) = current.as_mut() {
                    block.code.push_str(&text);
                }
            }
            Event::End(pulldown_cmark::TagEnd::CodeBlock) => {
                if let Some(block) = current.take() {
                    blocks.push(block);
                }
            }
            _ => {}
        }
    }
    blocks
}

fn strip_prompt_xml_tags(content: &str) -> String {
    const STRIPPED_TAGS: [&str; 4] = [
        "commit_analysis",
        "context",
        "function_analysis",
        "pr_analysis",
    ];

    let mut output = content.to_string();
    loop {
        let Some((start, tag)) = STRIPPED_TAGS
            .iter()
            .filter_map(|tag| output.find(&format!("<{tag}>")).map(|start| (start, *tag)))
            .min_by_key(|(start, _)| *start)
        else {
            break;
        };

        let opening = format!("<{tag}>");
        let closing = format!("</{tag}>");
        let content_start = start + opening.len();
        let Some(relative_end) = output[content_start..].find(&closing) else {
            break;
        };
        let mut end = content_start + relative_end + closing.len();
        if output[end..].starts_with('\n') {
            end += 1;
        }
        output.replace_range(start..end, "");
    }
    output.trim().to_string()
}

fn file_extension(lang: Option<&str>) -> String {
    let Some(lang) = lang else {
        return ".txt".to_string();
    };
    let sanitized: String = lang.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if sanitized.is_empty() || sanitized == "plaintext" {
        ".txt".to_string()
    } else {
        format!(".{sanitized}")
    }
}

struct CopyFallbackSelection<'a> {
    text: &'a str,
    filename: String,
    full_response: bool,
    kind: &'static str,
}

fn copy_selection_for_fallback<'a>(
    full_text: &'a str,
    code_blocks: &'a [CodeBlock],
    copy_full_response: bool,
) -> CopyFallbackSelection<'a> {
    if code_blocks.len() == 1 && !copy_full_response {
        let block = &code_blocks[0];
        let filename = format!(
            "{}{}",
            CODE_COPY_PREFIX,
            file_extension(block.lang.as_deref())
        );
        CopyFallbackSelection {
            text: &block.code,
            filename,
            full_response: false,
            kind: "single_code_block",
        }
    } else {
        CopyFallbackSelection {
            text: full_text,
            filename: RESPONSE_FILENAME.to_string(),
            full_response: true,
            kind: "full_response",
        }
    }
}

fn copy_dir() -> PathBuf {
    poem_config::cache_migration::temporary_directory().join("poem")
}

fn write_to_fallback_file(text: &str, filename: &str) -> Result<PathBuf, CliError> {
    let dir = copy_dir();
    fs::create_dir_all(&dir).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.copy.failedCreateFallbackDir",
            &[
                ("dir", dir.display().to_string().as_str()),
                ("error", error.to_string().as_str()),
            ],
        ),
    })?;
    let path = dir.join(filename);
    fs::write(&path, text).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.copy.failedWriteFallbackFile",
            &[
                ("path", path.display().to_string().as_str()),
                ("error", error.to_string().as_str()),
            ],
        ),
    })?;
    Ok(path)
}

fn count_lines(text: &str) -> usize {
    text.chars().filter(|c| *c == '\n').count() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_requires_a_current_conversation() {
        let mut context = CliContext::snapshot();
        // 不要继承快照的合成会话 ID：其他测试可能在本测试运行时
        // 于隔离的旧版存储中合法创建该 ID。
        context.sessions.clear();
        let error = render_copy(&context, "").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no current conversation messages")
        );
        assert!(error.to_string().contains("resume a session"));
    }

    #[test]
    fn copy_does_not_treat_arguments_as_content() {
        let mut context = CliContext::snapshot();
        context.sessions.clear();
        let error = render_copy(&context, "hello world").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no current conversation messages")
        );
        assert!(!error.to_string().contains("hello world"));
    }

    #[test]
    fn copy_respects_write_policy_before_loading_history() {
        let mut context = CliContext::snapshot();
        context.allow_write = false;
        let error = render_copy(&context, "").unwrap_err();
        assert!(error.to_string().contains("allow_write=false"));
    }

    #[test]
    fn copy_collects_recent_assistant_texts_like_ts() {
        let mut messages = Vec::new();
        messages.push(Message::text(MessageRole::User, "prompt"));
        messages.push(Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id: poem_protocol::ToolUseId::new("toolu_1").unwrap(),
                name: "Read".to_string(),
                input_json: "{}".to_string(),
            }],
        ));
        messages.push(Message::new(
            MessageRole::Assistant,
            vec![
                ContentBlock::Text {
                    text: "first".to_string(),
                },
                ContentBlock::Text {
                    text: "second".to_string(),
                },
            ],
        ));
        messages.push(Message::text(MessageRole::Assistant, "latest"));

        let texts = collect_recent_assistant_texts(&messages);
        assert_eq!(texts, vec!["latest", "first\n\nsecond"]);
    }

    #[test]
    fn copy_from_messages_validates_n_and_writes_response_fallback() {
        let _guard = crate::test_env::lock();
        let dir = copy_dir();
        let _ = fs::remove_file(dir.join(RESPONSE_FILENAME));
        let _ = fs::remove_file(dir.join("copy.tsx"));

        let messages = vec![
            Message::text(MessageRole::Assistant, "older"),
            Message::text(MessageRole::Assistant, "latest\nline"),
        ];
        let output = render_copy_from_messages("2", &messages, false).unwrap();
        assert!(output.contains("source=ToolUseContext.messages"));
        assert!(output.contains("message_age=1"));
        assert!(output.contains("selected_characters=5"));
        assert!(output.contains("selected_lines=1"));
        assert!(
            output.contains("result=written-fallback-only")
                || output.contains("result=clipboard-and-fallback-written")
        );
        assert!(output.contains("copy_full_response=true"));
        assert!(output.contains("copy_selection=full_response"));
        assert_eq!(
            fs::read_to_string(dir.join(RESPONSE_FILENAME)).unwrap(),
            "older"
        );

        let error = render_copy_from_messages("3", &messages, false).unwrap_err();
        assert!(error.to_string().contains("Only 2 assistant messages"));
        let error = render_copy_from_messages("abc", &messages, false).unwrap_err();
        assert!(error.to_string().contains("Usage: /copy [N]"));
    }

    #[test]
    fn copy_extracts_markdown_code_blocks() {
        let blocks = extract_code_blocks("before\n```tsx\nconst x = 1;\n```\n```plaintext\nx\n```");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].lang.as_deref(), Some("tsx"));
        assert_eq!(blocks[0].code, "const x = 1;\n");
        assert_eq!(file_extension(Some("../../tsx")), ".tsx");
        assert_eq!(file_extension(Some("plaintext")).as_str(), ".txt");
        assert_eq!(file_extension(None).as_str(), ".txt");
    }

    #[test]
    fn copy_extracts_code_blocks_after_stripping_prompt_xml_tags_like_ts() {
        let blocks = extract_code_blocks(
            "<context>\n```ts\nhidden();\n```\n</context>\nvisible\n```ts\nshown();\n```",
        );
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].code, "shown();\n");

        let stripped = strip_prompt_xml_tags(" before <pr_analysis>internal</pr_analysis>\nafter ");
        assert_eq!(stripped, "before after");
    }

    #[test]
    fn copy_from_messages_writes_single_code_block_fallback_like_ts() {
        let _guard = crate::test_env::lock();
        let dir = copy_dir();
        let _ = fs::remove_file(dir.join("copy.tsx"));

        let messages = vec![Message::text(
            MessageRole::Assistant,
            "Use this:\n```tsx\nconst x = 1;\n```",
        )];
        let output = render_copy_from_messages("", &messages, false).unwrap();

        assert!(output.contains("code_blocks=1"));
        assert!(output.contains("copy_full_response=false"));
        assert!(output.contains("copy_selection=single_code_block"));
        assert!(output.contains("copy.tsx"));
        assert_eq!(
            fs::read_to_string(dir.join("copy.tsx")).unwrap(),
            "const x = 1;\n"
        );
    }

    #[test]
    fn copy_full_response_pref_writes_full_response_even_with_single_code_block_like_ts() {
        let _guard = crate::test_env::lock();
        let dir = copy_dir();
        let _ = fs::remove_file(dir.join(RESPONSE_FILENAME));
        let _ = fs::remove_file(dir.join("copy.tsx"));

        let messages = vec![Message::text(
            MessageRole::Assistant,
            "Use this:\n```tsx\nconst x = 1;\n```",
        )];
        let output = render_copy_from_messages("", &messages, true).unwrap();

        assert!(output.contains("code_blocks=1"));
        assert!(output.contains("copy_full_response=true"));
        assert!(output.contains("copy_selection=full_response"));
        assert!(output.contains(RESPONSE_FILENAME));
        assert_eq!(
            fs::read_to_string(dir.join(RESPONSE_FILENAME)).unwrap(),
            "Use this:\n```tsx\nconst x = 1;\n```"
        );
        assert!(!dir.join("copy.tsx").exists());
    }

    #[test]
    fn copy_limits_assistant_lookback_to_twenty() {
        let messages = (0..25)
            .map(|index| Message::text(MessageRole::Assistant, format!("message {index}")))
            .collect::<Vec<_>>();
        let texts = collect_recent_assistant_texts(&messages);
        assert_eq!(texts.len(), MAX_LOOKBACK);
        assert_eq!(texts[0], "message 24");
        assert_eq!(texts[19], "message 5");
    }
}

pub fn copy_text_with_fallback(text: &str) -> Result<String, CliError> {
    let clipboard = write_native_clipboard(text);
    let file = write_to_fallback_file(text, RESPONSE_FILENAME)?;
    Ok(format!(
        "clipboard_written={}\nfallback_file={}",
        clipboard.written,
        file.display()
    ))
}
