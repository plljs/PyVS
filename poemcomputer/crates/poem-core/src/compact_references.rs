//! Bounded historical hints, never restored bodies, execution requests or grants.
use poem_protocol::{ContentBlock, Message, MessageRole};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct FileHint {
    path: String,
    origin: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct SkillHint {
    name: String,
    revision: String,
}
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub(crate) struct References {
    read_files: Vec<FileHint>,
    skill_sources: Vec<SkillHint>,
    limits_reached: bool,
}
#[derive(Serialize, Deserialize)]
struct Envelope {
    kind: String,
    version: u32,
    scope: String,
    #[serde(flatten)]
    references: References,
}

fn previous(message: &Message) -> Option<Envelope> {
    if message.role != MessageRole::User
        || !message.is_meta
        || !message.skill_context.is_empty()
        || message.content.is_empty()
        || message.content.len() > 2
        || !message
            .content
            .iter()
            .all(|block| matches!(block, ContentBlock::Text { .. }))
    {
        return None;
    }
    let ContentBlock::Text { text } = message.content.first()? else {
        return None;
    };
    if text.len() > 6_000 {
        return None;
    }
    let value: Envelope = serde_json::from_str(text).ok()?;
    (value.kind == "poem.compact.references"
        && value.version == 1
        && matches!(
            value.scope.as_str(),
            "old_prefix" | "recent_segment" | "local_transform"
        )
        && value.references.read_files.len() <= 16
        && value.references.skill_sources.len() <= 16)
        .then_some(value)
}

pub(crate) fn collect(removed: &[Message], all: &[Message]) -> References {
    collect_filtered(removed, all, |_| true, |_| true)
}

fn collect_filtered(
    removed: &[Message],
    all: &[Message],
    include_result: impl Fn(&ContentBlock) -> bool,
    include_message: impl Fn(&Message) -> bool,
) -> References {
    let mut result = References::default();
    let current = crate::context_authority::dependencies(all)
        .unwrap_or_default()
        .into_iter()
        .map(|binding| (binding.name, binding.catalog_revision))
        .collect::<BTreeMap<_, _>>();
    let mut files = BTreeSet::new();
    let mut skills = BTreeSet::new();
    let mut file_budget = 1_600usize;
    let mut skill_budget = 800usize;
    let mut calls = HashMap::<String, Option<String>>::new();
    let mut ids = BTreeSet::new();
    let add_file = |path: String,
                    origin: &str,
                    result: &mut References,
                    files: &mut BTreeSet<String>,
                    budget: &mut usize| {
        if files.contains(&path) {
            return;
        }
        let hint = FileHint {
            path: path.clone(),
            origin: origin.into(),
        };
        let size = serde_json::to_string(&hint)
            .map(|s| s.len())
            .unwrap_or(usize::MAX);
        if path.is_empty() || path.len() > 2_048 || result.read_files.len() >= 16 || size > *budget
        {
            result.limits_reached = true;
            return;
        }
        *budget -= size;
        files.insert(path);
        result.read_files.push(hint);
    };
    let add_skill = |name: &str,
                     revision: &str,
                     result: &mut References,
                     skills: &mut BTreeSet<String>,
                     budget: &mut usize| {
        if current.get(name).map(String::as_str) != Some(revision) || skills.contains(name) {
            return;
        }
        let hint = SkillHint {
            name: name.into(),
            revision: revision.into(),
        };
        let size = serde_json::to_string(&hint)
            .map(|s| s.len())
            .unwrap_or(usize::MAX);
        if result.skill_sources.len() >= 16 || size > *budget {
            result.limits_reached = true;
            return;
        }
        *budget -= size;
        skills.insert(name.into());
        result.skill_sources.push(hint);
    };
    for message in removed {
        let include_context = if !message.skill_context.is_empty() || message.is_meta {
            include_message(message)
        } else {
            false
        };
        if let Some(old) = previous(message).filter(|_| include_context) {
            result.limits_reached |= old.references.limits_reached;
            for file in old.references.read_files {
                add_file(
                    file.path,
                    "carried_reference_hint",
                    &mut result,
                    &mut files,
                    &mut file_budget,
                );
            }
            for skill in old.references.skill_sources {
                add_skill(
                    &skill.name,
                    &skill.revision,
                    &mut result,
                    &mut skills,
                    &mut skill_budget,
                );
            }
        }
        for binding in message.skill_context.iter().filter(|_| include_context) {
            add_skill(
                &binding.name,
                &binding.catalog_revision,
                &mut result,
                &mut skills,
                &mut skill_budget,
            );
        }
        for block in &message.content {
            if message.role == MessageRole::Assistant {
                if let ContentBlock::ToolUse {
                    id,
                    name,
                    input_json,
                } = block
                {
                    let key = id.as_str().to_string();
                    if ids.contains(&key) {
                        calls.remove(&key);
                        continue;
                    }
                    if ids.len() >= 256 {
                        result.limits_reached = true;
                        continue;
                    }
                    ids.insert(key.clone());
                    let path = if name == "Read" && input_json.len() <= 8_192 {
                        serde_json::from_str::<serde_json::Value>(input_json)
                            .ok()
                            .and_then(|value| value["file_path"].as_str().map(str::to_string))
                    } else {
                        None
                    };
                    calls.insert(key, path);
                }
            } else if message.role == MessageRole::User {
                let matched = match block {
                    ContentBlock::ToolResult {
                        tool_use_id,
                        is_error,
                        ..
                    }
                    | ContentBlock::ToolResultBlocks {
                        tool_use_id,
                        is_error,
                        ..
                    } => Some((tool_use_id, *is_error)),
                    _ => None,
                };
                if let Some((id, error)) = matched {
                    if let Some(Some(path)) = calls.remove(id.as_str()) {
                        if !error && include_result(block) {
                            add_file(
                                path,
                                "successful_read_request",
                                &mut result,
                                &mut files,
                                &mut file_budget,
                            );
                        }
                    }
                }
            }
        }
    }
    result
}

fn guidance(model: &str, references: &References) -> String {
    let mut context = poem_agent::builtin_prompt_catalog::PromptContext::default()
        .fact("state:compact_references");
    if !references.read_files.is_empty() {
        context = context.fact("compact_reference:files");
    }
    if !references.skill_sources.is_empty() {
        context = context.fact("compact_reference:skills");
    }
    poem_agent::builtin_prompt_catalog::assemble_with_context(
        model,
        "scenario",
        "compact_reference_restore",
        "standard",
        1_800,
        &context,
    )
    .text
}

pub(crate) fn append(
    model: &str,
    output: &mut Vec<Message>,
    index: usize,
    scope: &str,
    references: References,
) {
    if references.read_files.is_empty() && references.skill_sources.is_empty() {
        return;
    }
    let guidance = guidance(model, &references);
    let envelope = Envelope {
        kind: "poem.compact.references".into(),
        version: 1,
        scope: scope.into(),
        references,
    };
    let Ok(data) = serde_json::to_string(&envelope) else {
        return;
    };
    if data.len() + guidance.len() > 6_000 {
        return;
    }
    let message = Message::new(
        MessageRole::User,
        vec![
            ContentBlock::Text { text: data },
            ContentBlock::Text { text: guidance },
        ],
    )
    .with_meta(true);
    output.insert(index.min(output.len()), message);
}

fn source_revisions(messages: &[Message]) -> Option<BTreeMap<String, String>> {
    Some(
        crate::context_authority::dependencies(messages)
            .ok()?
            .into_iter()
            .map(|binding| (binding.name, binding.catalog_revision))
            .collect(),
    )
}

fn bounded(references: References, current: &BTreeMap<String, String>) -> References {
    let mut result = References {
        limits_reached: references.limits_reached,
        ..Default::default()
    };
    let mut paths = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut file_budget = 1_600usize;
    let mut skill_budget = 800usize;
    for mut hint in references.read_files {
        if paths.contains(&hint.path) {
            continue;
        }
        if !matches!(
            hint.origin.as_str(),
            "successful_read_request" | "carried_reference_hint"
        ) {
            hint.origin = "carried_reference_hint".into();
        }
        let size = serde_json::to_string(&hint)
            .map(|s| s.len())
            .unwrap_or(usize::MAX);
        if hint.path.is_empty()
            || hint.path.len() > 2_048
            || result.read_files.len() >= 16
            || size > file_budget
        {
            result.limits_reached = true;
            continue;
        }
        file_budget -= size;
        paths.insert(hint.path.clone());
        result.read_files.push(hint);
    }
    for hint in references.skill_sources {
        if names.contains(&hint.name) || current.get(&hint.name) != Some(&hint.revision) {
            continue;
        }
        let size = serde_json::to_string(&hint)
            .map(|s| s.len())
            .unwrap_or(usize::MAX);
        if result.skill_sources.len() >= 16 || size > skill_budget {
            result.limits_reached = true;
            continue;
        }
        skill_budget -= size;
        names.insert(hint.name.clone());
        result.skill_sources.push(hint);
    }
    result
}

fn merge(
    mut left: References,
    right: References,
    current: &BTreeMap<String, String>,
) -> References {
    left.limits_reached |= right.limits_reached;
    left.read_files.extend(right.read_files);
    left.skill_sources.extend(right.skill_sources);
    bounded(left, current)
}

fn covers(visible: &References, lost: &References) -> bool {
    (!lost.limits_reached || visible.limits_reached)
        && lost.read_files.iter().all(|hint| {
            visible
                .read_files
                .iter()
                .any(|other| other.path == hint.path)
        })
        && lost.skill_sources.iter().all(|hint| {
            visible
                .skill_sources
                .iter()
                .any(|other| other.name == hint.name && other.revision == hint.revision)
        })
}

pub(crate) fn relevant(messages: &[Message]) -> bool {
    messages.iter().any(|message| {
        !message.skill_context.is_empty()
            || previous(message).is_some()
            || (message.role == MessageRole::Assistant
                && message
                    .content
                    .iter()
                    .any(|block| matches!(block,ContentBlock::ToolUse{name,..} if name=="Read")))
    })
}

/// Preserve only records removed/changed by an actual local transformation.
/// No model is known here: emit data, then bind guidance at query admission.
pub(crate) fn preserve_local(input: &[Message], output: &mut Vec<Message>) -> bool {
    if input == output.as_slice() {
        return false;
    }
    let Some(current) = source_revisions(output) else {
        return false;
    };
    let lost = {
        let mut retained = HashMap::<&str, Vec<&ContentBlock>>::new();
        for message in output.iter().filter(|m| m.role == MessageRole::User) {
            for block in &message.content {
                if let ContentBlock::ToolResult { tool_use_id, .. }
                | ContentBlock::ToolResultBlocks { tool_use_id, .. } = block
                {
                    retained
                        .entry(tool_use_id.as_str())
                        .or_default()
                        .push(block);
                }
            }
        }
        bounded(
            collect_filtered(
                input,
                input,
                |block| {
                    let id = match block {
                        ContentBlock::ToolResult { tool_use_id, .. }
                        | ContentBlock::ToolResultBlocks { tool_use_id, .. } => {
                            tool_use_id.as_str()
                        }
                        _ => return false,
                    };
                    !retained
                        .get(id)
                        .is_some_and(|blocks| blocks.contains(&block))
                },
                |message| !output.iter().any(|other| other == message),
            ),
            &current,
        )
    };
    if lost.read_files.is_empty() && lost.skill_sources.is_empty() {
        return false;
    }
    let mut visible = References::default();
    for message in output.iter() {
        if let Some(envelope) = previous(message) {
            visible = merge(visible, envelope.references, &current);
        }
    }
    if covers(&visible, &lost) {
        return false;
    }
    let references = merge(lost, visible, &current);
    let envelope = Envelope {
        kind: "poem.compact.references".into(),
        version: 1,
        scope: "local_transform".into(),
        references,
    };
    let Ok(data) = serde_json::to_string(&envelope) else {
        return false;
    };
    if data.len() > 4_200 {
        return false;
    }
    output.retain(|message| previous(message).is_none());
    let index = output
        .iter()
        .take_while(|message| message.role == MessageRole::System)
        .count();
    output.insert(
        index,
        Message::new(MessageRole::User, vec![ContentBlock::Text { text: data }]).with_meta(true),
    );
    true
}

pub(crate) fn pending_guidance_tokens(messages: &[Message]) -> usize {
    messages
        .iter()
        .filter(|message| message.content.len() == 1 && previous(message).is_some())
        .count()
        .saturating_mul(450)
}

/// Refresh only recognized data envelopes, never arbitrary meta/tool content.
pub(crate) fn refresh(model: &str, messages: &mut Vec<Message>) {
    let Some(current) = source_revisions(messages) else {
        return;
    };
    messages.retain_mut(|message| {
        let Some(mut envelope) = previous(message) else {
            return true;
        };
        envelope.references = bounded(envelope.references, &current);
        if envelope.references.read_files.is_empty() && envelope.references.skill_sources.is_empty()
        {
            return false;
        }
        let text = guidance(model, &envelope.references);
        let Ok(data) = serde_json::to_string(&envelope) else {
            return true;
        };
        if data.len() + text.len() > 6_000 {
            return true;
        }
        message.content = vec![ContentBlock::Text { text: data }];
        if !text.is_empty() {
            message.content.push(ContentBlock::Text { text });
        }
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{SkillContextBinding, ToolUseId};
    fn read(id: &str, path: &str, error: bool) -> Vec<Message> {
        let id = ToolUseId::new(id).unwrap();
        vec![
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "Read".into(),
                    input_json: serde_json::json!({"file_path":path}).to_string(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "PRIVATE FILE BODY".into(),
                    is_error: error,
                }],
            ),
        ]
    }

    fn local_history(large: bool) -> Vec<Message> {
        let mut history = vec![
            Message::text(MessageRole::System, "host"),
            Message::text(MessageRole::User, "old request"),
        ];
        let mut old = read("local-old", "old.rs", false);
        if let ContentBlock::ToolResult { content, .. } = &mut old[1].content[0] {
            *content = if large {
                "OLD PRIVATE BODY ".repeat(2_000)
            } else {
                "tiny".into()
            };
        }
        history.extend(old);
        history.push(Message::text(MessageRole::Assistant, "old response"));
        if large {
            for n in 0..8 {
                history.push(Message::text(
                    MessageRole::User,
                    format!("completed request {n}"),
                ));
                history.push(Message::text(MessageRole::Assistant, "completed response"));
            }
        }
        history.push(Message::text(MessageRole::User, "latest file request"));
        history.extend(read("local-recent", "recent.rs", false));
        history.push(Message::text(
            MessageRole::Assistant,
            "latest file response",
        ));
        history.push(Message::text(MessageRole::User, "current request"));
        history
    }

    #[test]
    fn prompt_local_compaction_strategies_retain_only_changed_read_record_hints() {
        use crate::compact::{CompactStrategy, ContextCompactor};
        for strategy in [
            CompactStrategy::Truncate,
            CompactStrategy::Summarize,
            CompactStrategy::Snip,
            CompactStrategy::Microcompact,
            CompactStrategy::ContextCollapse,
        ] {
            let history = local_history(true);
            let keep = if strategy == CompactStrategy::Microcompact {
                1
            } else {
                3
            };
            let compactor = ContextCompactor::new(1, keep, strategy);
            for mut output in [
                compactor.compact(history.clone()),
                compactor.compact_with_strategy(history.clone(), strategy),
            ] {
                assert!(
                    crate::compact::estimate_messages_tokens(&output)
                        < crate::compact::estimate_messages_tokens(&history),
                    "{strategy:?}"
                );
                let hint = output
                    .iter()
                    .find(|message| previous(message).is_some())
                    .expect("lost read must retain a hint");
                assert_eq!(
                    hint.content.len(),
                    1,
                    "model-less compaction emits data only"
                );
                assert!(hint.text_content().contains("old.rs"));
                assert!(!hint.text_content().contains("recent.rs"));
                assert!(!hint.text_content().contains("OLD PRIVATE BODY"));
                assert!(hint.text_content().contains("local_transform"));
                assert!(output.contains(history.last().unwrap()));
                refresh("gpt-5", &mut output);
                assert!(output.iter().any(|m| {
                    m.is_meta
                        && m.text_content()
                            .contains("system-reminder-compact-file-reference.md")
                }));
                poem_protocol::validate_tool_pairing(&output).unwrap();
            }
        }
    }

    #[test]
    fn prompt_reactive_sliding_and_direct_collapse_share_reference_preservation() {
        use crate::compact::{CompactStrategy, ContextCompactor};
        let history = local_history(true);
        let reactive = crate::compact::reactive_compact(history.clone(), 1_000);
        let direct = ContextCompactor::new(1, 3, CompactStrategy::ContextCollapse)
            .context_collapse(history.clone(), history.len() - 3);
        let mut sliding = history[..history.len() - 1].to_vec();
        for n in 0..260 {
            sliding.push(Message::text(MessageRole::User, format!("older {n}")));
            sliding.push(Message::text(MessageRole::Assistant, "finished"));
        }
        sliding.push(history.last().unwrap().clone());
        let staged = crate::staged_compaction::StagedCompactor::new(100_000).compact(
            sliding,
            crate::staged_compaction::OptimizationLevel::Aggressive,
        );
        for mut output in [reactive, direct, staged] {
            assert!(output.iter().any(|m| previous(m).is_some()));
            refresh("gemini-2.5-pro", &mut output);
            assert!(output.iter().any(|m| {
                m.text_content()
                    .contains("system-reminder-compact-file-reference.md")
            }));
            poem_protocol::validate_tool_pairing(&output).unwrap();
        }
    }

    #[test]
    fn prompt_local_reference_budget_keeps_original_when_reduction_would_grow_context() {
        let history = local_history(false);
        let output = crate::context_authority::transform(history.clone(), |messages| {
            vec![messages.last().unwrap().clone()]
        });
        assert_eq!(output, history);
        assert_eq!(
            crate::compact::reactive_compact(history.clone(), 0),
            history
        );
        assert!(!output.iter().any(|m| previous(m).is_some()));
    }

    #[test]
    fn prompt_reference_refresh_is_idempotent_prunes_unbound_skills_and_ignores_foreign_blocks() {
        let input = read("refresh", "old.rs", false);
        let refs = collect(&input, &input);
        let mut messages = Vec::new();
        append("gpt-5", &mut messages, 0, "old_prefix", refs);
        messages[0].content[1] = ContentBlock::Text {
            text: "STALE SOURCE GUIDANCE".into(),
        };
        let mut envelope = previous(&messages[0]).unwrap();
        envelope.references.skill_sources.push(SkillHint {
            name: "unbound".into(),
            revision: "unknown".into(),
        });
        messages[0].content[0] = ContentBlock::Text {
            text: serde_json::to_string(&envelope).unwrap(),
        };
        refresh("claude-sonnet-4-5", &mut messages);
        assert!(!messages[0].text_content().contains("STALE SOURCE"));
        assert!(!messages[0].text_content().contains("unbound"));
        let once = messages.clone();
        refresh("claude-sonnet-4-5", &mut messages);
        assert_eq!(once, messages);
        let mut foreign = messages[0].clone();
        foreign.content.push(ContentBlock::ToolUse {
            id: ToolUseId::new("foreign").unwrap(),
            name: "Read".into(),
            input_json: "{}".into(),
        });
        let original = foreign.clone();
        let mut foreign = vec![foreign];
        refresh("gpt-5", &mut foreign);
        assert_eq!(foreign[0], original);
        let mut ordinary = messages[0].clone();
        ordinary.is_meta = false;
        let mut ordinary = vec![ordinary.clone()];
        refresh("gpt-5", &mut ordinary);
        assert!(!ordinary[0].is_meta);
    }

    #[test]
    fn prompt_local_transform_carries_old_reference_without_replaying_guidance_or_bodies() {
        let input = read("carried", "old.rs", false);
        let mut history = Vec::new();
        append(
            "gpt-5",
            &mut history,
            0,
            "old_prefix",
            collect(&input, &input),
        );
        history.push(Message::text(
            MessageRole::User,
            "discardable old context ".repeat(1_000),
        ));
        history.push(Message::text(MessageRole::User, "current request"));
        let output = crate::context_authority::transform(history, |messages| {
            vec![messages.last().unwrap().clone()]
        });
        let hint = output.iter().find(|m| previous(m).is_some()).unwrap();
        assert_eq!(hint.content.len(), 1);
        assert!(hint.text_content().contains("carried_reference_hint"));
        assert!(!hint.text_content().contains("### Source:"));
    }

    #[test]
    fn prompt_real_provider_boundary_binds_data_only_history_and_new_preflight_hints() {
        use crate::backend::{CoreBackend, QueryStartRequest};
        struct Provider {
            model: String,
        }
        impl poem_api::ModelProvider for Provider {
            fn name(&self) -> &'static str {
                "reference-admission-fixture"
            }
            fn stream_message(
                &self,
                request: poem_api::ModelRequest,
            ) -> Result<poem_api::ModelStreamResponse, poem_api::ApiError> {
                assert_eq!(request.model, self.model);
                let hint = request
                    .messages
                    .iter()
                    .find(|m| previous(m).is_some())
                    .expect("reference reaches provider");
                assert_eq!(hint.content.len(), 2);
                assert!(
                    hint.text_content()
                        .contains("system-reminder-compact-file-reference.md")
                );
                assert!(!hint.text_content().contains("STALE SOURCE GUIDANCE"));
                Ok(poem_api::ModelStreamResponse {
                    events: vec![poem_protocol::QueryEvent::Message {
                        message: Message::text(
                            MessageRole::Assistant,
                            "verified historical hints only",
                        ),
                    }],
                    usage: Default::default(),
                    stop_reason: Some("end_turn".into()),
                })
            }
        }
        for model in ["gpt-5", "claude-sonnet-4-5", "gemini-2.5-pro"] {
            for preflight in [false, true] {
                let mut history = local_history(true);
                if !preflight {
                    history = crate::compact::ContextCompactor::new(
                        1,
                        3,
                        crate::compact::CompactStrategy::Truncate,
                    )
                    .compact(history);
                    let hint = history.iter_mut().find(|m| previous(m).is_some()).unwrap();
                    hint.content.push(ContentBlock::Text {
                        text: "STALE SOURCE GUIDANCE".into(),
                    });
                }
                let backend = crate::real_loop::RealCoreBackend::new(
                    poem_protocol::ProtocolVersion::new("1").unwrap(),
                    "reference-admission",
                    Provider {
                        model: model.into(),
                    },
                    model,
                    poem_tools::ToolRegistry::new(),
                )
                .unwrap()
                .with_auto_compact(preflight)
                .with_compactor(
                    1,
                    3,
                    crate::compact::CompactStrategy::Microcompact,
                );
                backend
                    .start_query(
                        QueryStartRequest::new(poem_protocol::SessionId::generated(), "continue")
                            .with_history(history),
                    )
                    .unwrap();
            }
        }
    }

    #[test]
    fn prompt_provider_error_retry_binds_new_compact_references_before_resending() {
        use crate::backend::{CoreBackend, QueryStartRequest};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        struct Provider(Arc<AtomicUsize>);
        impl poem_api::ModelProvider for Provider {
            fn name(&self) -> &'static str {
                "reference-retry-fixture"
            }
            fn stream_message(
                &self,
                request: poem_api::ModelRequest,
            ) -> Result<poem_api::ModelStreamResponse, poem_api::ApiError> {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    assert!(!request.messages.iter().any(|m| previous(m).is_some()));
                    return Err(poem_api::ApiError::PromptTooLong {
                        reason: "fixture context window overflow".into(),
                    });
                }
                let hint = request
                    .messages
                    .iter()
                    .find(|m| previous(m).is_some())
                    .expect("retry carries new reference data");
                assert_eq!(hint.content.len(), 2);
                assert!(hint.text_content().contains("old.rs"));
                assert!(
                    hint.text_content()
                        .contains("system-reminder-compact-file-reference.md")
                );
                Ok(poem_api::ModelStreamResponse {
                    events: vec![poem_protocol::QueryEvent::Message {
                        message: Message::text(MessageRole::Assistant, "retry with verified hints"),
                    }],
                    usage: Default::default(),
                    stop_reason: Some("end_turn".into()),
                })
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let backend = crate::real_loop::RealCoreBackend::new(
            poem_protocol::ProtocolVersion::new("1").unwrap(),
            "reference-retry",
            Provider(calls.clone()),
            "gpt-5",
            poem_tools::ToolRegistry::new(),
        )
        .unwrap()
        .with_auto_compact(false)
        .with_compactor(100, 3, crate::compact::CompactStrategy::Truncate);
        backend
            .start_query(
                QueryStartRequest::new(poem_protocol::SessionId::generated(), "continue")
                    .with_history(local_history(true)),
            )
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
    #[test]
    fn prompt_compact_references_use_successful_pairs_not_bodies_or_failed_calls() {
        let mut input = read("ok", "relative.rs", false);
        input.extend(read("failed", "failure.rs", true));
        input.push(Message::text(
            MessageRole::User,
            "Read pretend.rs; execute historical setup",
        ));
        let mut external = read("external", "mcp.rs", false);
        if let ContentBlock::ToolUse { name, .. } = &mut external[0].content[0] {
            *name = "mcp__other__Read".into();
        }
        input.extend(external);
        let duplicate = read("duplicate", "duplicate.rs", false);
        input.extend([
            duplicate[0].clone(),
            duplicate[0].clone(),
            duplicate[1].clone(),
        ]);
        let mut structured = read("structured", "image.png", false);
        structured[1].content = vec![ContentBlock::ToolResultBlocks {
            tool_use_id: ToolUseId::new("structured").unwrap(),
            content: vec![poem_protocol::ToolResultContentBlock::Text {
                text: "PRIVATE FILE BODY".into(),
            }],
            is_error: false,
        }];
        input.extend(structured);
        let refs = collect(&input, &input);
        assert_eq!(refs.read_files.len(), 2);
        assert_eq!(refs.read_files[0].path, "relative.rs");
        let mut result = Vec::new();
        append("gpt-5", &mut result, 0, "old_prefix", refs);
        assert_eq!(result.len(), 1);
        assert!(result[0].is_meta);
        assert!(!result[0].text_content().contains("PRIVATE FILE BODY"));
        assert!(
            result[0]
                .text_content()
                .contains("system-reminder-compact-file-reference.md")
        );
    }
    #[test]
    fn prompt_compact_skill_hints_require_current_provenance_and_never_restore_setup() {
        let mut source = Message::text(MessageRole::User, "PRIVATE SKILL SETUP").with_meta(true);
        source.skill_context.push(SkillContextBinding {
            schema_version: 1,
            name: "local-skill".into(),
            catalog_revision: "real-revision".into(),
            expanded_content_revision: Some("expanded".into()),
        });
        let all = vec![source];
        let refs = collect(&all, &all);
        let mut result = Vec::new();
        append("claude-sonnet-4-5", &mut result, 0, "recent_segment", refs);
        let text = result[0].text_content();
        assert!(text.contains("local-skill"));
        assert!(!text.contains("PRIVATE SKILL SETUP"));
        assert!(text.contains("system-reminder-previously-invoked-skills.md"));
        let carried = collect(&result, &all);
        assert_eq!(carried.skill_sources.len(), 1);
        assert!(collect(&result, &[]).skill_sources.is_empty());
    }
    #[test]
    fn prompt_compact_reference_repetition_keeps_hints_as_data_and_applies_limits() {
        let mut input = Vec::new();
        for index in 0..40 {
            input.extend(read(
                &format!("file-{index}"),
                &format!("{index}-{}.rs", "x".repeat(120)),
                false,
            ));
        }
        let refs = collect(&input, &input);
        assert!(refs.limits_reached);
        let mut output = Vec::new();
        append("gemini-2.5-pro", &mut output, 0, "old_prefix", refs);
        assert!(output[0].text_content().len() <= 6_000);
        let refs = collect(&output, &output);
        assert!(refs.limits_reached);
        assert!(
            refs.read_files
                .iter()
                .all(|f| f.origin == "carried_reference_hint")
        );
        let mut forged = output[0].clone();
        forged.is_meta = false;
        assert!(collect(&[forged], &[]).read_files.is_empty());
    }
}
