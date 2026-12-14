//! MemFeedback scheduler entry and shared judgement contracts.
use crate::memos_service_runtime::{FeedbackRequest, MosFacade, ReaderRequest};
use poem_i18n::{t, t_with_params};
use poem_memory::memos_openai::{Completion, Overrides};
use poem_memory::memos_scheduler::{FeedbackTaskPayload, ScheduleMessageItem};
use serde_json::{Value, json};

const MAX_CANDIDATES: usize = 40;
const MAX_CANDIDATE_CHARS: usize = 1200;

pub(crate) fn parse_json_array(text: &str) -> Result<Vec<Value>, String> {
    let text = text.trim();
    let candidate = if text.starts_with('[') {
        text
    } else {
        let start = text
            .find('[')
            .ok_or_else(|| t("cli.memosFeedback.noJsonArray"))?;
        let end = text
            .rfind(']')
            .filter(|end| *end >= start)
            .ok_or_else(|| t("cli.memosFeedback.incompleteJsonArray"))?;
        &text[start..=end]
    };
    serde_json::from_str::<Value>(candidate)
        .map_err(|error| {
            t_with_params(
                "cli.memosFeedbackRuntime.invalidJson",
                &[("error", &error.to_string())],
            )
        })?
        .as_array()
        .cloned()
        .ok_or_else(|| t("cli.memosFeedbackRuntime.mustBeArray"))
}

fn bool_field(item: &Value, key: &str) -> bool {
    item.get(key)
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

fn text_field<'a>(item: &'a Value, key: &str) -> Option<&'a str> {
    item.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Validate the entire model response before applying any of its writes.
pub(crate) fn validate_judgements(
    judgements: &[Value],
    allowed_ids: &std::collections::BTreeSet<&str>,
) -> Result<(), String> {
    let mut targets = std::collections::BTreeSet::new();
    for judgement in judgements {
        match text_field(judgement, "kind").unwrap_or("") {
            "keyword_replace" => {
                if judgements.len() != 1 {
                    return Err(t("cli.memosFeedbackRuntime.keywordOnlyOperation"));
                }
                if !judgement
                    .get("original")
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.is_empty())
                    || judgement.get("target").and_then(Value::as_str).is_none()
                {
                    return Err(t("cli.memosFeedbackRuntime.keywordRequiresStrings"));
                }
                if text_field(judgement, "doc_scope").is_some_and(|scope| scope != "NONE") {
                    return Err(t("cli.memosFeedbackRuntime.docScopedRequiresGraph"));
                }
                continue;
            }
            "irrelevant" => continue,
            "memory_feedback" => {}
            kind => {
                return Err(t_with_params(
                    "cli.memosFeedbackRuntime.unsupportedKind",
                    &[("kind", &format!("{kind:?}"))],
                ));
            }
        }
        if !bool_field(judgement, "validity") || text_field(judgement, "corrected_info").is_none() {
            continue;
        }
        // Match the upstream field-presence contract. Empty keys/tags are
        // allowed; missing keys/tags make this judgement non-actionable.
        if judgement.get("key").is_none() || judgement.get("tags").is_none() {
            continue;
        }
        match judgement.get("target_memory_id") {
            None | Some(Value::Null) => {}
            Some(Value::String(id)) if allowed_ids.contains(id.as_str()) => {
                if !targets.insert(id) {
                    return Err(t("cli.memosFeedbackRuntime.sameTarget"));
                }
            }
            _ => return Err(t("cli.memosFeedbackRuntime.outsideCandidates")),
        }
    }
    Ok(())
}

pub(crate) fn judgement_prompt(
    history: &[Value],
    feedback: &str,
    feedback_time: Option<&str>,
    candidates: &[Value],
) -> String {
    let recent_history = history
        .iter()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|message| {
            let role = message
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let content = message.get("content").and_then(Value::as_str).unwrap_or("");
            format!("{role}: {content}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        r#"You are the semantic feedback judgement component of a memory system.
Analyze the user's feedback and recent dialogue. Do not infer facts unsupported by the user.
Classify the request as exactly one of: "memory_feedback", "keyword_replace", "irrelevant".
For memory_feedback, return concise factual corrected_info, a short English key, tags, and
the id of the one existing memory that this feedback corrects, or null when it adds a new fact.
Only select a target id from the supplied candidate list. If no candidate is corrected, use null.
For keyword_replace, return the exact literal original and target strings explicitly requested
by the user, and doc_scope="NONE" unless the user names a document scope. Never invent a
replacement or a document scope. The target may be empty when the user requests deletion.
Return ONLY a JSON array. Each item must have fields:
{{"kind":"memory_feedback|keyword_replace|irrelevant","validity":"true|false",
"user_attitude":"dissatisfied|satisfied|irrelevant","corrected_info":"...",
"key":"2-5 English words","tags":["..."],"target_memory_id":null,
"original":"literal old text","target":"literal new text","doc_scope":"NONE"}}
An irrelevant or unsupported statement must have validity false and empty corrected_info.

Dialogue history:
{recent_history}
Feedback time: {}
User feedback:
{feedback}
Authorized candidate memories (JSON):
{}
Output:"#,
        feedback_time.unwrap_or(""),
        serde_json::to_string(candidates).unwrap_or_else(|_| "[]".into()),
    )
}

/// Production feedback uses the Cube's configured graph and model bindings.
/// It must not silently substitute workspace SQLite records for graph data.
pub fn process_feedback_task(
    context: &crate::CliContext,
    message: &ScheduleMessageItem,
) -> Result<Value, String> {
    crate::memos_feedback_graph_runtime::process_task(context, message)
}

/// Explicit legacy SQLite-record processing. The scheduler uses the graph
/// entry above; this path is retained only for callers that select local rows.
pub fn process_local_feedback_task(
    context: &crate::CliContext,
    message: &ScheduleMessageItem,
) -> Result<Value, String> {
    if !context.allow_write {
        return Err(t("cli.memosFeedbackRuntime.requiresWrite"));
    }
    let payload = FeedbackTaskPayload::from_content(&message.content)?;
    let feedback = payload.feedback_content.as_deref().unwrap_or("").trim();
    if feedback.is_empty() {
        return Ok(json!({"task_id":message.item_id,"record":{"add":[],"update":[]}}));
    }
    let session_text = payload
        .session_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&message.session_id);
    let session = poem_protocol::SessionId::new(session_text).map_err(|error| error.to_string())?;
    let facade = MosFacade::new(context.clone(), session);
    let cube = facade
        .configured_cube_config(&message.mem_cube_id, true)
        .map_err(|error| error.to_string())?;
    if cube.text_mem.backend != "mem_feedback" {
        return Err(t_with_params(
            "cli.memosFeedbackRuntime.requiresBackend",
            &[
                ("cube", &message.mem_cube_id),
                ("backend", &cube.text_mem.backend),
            ],
        ));
    }
    let llm_config = cube
        .text_mem
        .extractor_llm
        .clone()
        .ok_or_else(|| t("cli.memosFeedback.missingExtractorLlm"))?;
    let model = crate::memos_llm_factory::ModelLlm::from_context(context, llm_config)?;

    let mut existing = facade
        .reader(ReaderRequest { key: None })
        .map_err(|error| error.to_string())?
        .entries;
    let keyword_candidates = existing.clone();
    // Corrected memories remain eligible for later feedback. Upstream skips
    // fast-mode records, rather than excluding every previous correction.
    existing.retain(|entry| {
        !entry.metadata["tags"]
            .as_array()
            .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some("mode:fast")))
    });
    existing.sort_by_key(|entry| std::cmp::Reverse(entry.updated_at));
    let candidate_ids = &payload.retrieved_memory_ids;
    let selected = if candidate_ids.is_empty() {
        existing
            .into_iter()
            .take(MAX_CANDIDATES)
            .collect::<Vec<_>>()
    } else {
        existing
            .into_iter()
            .filter(|entry| candidate_ids.contains(&entry.id))
            .take(MAX_CANDIDATES)
            .collect::<Vec<_>>()
    };
    let candidate_values = selected
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "key": entry.key,
                "memory": entry.value.chars().take(MAX_CANDIDATE_CHARS).collect::<String>(),
            })
        })
        .collect::<Vec<_>>();
    let prompt = judgement_prompt(
        &payload.history,
        feedback,
        payload.feedback_time.as_deref(),
        &candidate_values,
    );
    let completion = model.generate_for_operation(
        "memory_feedback",
        &json!([{"role":"user","content":prompt}]),
        &Overrides::default(),
    )?;
    let Completion::Text(response) = completion else {
        return Err(t("cli.memosFeedbackRuntime.toolCallsNotText"));
    };
    let judgements = parse_json_array(&response)?;
    let allowed_ids = selected
        .iter()
        .map(|entry| entry.id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    validate_judgements(&judgements, &allowed_ids)?;
    if judgements.first().and_then(|item| text_field(item, "kind")) == Some("keyword_replace") {
        return apply_keyword_replacement(
            &facade,
            message,
            &payload,
            &judgements[0],
            keyword_candidates,
        );
    }
    let mut added = Vec::new();
    let mut updated = Vec::new();
    for (index, judgement) in judgements.iter().enumerate() {
        match text_field(judgement, "kind").unwrap_or("") {
            "irrelevant" => continue,
            "memory_feedback" => {}
            kind => {
                return Err(t_with_params(
                    "cli.memosFeedbackRuntime.unsupportedKind",
                    &[("kind", &format!("{kind:?}"))],
                ));
            }
        }
        if !bool_field(judgement, "validity") {
            continue;
        }
        let Some(corrected_info) = text_field(judgement, "corrected_info") else {
            continue;
        };
        if judgement.get("key").is_none() || judgement.get("tags").is_none() {
            continue;
        }
        let key = text_field(judgement, "key")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("feedback-{}-{index}", message.item_id));
        let task_id = format!(
            "{}:{index}",
            payload.task_id.as_deref().unwrap_or(&message.item_id)
        );
        let target_id = judgement.get("target_memory_id").and_then(Value::as_str);
        let tags = judgement.get("tags").cloned().unwrap_or_else(|| json!([]));
        let request = FeedbackRequest {
            key,
            value: corrected_info.to_owned(),
            source: "mem_feedback".into(),
            task_id: Some(task_id),
            session_id: payload.session_id.clone(),
            history: payload.history.clone(),
            retrieved_memory_ids: payload.retrieved_memory_ids.clone(),
            feedback_time: payload.feedback_time.clone(),
        };
        if let Some(target_id) = target_id {
            if !allowed_ids.contains(target_id) {
                return Err(t("cli.memosFeedbackRuntime.outsideCandidates"));
            }
            let target = selected
                .iter()
                .find(|entry| entry.id == target_id)
                .ok_or_else(|| t("cli.memosFeedback.targetDisappeared"))?
                .clone();
            let entry = facade
                .update_feedback_memory(target, request, tags)
                .map_err(|error| error.to_string())?;
            updated.push(entry);
        } else {
            let entry = facade
                .feedback_with_tags(request, Some(tags))
                .map_err(|error| error.to_string())?;
            added.push(entry);
        }
    }
    Ok(json!({"task_id":message.item_id,"record":{"add":added,"update":updated}}))
}

/// Literal replacement over the local consumer's authorized records. This is
/// deliberately distinct from the graph-store implementation: document scopes
/// cannot be interpreted without source retrieval and filename reranking.
fn apply_keyword_replacement(
    facade: &MosFacade,
    message: &ScheduleMessageItem,
    payload: &FeedbackTaskPayload,
    judgement: &Value,
    candidates: Vec<crate::memos_service_runtime::MemoryEntry>,
) -> Result<Value, String> {
    if !bool_field(judgement, "validity") {
        return Ok(json!({"task_id":message.item_id,"record":{"add":[],"update":[]}}));
    }
    let original = judgement
        .get("original")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| t("cli.memosFeedback.missingOriginal"))?;
    let target = judgement
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| t("cli.memosFeedback.missingTarget"))?;
    if text_field(judgement, "doc_scope").is_some_and(|scope| !scope.eq_ignore_ascii_case("NONE")) {
        return Err(t("cli.memosFeedbackRuntime.keywordDocScopedGraph"));
    }
    // Fail deterministic invalid output before the first mutation. Remaining
    // storage failures retain the existing task-id retry recovery semantics.
    if candidates.iter().any(|entry| {
        entry.value.contains(original) && entry.value.replace(original, target).trim().is_empty()
    }) {
        return Err(t("cli.memosFeedbackRuntime.emptyMemory"));
    }
    let mut updated = Vec::new();
    for entry in candidates {
        if !entry.value.contains(original) || original == target {
            continue;
        }
        let value = entry.value.replace(original, target);
        let mut tags = entry
            .metadata
            .get("feedback_tags")
            .or_else(|| entry.metadata.get("tags"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        tags.retain(|tag| tag.as_str() != Some(original));
        if !target.is_empty() && !tags.iter().any(|tag| tag.as_str() == Some(target)) {
            tags.push(json!(target));
        }
        // Bind retry identity to the original row, not result order: earlier
        // completed replacements disappear from the next literal search.
        let task_id = format!(
            "{}:keyword:{}",
            payload.task_id.as_deref().unwrap_or(&message.item_id),
            entry.id
        );
        let request = FeedbackRequest {
            key: entry.key.clone(),
            value,
            source: "mem_feedback".into(),
            task_id: Some(task_id),
            session_id: payload.session_id.clone(),
            history: payload.history.clone(),
            retrieved_memory_ids: payload.retrieved_memory_ids.clone(),
            feedback_time: payload.feedback_time.clone(),
        };
        let result = facade
            .update_feedback_memory(entry, request, Value::Array(tags))
            .map_err(|error| error.to_string())?;
        updated.push(result);
    }
    Ok(json!({"task_id":message.item_id,"record":{"add":[],"update":updated}}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_preflight_rejects_invalid_late_targets_and_duplicate_updates() {
        let allowed = std::collections::BTreeSet::from(["m1"]);
        let valid = json!({"kind":"memory_feedback","validity":"true",
            "corrected_info":"corrected", "key":"", "tags":[], "target_memory_id":"m1"});
        assert!(validate_judgements(&[valid.clone()], &allowed).is_ok());
        let mut invalid = valid.clone();
        invalid["target_memory_id"] = json!("foreign");
        assert!(validate_judgements(&[valid.clone(), invalid], &allowed).is_err());
        assert!(validate_judgements(&[valid.clone(), valid], &allowed).is_err());
    }

    #[test]
    fn keyword_preflight_preserves_literals_and_rejects_unbound_document_scopes() {
        let allowed = std::collections::BTreeSet::new();
        let valid =
            json!({"kind":"keyword_replace","original":" old ","target":"","doc_scope":"NONE"});
        assert!(validate_judgements(&[valid.clone()], &allowed).is_ok());
        let mut invalid = valid.clone();
        invalid["original"] = json!("");
        assert!(validate_judgements(&[invalid], &allowed).is_err());
        let mut scoped = valid.clone();
        scoped["doc_scope"] = json!("report.pdf");
        assert!(validate_judgements(&[scoped], &allowed).is_err());
        assert!(validate_judgements(&[valid.clone(), valid], &allowed).is_err());
    }

    #[test]
    fn judgement_parser_rejects_non_array_and_accepts_wrapped_json() {
        assert!(parse_json_array("not JSON").is_err());
        assert!(parse_json_array("{}").is_err());
        assert_eq!(
            parse_json_array("answer: [{\"validity\":\"true\"}]")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn judgement_prompt_limits_history_to_recent_four_and_carries_candidates() {
        let history = (0..6)
            .map(|i| json!({"role":"user","content":format!("h{i}")}))
            .collect::<Vec<_>>();
        let prompt = judgement_prompt(&history, "correct this", None, &[json!({"id":"m1"})]);
        assert!(!prompt.contains("h0\n"));
        assert!(prompt.contains("h2\n"));
        assert!(prompt.contains("m1"));
    }
}
