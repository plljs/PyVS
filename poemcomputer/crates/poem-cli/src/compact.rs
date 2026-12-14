use crate::{CliContext, CliError};
use poem_core::compact::compact_preservation_split;
use poem_core::compact_summarize::{
    CompactSummarizeRuntime, ConfiguredCompactSummarizeRuntime, format_messages_for_compact_prompt,
};
use poem_i18n::{t, t_with_params};
use poem_protocol::{Message, SessionId};
use poem_session::legacy_project::LegacyProjectSessionStore;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(test)]
#[derive(Debug, Clone)]
struct FixedCompactSummarizeRuntime {
    text: String,
}

#[cfg(test)]
impl CompactSummarizeRuntime for FixedCompactSummarizeRuntime {
    fn create_provider(
        &self,
        _model: &str,
    ) -> Result<poem_api::provider::RealModelProvider, String> {
        Err("fixed compact summary runtime does not create providers".to_string())
    }

    fn summarize_text(
        &self,
        _session_id: &SessionId,
        _model: &str,
        transcript: &str,
        _custom_instructions: Option<&str>,
    ) -> Result<String, String> {
        if transcript.trim().is_empty() {
            return Err("compact summarize: empty transcript".to_string());
        }
        Ok(self.text.clone())
    }
}

/// 解析 `/compact` 使用的摘要 runtime。
pub fn resolve_compact_summarize_runtime(context: &CliContext) -> Arc<dyn CompactSummarizeRuntime> {
    #[cfg(test)]
    if let Ok(text) = std::env::var("POEM_COMPACT_FIXED_SUMMARY") {
        if !text.trim().is_empty() {
            return Arc::new(FixedCompactSummarizeRuntime { text });
        }
    }
    let ctx = Arc::new(context.clone());
    Arc::new(ConfiguredCompactSummarizeRuntime::new(
        move |model: &str| {
            crate::runtime::build_http_provider_for_model(ctx.as_ref(), model)
                .ok_or_else(|| t("compact.apiNotConfigured"))
        },
    ))
}

/// Compact 结果（模型摘要或测试注入的摘要文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCompactResult {
    /// Whether an older portion of the conversation was replaced by a summary.
    pub did_compact: bool,
    /// 压缩前消息数。
    pub messages_before: usize,
    /// 压缩后消息数。
    pub messages_after: usize,
    /// Index in the original history where the preserved recent tail starts.
    pub recent_start: usize,
    /// 压缩后的消息列表（供 TUI 写回 `history`）。
    pub messages: Vec<Message>,
    /// 人类可读摘要行。
    pub summary_line: String,
}

/// TUI `/compact` 成功后展示的简短文本。
///
/// TS Ink 路径会渲染 `CompactSummary`，普通屏幕中只展示 "Compacted" 和
/// expand-history 快捷键，transcript 模式才展开摘要正文。
pub fn render_tui_compact_result(result: &LocalCompactResult) -> String {
    if !result.did_compact {
        return format!(
            "{}\n\
             messages_before={}\n\
             messages_after={}",
            t("cli.compact.tuiNoCompactionNeeded"),
            result.messages_before,
            result.messages_after
        );
    }
    format!(
        "{}\n\
         messages_before={}\n\
         messages_after={}\n\
         summary={}",
        t("cli.compact.tuiCompacted"),
        result.messages_before,
        result.messages_after,
        result.summary_line
    )
}

fn compact_keep_recent(message_count: usize) -> usize {
    match message_count {
        n if n <= 4 => 2,
        n if n <= 12 => 4,
        _ => 8,
    }
}

fn compact_model_for_context(context: &CliContext) -> String {
    context
        .config
        .get("model")
        .cloned()
        .or_else(|| context.config.get("defaultModel").cloned())
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| {
            context
                .runtime_config
                .project
                .api
                .model
                .clone()
                .unwrap_or_else(|| "poem-default".to_string())
        })
}

pub(crate) fn session_id_for_compact(context: &CliContext) -> Result<SessionId, CliError> {
    let session_text = context
        .config
        .get("currentSessionId")
        .or_else(|| context.config.get("sessionId"))
        .cloned()
        .or_else(|| context.sessions.last().cloned())
        .ok_or_else(|| CliError::Config {
            reason: t("cli.compact.noActiveSessionId"),
        })?;
    SessionId::new(&session_text).map_err(|error| CliError::Config {
        reason: error.to_string(),
    })
}

/// 使用模型生成真实摘要并压缩消息历史（对齐 TS `/compact` 数据面）。
pub fn apply_model_backed_compact_messages(
    context: &CliContext,
    runtime: &dyn CompactSummarizeRuntime,
    messages: Vec<Message>,
    custom_instructions: Option<&str>,
) -> Result<LocalCompactResult, CliError> {
    let authority = crate::runtime::skill_context_authority(context);
    authority
        .validate(&messages)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let before = messages.len();
    if before == 0 {
        return Err(CliError::Config {
            reason: t("cli.compact.noConversationMessages"),
        });
    }
    if let Some(args) = custom_instructions
        .and_then(|text| text.strip_prefix("--recent"))
        .filter(|args| args.is_empty() || args.starts_with(char::is_whitespace))
    {
        let mut parts = args.trim().splitn(2, char::is_whitespace);
        let first = parts.next().unwrap_or("");
        let count = first.parse::<usize>().unwrap_or(8);
        if count == 0 {
            return Err(CliError::Config {
                reason: t("cli.compact.recentCountMustBePositive"),
            });
        }
        let focus = if first.parse::<usize>().is_ok() {
            parts.next().filter(|text| !text.trim().is_empty())
        } else {
            Some(args.trim()).filter(|text| !text.is_empty())
        };
        let user_turn = |message: &Message| {
            message.role == poem_protocol::MessageRole::User
                && !message.is_meta
                && message.content.iter().any(|block| {
                    matches!(
                        block,
                        poem_protocol::ContentBlock::Text { .. }
                            | poem_protocol::ContentBlock::Image { .. }
                            | poem_protocol::ContentBlock::Audio { .. }
                            | poem_protocol::ContentBlock::Document { .. }
                    )
                })
        };
        let end = messages.iter().rposition(user_turn).unwrap_or(0);
        let (candidate, _) = compact_preservation_split(&messages[..end], count);
        let start = messages[..=candidate]
            .iter()
            .rposition(user_turn)
            .unwrap_or(0);
        if start >= end {
            return Ok(LocalCompactResult {
                did_compact: false,
                messages_before: before,
                messages_after: before,
                recent_start: end,
                messages,
                summary_line: t("cli.compact.noRecentTurns"),
            });
        }
        let transcript = format_messages_for_compact_prompt(
            &messages[start..end]
                .iter()
                .filter(|message| message.role != poem_protocol::MessageRole::System)
                .cloned()
                .collect::<Vec<_>>(),
        );
        let model = compact_model_for_context(context);
        let summary = runtime
            .summarize_recent_text(
                &session_id_for_compact(context)?,
                &model,
                &transcript,
                focus,
            )
            .map_err(|reason| CliError::Config { reason })?;
        authority
            .validate(&messages)
            .map_err(|error| CliError::Config {
                reason: error.to_string(),
            })?;
        let output = poem_core::compact_summarize::apply_recent_compact_summary_for_model(
            &model, messages, start, end, &summary,
        )
        .map_err(|reason| CliError::Config { reason })?;
        return Ok(LocalCompactResult {
            did_compact: true,
            messages_before: before,
            messages_after: output.len(),
            recent_start: end,
            messages: output,
            summary_line: summary,
        });
    }
    let mut keep_recent = compact_keep_recent(before);
    // GUI transcripts may store an entire tool-heavy turn in one message.
    // Retention must have a size budget as well as a message-count budget.
    while keep_recent > 0 {
        let (split, _) = compact_preservation_split(&messages, keep_recent);
        if poem_core::compact::estimate_messages_tokens(&messages[split..]) <= 8_000 {
            break;
        }
        keep_recent -= 1;
    }
    let (start_index, _) = compact_preservation_split(&messages, keep_recent);
    if start_index == 0 {
        return Ok(LocalCompactResult {
            did_compact: false,
            messages_before: before,
            messages_after: before,
            recent_start: 0,
            messages,
            summary_line: format!(
                "no compaction needed (messages={before}, keep_recent={keep_recent})"
            ),
        });
    }
    let old_slice: Vec<Message> = messages
        .iter()
        .take(start_index)
        .filter(|message| message.role != poem_protocol::MessageRole::System)
        .cloned()
        .collect();
    let transcript = format_messages_for_compact_prompt(&old_slice);
    let model = compact_model_for_context(context);
    let session_id = session_id_for_compact(context)?;
    let summary_text = runtime
        .summarize_text(&session_id, &model, &transcript, custom_instructions)
        .map_err(|reason| CliError::Config {
            reason: t_with_params(
                "cli.compact.summarizationFailed",
                &[("reason", reason.as_str())],
            ),
        })?;
    authority
        .validate(&messages)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let compacted = poem_core::compact_summarize::apply_model_compact_messages_for_model(
        &model,
        messages,
        keep_recent,
        &summary_text,
        custom_instructions,
    )
    .map_err(|reason| CliError::Config {
        reason: format!("{reason}"),
    })?;
    if compacted.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.compact.emptyConversationPreserved"),
        });
    }
    let after = compacted.len();
    let mut summary_line = summary_text;
    if let Some(instr) = custom_instructions.filter(|s| !s.trim().is_empty()) {
        summary_line.push_str(&format!("; custom_instructions={instr}"));
    }
    Ok(LocalCompactResult {
        did_compact: true,
        messages_before: before,
        messages_after: after,
        recent_start: start_index,
        messages: compacted,
        summary_line,
    })
}

fn legacy_config_home() -> Option<PathBuf> {
    std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
}

fn current_session_id(context: &CliContext) -> Option<String> {
    context
        .config
        .get("currentSessionId")
        .or_else(|| context.config.get("sessionId"))
        .cloned()
        .or_else(|| context.sessions.last().cloned())
}

/// 从 legacy project JSONL 加载当前会话消息（无盘时返回空）。
pub fn load_session_messages_for_compact(context: &CliContext) -> Result<Vec<Message>, CliError> {
    let Some(session_text) = current_session_id(context) else {
        return Ok(Vec::new());
    };
    let session_id = SessionId::new(&session_text).map_err(|error| CliError::Config {
        reason: error.to_string(),
    })?;
    // 查询执行、显式压缩、GUI/TUI恢复和便携式导出均
    // 在此处持久化其权威的压缩后历史记录。优先使用它而不是
    // 旧版JSONL，这样后续的`/context`或`/compact`就无法恢复
    // 已被压缩移除的消息。
    match crate::context_state::load_session_context_state(context, &session_id) {
        Ok(Some(state)) if !state.history().is_empty() => {
            return Ok(state.history().to_vec());
        }
        Ok(Some(_)) => {
            tracing::warn!(
                session_id = session_id.as_str(),
                "{}",
                t("cli.log.compactStateEmpty")
            );
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(session_id = session_id.as_str(), error = %error, "{}", t("cli.log.compactStateInvalid"));
        }
    }
    let Some(config_home) = legacy_config_home() else {
        return Ok(Vec::new());
    };
    let store = LegacyProjectSessionStore::new(&config_home);
    let conversation = store
        .load_resumable_conversation(&context.workspace_root, &session_id)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.compact.failedLoadTranscript",
                &[("error", error.to_string().as_str())],
            ),
        })?;
    Ok(conversation.messages)
}

/// 渲染 compact 命令输出（需已注入 `CompactSummarizeRuntime`）。
pub fn render_compact(
    context: &mut CliContext,
    runtime: &dyn CompactSummarizeRuntime,
    instructions: Option<&str>,
) -> Result<String, CliError> {
    let messages = load_session_messages_for_compact(context)?;
    if messages.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.compact.noResumableMessages"),
        });
    }
    let result = apply_model_backed_compact_messages(context, runtime, messages, instructions)?;
    if !result.did_compact {
        return Ok(format!(
            "PoemAI compact (not needed)\n\
             messages_before={}\n\
             messages_after={}\n\
             compact_generation_persisted=false",
            result.messages_before, result.messages_after,
        ));
    }
    let session_id = session_id_for_compact(context)?;
    if result.messages.is_empty() {
        return Err(CliError::Config {
            reason: t("cli.compact.refusingEmptyPersist"),
        });
    }
    crate::context_state::save_compacted_context_state(context, &session_id, &result.messages)?;
    Ok(format!(
        "PoemAI compact (model-backed)\n\
         messages_before={}\n\
         messages_after={}\n\
         summary={}\n\
         compact_generation_persisted=true",
        result.messages_before, result.messages_after, result.summary_line,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_api::provider::RealModelProvider;
    use poem_core::compact_summarize::ConfiguredCompactSummarizeRuntime;
    use poem_protocol::MessageRole;

    struct StaticSummaryRuntime {
        summary: String,
    }

    impl CompactSummarizeRuntime for StaticSummaryRuntime {
        fn create_provider(&self, _model: &str) -> Result<RealModelProvider, String> {
            Err("not used in static test runtime".to_string())
        }

        fn summarize_text(
            &self,
            _session_id: &SessionId,
            _model: &str,
            transcript: &str,
            _custom_instructions: Option<&str>,
        ) -> Result<String, String> {
            if transcript.trim().is_empty() {
                return Err("compact summarize: empty transcript".to_string());
            }
            Ok(self.summary.clone())
        }
    }

    fn test_context_with_session() -> CliContext {
        let mut context = CliContext::snapshot();
        context.sessions.push("test-session-1".to_string());
        context
    }

    #[test]
    fn prompt_recent_compact_preserves_earlier_history_and_current_turn() {
        let context = test_context_with_session();
        let runtime = StaticSummaryRuntime {
            summary: "recent work preserved".into(),
        };
        let messages = (0..12)
            .map(|i| {
                Message::text(
                    if i % 2 == 0 {
                        MessageRole::User
                    } else {
                        MessageRole::Assistant
                    },
                    format!("turn {i}"),
                )
            })
            .collect::<Vec<_>>();
        let result = apply_model_backed_compact_messages(
            &context,
            &runtime,
            messages.clone(),
            Some("--recent 2 focus on tests"),
        )
        .unwrap();
        assert!(result.did_compact);
        assert_eq!(&result.messages[..8], &messages[..8]);
        assert_eq!(
            &result.messages[result.messages.len() - 2..],
            &messages[10..]
        );
        assert!(
            result.messages[8]
                .text_content()
                .contains("recent work preserved")
        );
        assert!(
            apply_model_backed_compact_messages(&context, &runtime, messages, Some("--recent 0"))
                .is_err()
        );
    }

    #[test]
    fn prompt_recent_cli_delivers_actual_removed_read_reference_without_replaying_content() {
        let context = test_context_with_session();
        let runtime = StaticSummaryRuntime {
            summary: "recent summary".into(),
        };
        let mut history = (0..6)
            .map(|i| {
                Message::text(
                    if i % 2 == 0 {
                        MessageRole::User
                    } else {
                        MessageRole::Assistant
                    },
                    format!("older {i}"),
                )
            })
            .collect::<Vec<_>>();
        history.push(Message::text(MessageRole::User, "recent file task"));
        let id = poem_protocol::ToolUseId::new("cli-compact-read").unwrap();
        history.push(Message::new(
            MessageRole::Assistant,
            vec![poem_protocol::ContentBlock::ToolUse {
                id: id.clone(),
                name: "Read".into(),
                input_json: r#"{"file_path":"historical.rs"}"#.into(),
            }],
        ));
        history.push(Message::new(
            MessageRole::User,
            vec![poem_protocol::ContentBlock::ToolResult {
                tool_use_id: id,
                content: "private file body".into(),
                is_error: false,
            }],
        ));
        history.push(Message::text(MessageRole::Assistant, "recent reply"));
        history.push(Message::text(MessageRole::User, "current task"));
        let result = apply_model_backed_compact_messages(
            &context,
            &runtime,
            history.clone(),
            Some("--recent 2"),
        )
        .unwrap();
        assert!(result.did_compact);
        assert_eq!(&result.messages[..6], &history[..6]);
        let hint = result
            .messages
            .iter()
            .find(|m| m.is_meta && m.text_content().contains("poem.compact.references"))
            .unwrap();
        assert!(hint.text_content().contains("historical.rs"));
        assert!(!hint.text_content().contains("private file body"));
        assert!(
            hint.text_content()
                .contains("system-reminder-compact-file-reference.md")
        );
        assert_eq!(result.messages.last(), history.last());
    }

    fn apply_with_static_summary(
        _context: &CliContext,
        messages: Vec<Message>,
        summary: &str,
        instructions: Option<&str>,
    ) -> Result<LocalCompactResult, CliError> {
        let before = messages.len();
        let keep_recent = compact_keep_recent(before);
        let (recent_start, _) = compact_preservation_split(&messages, keep_recent);
        let compacted = poem_core::compact_summarize::apply_model_compact_messages(
            messages,
            keep_recent,
            summary,
            instructions,
        )
        .map_err(|reason| CliError::Config {
            reason: format!("{reason}"),
        })?;
        let after = compacted.len();
        let mut summary_line = summary.to_string();
        if let Some(instr) = instructions.filter(|s| !s.trim().is_empty()) {
            summary_line.push_str(&format!("; custom_instructions={instr}"));
        }
        Ok(LocalCompactResult {
            did_compact: true,
            messages_before: before,
            messages_after: after,
            recent_start,
            messages: compacted,
            summary_line,
        })
    }

    #[test]
    fn model_compact_reduces_long_conversation() {
        let context = test_context_with_session();
        let messages: Vec<Message> = (0..20)
            .map(|i| {
                Message::text(
                    if i % 2 == 0 {
                        MessageRole::User
                    } else {
                        MessageRole::Assistant
                    },
                    format!("message {i} with some content"),
                )
            })
            .collect();
        let result = apply_with_static_summary(
            &context,
            messages,
            "User discussed refactoring and tests.",
            None,
        )
        .unwrap();
        assert!(result.messages_after < result.messages_before);
        assert_eq!(result.messages[0].role, MessageRole::System);
    }

    #[test]
    fn compact_empty_messages_errors() {
        let context = test_context_with_session();
        let runtime =
            ConfiguredCompactSummarizeRuntime::new(|_| Err("no provider in unit test".to_string()));
        let error =
            apply_model_backed_compact_messages(&context, &runtime, vec![], None).unwrap_err();
        assert!(error.to_string().contains("no conversation messages"));
    }

    #[test]
    fn compact_short_conversation_is_a_successful_noop() {
        let context = test_context_with_session();
        let runtime = ConfiguredCompactSummarizeRuntime::new(|_| {
            Err("summary provider must not be called for a no-op".to_string())
        });
        let messages = vec![
            Message::text(MessageRole::User, "hello"),
            Message::text(MessageRole::Assistant, "hi"),
        ];

        let result = apply_model_backed_compact_messages(&context, &runtime, messages, None)
            .expect("short conversations should not fail /compact");

        assert!(!result.did_compact);
        assert_eq!(result.messages_before, result.messages_after);
        assert!(render_tui_compact_result(&result).starts_with("No compaction needed"));
    }

    #[test]
    fn compact_single_large_gui_turn_uses_summary_instead_of_noop() {
        let context = test_context_with_session();
        let runtime = StaticSummaryRuntime {
            summary: "PCB task and tool results preserved".into(),
        };
        let messages = vec![Message::text(
            MessageRole::Assistant,
            "large tool output ".repeat(5000),
        )];
        let result =
            apply_model_backed_compact_messages(&context, &runtime, messages, None).unwrap();
        assert!(result.did_compact);
        assert_eq!(result.recent_start, 1);
        assert!(
            result.messages[0]
                .text_content()
                .contains("PCB task and tool results preserved")
        );
        assert!(poem_core::compact::estimate_messages_tokens(&result.messages) < 100);
    }

    #[test]
    fn render_compact_without_transcript_fail_closed() {
        let mut context = CliContext::snapshot();
        let runtime = ConfiguredCompactSummarizeRuntime::new(|_| Err("no provider".to_string()));
        let error = render_compact(&mut context, &runtime, None).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("compact:"));
    }

    #[test]
    fn compact_reports_custom_instructions_in_summary_line() {
        let context = test_context_with_session();
        let messages: Vec<Message> = (0..16)
            .map(|i| Message::text(MessageRole::User, format!("line {i}")))
            .collect();
        let result = apply_with_static_summary(
            &context,
            messages,
            "focused summary",
            Some("focus on tests"),
        )
        .unwrap();
        assert!(
            result
                .summary_line
                .contains("custom_instructions=focus on tests")
        );
    }

    #[test]
    fn tui_compact_result_uses_ts_compacted_label() {
        let context = test_context_with_session();
        let messages: Vec<Message> = (0..16)
            .map(|i| Message::text(MessageRole::User, format!("line {i}")))
            .collect();
        let result = apply_with_static_summary(&context, messages, "summary body", None).unwrap();
        let output = render_tui_compact_result(&result);
        assert!(output.starts_with("Compacted"));
        assert!(output.contains("ctrl+o"));
        assert!(output.contains("messages_before=16"));
    }

    #[test]
    fn static_summary_runtime_type_compiles() {
        let _ = StaticSummaryRuntime {
            summary: "x".to_string(),
        };
    }
}
