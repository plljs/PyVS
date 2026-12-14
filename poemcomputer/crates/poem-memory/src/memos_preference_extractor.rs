//! MemOS preference model extraction, with upstream Apache-2.0 prompts.
use crate::{SideQueryError, SideQueryProvider};
use serde_json::Value;
#[derive(Clone, Copy)]
pub enum PreferenceKind {
    Explicit,
    Implicit,
}
pub struct PreferenceTaskFailure {
    pub chunk_index: usize,
    pub kind: PreferenceKind,
    pub error: SideQueryError,
}
#[derive(Default)]
pub struct PreferenceBatchResult {
    pub memories: Vec<crate::memos::TextualMemoryItem>,
    pub failures: Vec<PreferenceTaskFailure>,
}
/// Bounded native execution of both extraction kinds for every overlapping chunk.
/// The caller supplies authorized context; this layer never persists or elevates access.
pub fn extract_batch(
    conversations: &[Vec<Value>],
    msg_type: &str,
    info: &serde_json::Map<String, Value>,
    user_context: &serde_json::Map<String, Value>,
    created_at: &str,
    max_workers: usize,
    provider: &dyn SideQueryProvider,
    embed: &(dyn Fn(&str) -> Result<Vec<f64>, SideQueryError> + Sync),
) -> Result<PreferenceBatchResult, SideQueryError> {
    if max_workers == 0 {
        return Err(invalid("preference worker count must be positive"));
    }
    let chunks: Vec<Vec<Value>> = conversations
        .iter()
        .flat_map(|messages| crate::memos_preference_splitter::split_overlap(messages))
        .collect();
    if chunks.is_empty() {
        return Ok(PreferenceBatchResult::default());
    }
    let mut merged = info.clone();
    merged.extend(user_context.clone());
    let tasks: Vec<(usize, PreferenceKind)> = (0..chunks.len())
        .flat_map(|i| [(i, PreferenceKind::Explicit), (i, PreferenceKind::Implicit)])
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..max_workers.min(chunks.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&(chunk_index, kind)) = tasks.get(index) else {
                        break;
                    };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        process_chunk(
                            &chunks[chunk_index],
                            kind,
                            msg_type,
                            &merged,
                            created_at,
                            provider,
                            embed,
                        )
                    }))
                    .unwrap_or_else(|_| Err(invalid("preference worker panicked")));
                    results.lock().expect("preference results lock").push((
                        index,
                        chunk_index,
                        kind,
                        result,
                    ));
                }
            });
        }
    });
    let mut results = results
        .into_inner()
        .map_err(|_| invalid("preference results unavailable"))?;
    results.sort_by_key(|(index, _, _, _)| *index);
    let mut output = PreferenceBatchResult::default();
    for (_, chunk_index, kind, result) in results {
        match result {
            Ok(memories) => output.memories.extend(memories),
            Err(error) => output.failures.push(PreferenceTaskFailure {
                chunk_index,
                kind,
                error,
            }),
        }
    }
    Ok(output)
}
/// Process one preference chunk. Embedding errors abort the chunk before any storage mutation.
pub fn process_chunk(
    messages: &[Value],
    kind: PreferenceKind,
    msg_type: &str,
    info: &serde_json::Map<String, Value>,
    created_at: &str,
    provider: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Vec<crate::memos::TextualMemoryItem>, SideQueryError> {
    let basic = crate::memos_preference_messages::extract_basic_info(messages, created_at)
        .map_err(|_| invalid("invalid preference message or timestamp"))?;
    if basic.original_text.is_empty() {
        return Ok(Vec::new());
    }
    let preferences = extract_preferences(&basic.original_text, kind, provider)?;
    let known_fields: Vec<String> =
        serde_json::from_str(include_str!("../third_party/memos/item-fields.json"))
            .expect("bundled item fields are valid JSON");
    let user_info: serde_json::Map<String, Value> = info
        .iter()
        .filter(|(key, _)| !known_fields.contains(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut memories = Vec::new();
    for preference in preferences {
        let fields = preference
            .as_object()
            .ok_or_else(|| invalid("preference entry must be an object"))?;
        let summary = fields
            .get("context_summary")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("preference context_summary must be a string"))?;
        if !fields.get("preference").is_some_and(Value::is_string) {
            return Err(invalid("preference must be a string"));
        }
        let embedding = embed(summary)?;
        if embedding.is_empty() || embedding.iter().any(|v| !v.is_finite()) {
            return Err(invalid("preference embedding must be nonempty and finite"));
        }
        let mut memory = crate::memos::TextualMemoryItem::new(summary);
        let metadata = memory
            .metadata
            .as_object_mut()
            .expect("new memory metadata is an object");
        metadata.insert("evolve_to".into(), serde_json::json!([]));
        metadata.insert("updated_at".into(), created_at.into());
        metadata.extend(
            serde_json::to_value(&basic)
                .expect("basic info serializes")
                .as_object()
                .unwrap()
                .clone(),
        );
        metadata.extend(fields.clone());
        metadata.insert("embedding".into(), serde_json::json!(embedding));
        metadata.extend(info.clone());
        metadata.insert("info".into(), Value::Object(user_info.clone()));
        metadata.insert("type".into(), msg_type.into());
        metadata.insert(
            "preference_type".into(),
            match kind {
                PreferenceKind::Explicit => "explicit_preference",
                PreferenceKind::Implicit => "implicit_preference",
            }
            .into(),
        );
        let model = crate::memos_item_metadata::PreferenceTextualMemoryMetadata::from_dict_checked(
            &memory.metadata,
        )
        .map_err(|reason| invalid(&reason))?;
        memory = crate::memos::TextualMemoryItem::from_preference_model(
            &memory.id,
            memory.memory,
            model,
        )
        .map_err(|reason| invalid(&reason))?;
        memories.push(memory);
    }
    Ok(memories)
}
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
pub fn parse_preferences(
    response: &str,
    kind: PreferenceKind,
) -> Result<Vec<Value>, SideQueryError> {
    let cleaned = response.trim().replace("```json", "").replace("```", "");
    let mut items: Vec<Value> = serde_json::from_str(cleaned.trim())
        .map_err(|_| invalid("preference response must be a JSON list"))?;
    let field = match kind {
        PreferenceKind::Explicit => "explicit_preference",
        PreferenceKind::Implicit => "implicit_preference",
    };
    for item in &mut items {
        let object = item
            .as_object_mut()
            .ok_or_else(|| invalid("preference entry must be an object"))?;
        let preference = object
            .remove(field)
            .ok_or_else(|| invalid("preference entry missing preference field"))?;
        object.insert("preference".into(), preference);
    }
    Ok(items)
}
pub fn extract_preferences(
    text: &str,
    kind: PreferenceKind,
    provider: &dyn SideQueryProvider,
) -> Result<Vec<Value>, SideQueryError> {
    if text.is_empty() && matches!(kind, PreferenceKind::Implicit) {
        return Ok(Vec::new());
    }
    let prompts: Value =
        serde_json::from_str(include_str!("../third_party/memos/preference-prompts.json"))
            .expect("bundled preference prompts are valid JSON");
    let base = match kind {
        PreferenceKind::Explicit => "NAIVE_EXPLICIT_PREFERENCE_EXTRACT_PROMPT",
        PreferenceKind::Implicit => "NAIVE_IMPLICIT_PREFERENCE_EXTRACT_PROMPT",
    };
    let key = if crate::memos_scene::detect_lang(text) == "zh" {
        format!("{base}_ZH")
    } else {
        base.into()
    };
    let prompt = prompts[&key]
        .as_str()
        .expect("bundled prompt exists")
        .replace("{qa_pair}", text);
    let response = provider.query("", &prompt)?;
    parse_preferences(&response, kind)
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Model;
    struct BatchModel;
    impl SideQueryProvider for BatchModel {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            Ok("[{\"explicit_preference\":\"tea\",\"implicit_preference\":\"tea\",\"context_summary\":\"summary\"}]".into())
        }
    }
    #[test]
    fn memos_preference_batch_runs_both_kinds_and_preserves_failures() {
        let messages = (0..11)
            .map(|_| serde_json::json!({"role":"user","content":"I prefer tea"}))
            .collect();
        let info = serde_json::json!({"user_id":"untrusted"})
            .as_object()
            .unwrap()
            .clone();
        let context = serde_json::json!({"user_id":"authorized"})
            .as_object()
            .unwrap()
            .clone();
        let active = std::sync::atomic::AtomicUsize::new(0);
        let peak = std::sync::atomic::AtomicUsize::new(0);
        let embed = |_: &str| {
            use std::sync::atomic::Ordering::SeqCst;
            let count = active.fetch_add(1, SeqCst) + 1;
            peak.fetch_max(count, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(5));
            active.fetch_sub(1, SeqCst);
            Ok(vec![1.0])
        };
        let result = extract_batch(
            &[messages],
            "conversation",
            &info,
            &context,
            "2026-10-12T12:00:00",
            2,
            &BatchModel,
            &embed,
        )
        .unwrap();
        assert_eq!(result.memories.len(), 4);
        assert!(result.failures.is_empty());
        assert!(
            result
                .memories
                .iter()
                .all(|m| m.metadata["user_id"] == "authorized")
        );
        assert!(peak.load(std::sync::atomic::Ordering::SeqCst) <= 2);
        let bad = vec![vec![serde_json::json!({"content":"missing role"})]];
        let result = extract_batch(
            &bad,
            "conversation",
            &info,
            &context,
            "2026-10-12T12:00:00",
            1,
            &BatchModel,
            &embed,
        )
        .unwrap();
        assert!(result.memories.is_empty());
        assert_eq!(result.failures.len(), 2);
        assert!(
            extract_batch(
                &[],
                "conversation",
                &info,
                &context,
                "2026-10-12T12:00:00",
                0,
                &BatchModel,
                &embed
            )
            .is_err()
        );
    }
    impl SideQueryProvider for Model {
        fn query(&self, system: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(system.is_empty());
            assert!(prompt.contains("我喜欢喝茶"));
            assert!(!prompt.contains("{qa_pair}"));
            Ok("```json\n[{\"explicit_preference\":\"茶\",\"context_summary\":\"用户喜欢茶\",\"extra\":7}]\n```".into())
        }
    }
    #[test]
    fn memos_preference_model_extraction_preserves_fields_and_errors() {
        let result = extract_preferences("我喜欢喝茶", PreferenceKind::Explicit, &Model).unwrap();
        assert_eq!(result[0]["preference"], "茶");
        assert_eq!(result[0]["extra"], 7);
        assert!(result[0].get("explicit_preference").is_none());
        assert!(parse_preferences("[{}]", PreferenceKind::Explicit).is_err());
        assert!(parse_preferences("oops", PreferenceKind::Implicit).is_err());
        assert!(
            parse_preferences("[]", PreferenceKind::Explicit)
                .unwrap()
                .is_empty()
        );
        assert!(
            extract_preferences("", PreferenceKind::Implicit, &Model)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn memos_preference_chunk_assembles_metadata_and_propagates_embedding_failure() {
        let messages = vec![serde_json::json!({"role":"user","content":"我喜欢喝茶"})];
        let info = serde_json::json!({"user_id":"owner","session_id":"session","custom":"value"})
            .as_object()
            .unwrap()
            .clone();
        let result = process_chunk(
            &messages,
            PreferenceKind::Explicit,
            "conversation",
            &info,
            "2026-10-12T12:00:00",
            &Model,
            &|text| {
                assert_eq!(text, "用户喜欢茶");
                Ok(vec![1.0, 0.5])
            },
        )
        .unwrap();
        assert_eq!(result[0].memory, "用户喜欢茶");
        assert_eq!(
            result[0].metadata["embedding"],
            serde_json::json!([1.0, 0.5])
        );
        assert_eq!(result[0].metadata["user_id"], "owner");
        assert_eq!(
            result[0].metadata["info"],
            serde_json::json!({"custom":"value"})
        );
        assert_eq!(result[0].metadata["preference_type"], "explicit_preference");
        assert_eq!(
            result[0].metadata_model,
            crate::memos::ItemMetadataModel::Preference
        );
        assert!(
            result[0].to_dict_checked().unwrap()["metadata"]
                .get("memory_type")
                .is_none()
        );
        assert!(result[0].metadata["score"].is_null());
        assert!(result[0].metadata.get("memory_type").is_none());
        let mut invalid_info = info.clone();
        invalid_info.insert("score".into(), serde_json::json!({}));
        assert!(
            process_chunk(
                &messages,
                PreferenceKind::Explicit,
                "conversation",
                &invalid_info,
                "2026-10-12T12:00:00",
                &Model,
                &|_| Ok(vec![1.0])
            )
            .is_err()
        );
        assert!(
            process_chunk(
                &messages,
                PreferenceKind::Explicit,
                "conversation",
                &info,
                "2026-10-12T12:00:00",
                &Model,
                &|_| Err(invalid("embedding unavailable"))
            )
            .is_err()
        );
        assert!(
            process_chunk(
                &messages,
                PreferenceKind::Explicit,
                "conversation",
                &info,
                "2026-10-12T12:00:00",
                &Model,
                &|_| Ok(vec![f64::NAN])
            )
            .is_err()
        );
    }
}
