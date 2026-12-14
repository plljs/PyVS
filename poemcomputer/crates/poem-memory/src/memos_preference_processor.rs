//! Native source-filtered fast-memory preference processing.
use crate::{
    SideQueryError, SideQueryProvider,
    memos::TextualMemoryItem,
    memos_preference_extractor::{PreferenceKind, extract_preferences},
    memos_scheduler::UserContext,
};
use serde_json::{Value, json};
/// Upstream _normalize_preference_data: Python truthiness/string coercion and trim.
pub fn normalize_preference_data(data: &Value) -> Option<Value> {
    if !data.is_object() {
        return None;
    }
    let normalize = |value: &Value| {
        if crate::memos_source_filter::truthy(value) {
            crate::memos_text_content::python_text(value, false)
                .trim()
                .to_owned()
        } else {
            String::new()
        }
    };
    let preference = normalize(&data["preference"]);
    let summary = normalize(&data["context_summary"]);
    if preference.is_empty() || summary.is_empty() {
        return None;
    }
    let mut normalized = data.clone();
    normalized["preference"] = json!(preference);
    normalized["context_summary"] = json!(summary);
    Some(normalized)
}
fn prepare_source(
    item: &TextualMemoryItem,
    source_filter: &crate::memos_source_filter::MemorySourceFilter,
) -> Result<(String, Value), SideQueryError> {
    let raw_sources = &item.metadata["sources"];
    let (text, sources) = if crate::memos_source_filter::truthy(raw_sources) {
        let sources = raw_sources
            .as_array()
            .ok_or_else(|| SideQueryError::ParseFailed {
                reason: "preference sources must be a list".into(),
            })?;
        let filtered = source_filter
            .filter_for_preference(sources)
            .map_err(|reason| SideQueryError::ParseFailed { reason })?;
        let text = filtered
            .iter()
            .map(|source| {
                format!(
                    "{}: {}",
                    source["role"].as_str().unwrap_or("user"),
                    source["content"].as_str().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        (text, Value::Array(filtered))
    } else {
        (item.memory.clone(), json!([]))
    };
    Ok((text, sources))
}
fn process_serial(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    enabled: bool,
    selected: PreferenceKind,
    source_filter: &crate::memos_source_filter::MemorySourceFilter,
    provider: &dyn SideQueryProvider,
    embed: Option<&(dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync)>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    if !enabled || items.is_empty() {
        return Ok(Vec::new());
    }
    let invalid = |reason: &str| SideQueryError::ParseFailed {
        reason: reason.into(),
    };
    let mut information = info
        .as_object()
        .cloned()
        .ok_or_else(|| invalid("preference processor info must be object"))?;
    let user = information.remove("user_id").unwrap_or_else(|| json!(""));
    let session = information
        .remove("session_id")
        .unwrap_or_else(|| json!(""));
    let mut output = Vec::new();
    for item in items {
        let (text, sources) = prepare_source(item, source_filter)?;
        if text.trim().is_empty() {
            continue;
        }
        for kind in [selected] {
            for preference in extract_preferences(&text, kind, provider)? {
                let Some(preference) = normalize_preference_data(&preference) else {
                    continue;
                };
                let summary = preference["context_summary"].as_str().unwrap_or("");
                let mut embedding_identity = None;
                let vector = if let Some(embed) = embed {
                    let (vector, identity) = embed(summary)?;
                    if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
                        return Err(invalid(
                            "preference processor embedding must be nonempty and finite",
                        ));
                    }
                    embedding_identity = identity;
                    json!(vector)
                } else {
                    Value::Null
                };
                let mut memory = TextualMemoryItem::new(summary);
                let timestamp = chrono::Local::now()
                    .naive_local()
                    .format("%Y-%m-%dT%H:%M:%S%.6f")
                    .to_string();
                memory.metadata = crate::memos_item_metadata::tree_defaults_at(&timestamp);
                memory.metadata.as_object_mut().expect("tree metadata object").extend(json!({"memory_type":"PreferenceMemory","embedding":vector,"user_id":user,"session_id":session,"status":"activated","tags":[],"type":"chat","info":information,"sources":sources,"usage":[],"background":"","preference_type":match kind{PreferenceKind::Explicit=>"explicit_preference",PreferenceKind::Implicit=>"implicit_preference"},"preference":preference["preference"],"reasoning":preference["reasoning"],"topic":preference["topic"],"manager_user_id":context.and_then(|context|context.manager_user_id.as_ref()),"project_id":context.and_then(|context|context.project_id.as_ref())}).as_object().expect("preference metadata object").clone());
                memory.metadata["reasoning"] = preference
                    .get("reasoning")
                    .cloned()
                    .unwrap_or_else(|| json!(""));
                memory.metadata["topic"] = preference
                    .get("topic")
                    .cloned()
                    .unwrap_or_else(|| json!(""));
                if let Some(identity) = embedding_identity {
                    if !identity.is_object()
                        || identity["model"]
                            .as_str()
                            .is_none_or(|model| model.is_empty())
                        || identity["version"]
                            .as_str()
                            .is_none_or(|version| version.is_empty())
                    {
                        return Err(invalid("preference embedding identity invalid"));
                    }
                    memory.metadata["embedding_identity"] = identity;
                }
                output.push(memory);
            }
        }
    }
    Ok(output)
}
pub fn process_with_embedding(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    enabled: bool,
    provider: &dyn SideQueryProvider,
    embed: &(dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync),
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    process_with_embedding_and_filter(
        items,
        info,
        context,
        enabled,
        &crate::memos_source_filter::MemorySourceFilter::default(),
        provider,
        embed,
    )
}
pub fn process_with_embedding_and_filter(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    enabled: bool,
    source_filter: &crate::memos_source_filter::MemorySourceFilter,
    provider: &dyn SideQueryProvider,
    embed: &(dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync),
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    process_with_optional_embedding_and_filter(
        items,
        info,
        context,
        enabled,
        source_filter,
        provider,
        Some(embed),
    )
}
pub fn process_with_optional_embedding_and_filter(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    enabled: bool,
    source_filter: &crate::memos_source_filter::MemorySourceFilter,
    provider: &dyn SideQueryProvider,
    embed: Option<&(dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync)>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    let result = process_batch(
        items,
        info,
        context,
        enabled,
        source_filter,
        provider,
        embed,
    )?;
    if let Some(failure) = result.failures.into_iter().next() {
        return Err(failure.error);
    }
    Ok(result.memories)
}
/// Per-task outcome retained after all bounded workers have joined.
pub struct PreferenceTaskFailure {
    pub item_index: usize,
    pub kind: PreferenceKind,
    pub error: SideQueryError,
}
#[derive(Default)]
pub struct PreferenceBatchResult {
    pub memories: Vec<TextualMemoryItem>,
    pub failures: Vec<PreferenceTaskFailure>,
}
pub fn process_batch(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    enabled: bool,
    source_filter: &crate::memos_source_filter::MemorySourceFilter,
    provider: &dyn SideQueryProvider,
    embed: Option<&(dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync)>,
) -> Result<PreferenceBatchResult, SideQueryError> {
    process_batch_ordered(
        items,
        info,
        context,
        enabled,
        source_filter,
        provider,
        embed,
        true,
    )
}
fn process_batch_ordered(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    enabled: bool,
    source_filter: &crate::memos_source_filter::MemorySourceFilter,
    provider: &dyn SideQueryProvider,
    embed: Option<&(dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync)>,
    deterministic_order: bool,
) -> Result<PreferenceBatchResult, SideQueryError> {
    if !enabled || items.is_empty() {
        return Ok(PreferenceBatchResult::default());
    }
    if !info.is_object() {
        return Err(SideQueryError::ParseFailed {
            reason: "preference processor info must be object".into(),
        });
    }
    for field in ["user_id", "session_id"] {
        if info
            .get(field)
            .is_some_and(|value| !value.is_null() && !value.is_string())
        {
            return Err(SideQueryError::ParseFailed {
                reason: format!("preference {field} must be a string or null"),
            });
        }
    }
    let mut selected = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let (text, _) = prepare_source(item, source_filter)?;
        if !text.trim().is_empty() {
            selected.push(index);
        }
    }
    if selected.is_empty() {
        return Ok(PreferenceBatchResult::default());
    }
    let tasks = if deterministic_order {
        selected
            .iter()
            .flat_map(|index| {
                [
                    (*index, PreferenceKind::Explicit),
                    (*index, PreferenceKind::Implicit),
                ]
            })
            .collect::<Vec<_>>()
    } else {
        selected
            .iter()
            .map(|index| (*index, PreferenceKind::Explicit))
            .chain(
                selected
                    .iter()
                    .map(|index| (*index, PreferenceKind::Implicit)),
            )
            .collect::<Vec<_>>()
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..selected.len().min(10) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&(item, kind)) = tasks.get(index) else {
                        break;
                    };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        process_serial(
                            &items[item..item + 1],
                            info,
                            context,
                            true,
                            kind,
                            source_filter,
                            provider,
                            embed,
                        )
                    }))
                    .unwrap_or_else(|_| {
                        Err(SideQueryError::RequestFailed {
                            reason: "preference processor worker panicked".into(),
                        })
                    });
                    results
                        .lock()
                        .expect("preference processor results lock")
                        .push((index, result));
                }
            });
        }
    });
    let mut results = results
        .into_inner()
        .map_err(|_| SideQueryError::RequestFailed {
            reason: "preference processor results unavailable".into(),
        })?;
    if deterministic_order {
        results.sort_by_key(|(index, _)| *index);
    }
    let mut output = PreferenceBatchResult::default();
    for (index, result) in results {
        match result {
            Ok(memories) => output.memories.extend(memories),
            Err(error) => {
                let (item_index, kind) = tasks[index];
                output.failures.push(PreferenceTaskFailure {
                    item_index,
                    kind,
                    error,
                });
            }
        }
    }
    Ok(output)
}
/// Native upstream process_preference_fine entry. Environment is supplied explicitly
/// so embedded callers do not mutate shared process environment.
/// Upstream suppresses preparation/task errors; use process_batch for diagnostics.
pub fn process_preference_fine(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    provider: Option<&dyn SideQueryProvider>,
    embed: Option<&(dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + Sync)>,
    environment: &std::collections::BTreeMap<String, String>,
) -> Vec<TextualMemoryItem> {
    let enabled = environment
        .get("ENABLE_PREFERENCE_MEMORY")
        .is_some_and(|value| value.to_lowercase() == "true");
    if !enabled || items.is_empty() {
        return Vec::new();
    }
    let Some(provider) = provider else {
        return Vec::new();
    };
    process_batch_ordered(
        items,
        info,
        context,
        true,
        &crate::memos_source_filter::MemorySourceFilter::default(),
        provider,
        embed,
        false,
    )
    .map(|result| result.memories)
    .unwrap_or_default()
}
pub fn process(
    items: &[TextualMemoryItem],
    info: &Value,
    context: Option<&UserContext>,
    enabled: bool,
    provider: &dyn SideQueryProvider,
    embed: &(dyn Fn(&str) -> Result<Vec<f64>, SideQueryError> + Sync),
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    let adapter = |text: &str| embed(text).map(|vector| (vector, None));
    process_with_embedding(items, info, context, enabled, provider, &adapter)
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Model;
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, user: &str) -> Result<String, SideQueryError> {
            assert!(user.contains("喜欢茶"));
            assert!(!user.contains("assistant invented"));
            let key = if user.contains("implicit_preference") {
                "implicit_preference"
            } else {
                "explicit_preference"
            };
            Ok(json!([{key:"tea","context_summary":"tea preference","reasoning":"user statement","topic":"drink"}]).to_string())
        }
    }
    #[test]
    fn filtered_sources_drive_models_and_metadata_preserves_scope() {
        let mut item = TextualMemoryItem::new("untrusted combined");
        item.metadata = json!({"sources":[{"role":"user","content":"## 用户消息：喜欢茶"},{"role":"assistant","content":"assistant invented"}]});
        let original = item.clone();
        let result = process(
            &[item],
            &json!({"user_id":"alice","session_id":"s1","custom":true}),
            None,
            true,
            &Model,
            &|summary| {
                assert_eq!(summary, "tea preference");
                Ok(vec![1., 0.])
            },
        )
        .unwrap();
        assert_eq!(result.len(), 2);
        assert!(
            result
                .iter()
                .all(|item| item.metadata["memory_type"] == "PreferenceMemory"
                    && item.metadata["user_id"] == "alice"
                    && item.metadata["sources"].as_array().unwrap().len() == 1)
        );
        assert_eq!(original.metadata["sources"].as_array().unwrap().len(), 2);
    }
}
#[cfg(test)]
mod worker_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Model {
        active: AtomicUsize,
        peak: AtomicUsize,
        finished: AtomicUsize,
        calls: AtomicUsize,
    }
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(active, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(2));
            self.active.fetch_sub(1, Ordering::SeqCst);
            self.finished.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                Err(SideQueryError::RequestFailed {
                    reason: "one failed task".into(),
                })
            } else {
                Ok("[]".into())
            }
        }
    }
    #[test]
    fn bounded_workers_join_all_explicit_implicit_tasks_before_failure() {
        let model = Model {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            finished: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
        };
        let items = (0..24)
            .map(|index| TextualMemoryItem::new(format!("source {index}")))
            .collect::<Vec<_>>();
        assert!(
            process(&items, &json!({}), None, false, &model, &|_| panic!())
                .unwrap()
                .is_empty()
        );
        assert_eq!(model.calls.load(Ordering::SeqCst), 0);
        assert!(process(&items, &json!({}), None, true, &model, &|_| panic!()).is_err());
        assert_eq!(model.finished.load(Ordering::SeqCst), 48);
        assert_eq!(model.active.load(Ordering::SeqCst), 0);
        assert!(model.peak.load(Ordering::SeqCst) <= 10);
    }
}
#[cfg(test)]
mod identity_tests {
    use super::*;
    struct Model;
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, user: &str) -> Result<String, SideQueryError> {
            let key = if user.contains("implicit_preference") {
                "implicit_preference"
            } else {
                "explicit_preference"
            };
            Ok(json!([{key:"tea","context_summary":"same summary"}]).to_string())
        }
    }
    #[test]
    fn concurrent_embedding_identity_stays_with_its_actual_vector() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let items = vec![TextualMemoryItem::new("tea")];
        let result = process_with_embedding(&items, &json!({}), None, true, &Model, &|_| {
            let index = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok((
                vec![index as f64],
                Some(json!({"model":format!("actual-{index}"),"version":"v1"})),
            ))
        })
        .unwrap();
        assert_eq!(result.len(), 2);
        for item in result {
            let index = item.metadata["embedding"][0].as_f64().unwrap() as usize;
            assert_eq!(
                item.metadata["embedding_identity"]["model"],
                format!("actual-{index}")
            );
        }
        assert!(
            process_with_embedding(&items, &json!({}), None, true, &Model, &|_| Ok((
                vec![1.],
                Some(json!({"model":"","version":"v1"}))
            )))
            .is_err()
        );
    }
}

#[cfg(test)]
mod custom_filter_tests {
    use super::*;
    use crate::memos_source_filter::{
        MemorySourceFilter, SourceFilterAction, SourceFilterPolicy, SourceFilterRule,
    };
    struct Model(std::sync::atomic::AtomicUsize);
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, user: &str) -> Result<String, SideQueryError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert!(user.contains("assistant: keep tea"));
            assert!(!user.contains("omit coffee"));
            Ok(json!([{"explicit_preference":"tea","implicit_preference":"tea","context_summary":"tea"}]).to_string())
        }
    }
    #[test]
    fn caller_policy_drives_parallel_prompts_and_rejection_never_falls_back() {
        let filter = MemorySourceFilter::new(SourceFilterPolicy {
            allowed_roles: ["assistant".into()].into(),
            blocked_roles: Default::default(),
            blocked_source_types: Default::default(),
            rules: vec![
                SourceFilterRule::compile("wrapper", SourceFilterAction::AfterLast, &["BOUNDARY:"])
                    .unwrap(),
            ],
        });
        let mut item = TextualMemoryItem::new("omit coffee fallback");
        item.metadata = json!({"sources":[{"role":"user","content":"omit coffee"},{"role":"assistant","content":"omit coffee BOUNDARY:keep tea"}]});
        let model = Model(Default::default());
        let result = process_with_embedding_and_filter(
            &[item.clone()],
            &json!({}),
            None,
            true,
            &filter,
            &model,
            &|_| Ok((vec![1.], None)),
        )
        .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(
            result
                .iter()
                .all(|item| item.metadata["sources"][0]["role"] == "assistant"
                    && item.metadata["sources"][0]["content"] == "keep tea")
        );
        item.metadata = json!({"sources":[{"role":"user","content":"omit coffee"}]});
        assert!(
            process_with_embedding_and_filter(
                &[item],
                &json!({}),
                None,
                true,
                &filter,
                &model,
                &|_| panic!("no embedding allowed")
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}

#[cfg(test)]
mod normalization_tests {
    use super::*;
    struct Model;
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            Ok(json!([
{"explicit_preference":"  ","implicit_preference":"  ","context_summary":"unused"},
{"explicit_preference":"tea","implicit_preference":"tea","context_summary":false},
{"explicit_preference":[],"implicit_preference":[],"context_summary":"unused"},
{"explicit_preference":"  tea  ","implicit_preference":"  tea  ","context_summary":"  loves tea  "}
]).to_string())
        }
    }
    #[test]
    fn empty_candidates_never_embed_and_valid_results_keep_lifecycle() {
        let count = std::sync::atomic::AtomicUsize::new(0);
        let result = process_with_embedding(
            &[TextualMemoryItem::new("prefers tea")],
            &json!({"user_id":"owner","session_id":"s","extra":1}),
            None,
            true,
            &Model,
            &|summary| {
                assert_eq!(summary, "loves tea");
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok((vec![1.], None))
            },
        )
        .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
        for item in result {
            assert_eq!(item.memory, "loves tea");
            assert_eq!(item.metadata["preference"], "tea");
            assert_eq!(item.metadata["reasoning"], "");
            assert_eq!(item.metadata["topic"], "");
            assert_eq!(item.metadata["version"], 1);
            for key in ["history", "evolve_to", "file_ids"] {
                assert_eq!(item.metadata[key], json!([]));
            }
            assert!(
                chrono::NaiveDateTime::parse_from_str(
                    item.metadata["created_at"].as_str().unwrap(),
                    "%Y-%m-%dT%H:%M:%S%.f"
                )
                .is_ok()
            );
            assert_eq!(item.metadata["created_at"], item.metadata["updated_at"]);
            assert_eq!(item.metadata["info"], json!({"extra":1}));
            let fixture: Value = serde_json::from_str(include_str!(
                "../tests/fixtures/memos-tree-metadata-defaults.json"
            ))
            .unwrap();
            for key in fixture["defaults"].as_object().unwrap().keys() {
                assert!(item.metadata.get(key).is_some(), "missing {key}");
            }
            for key in [
                "is_fast",
                "working_binding",
                "key",
                "confidence",
                "source",
                "visibility",
                "internal_info",
                "covered_history",
            ] {
                assert!(item.metadata.get(key).unwrap().is_null());
            }
        }
    }
    #[test]
    fn scalar_conversion_and_empty_containers_match_python_normalization() {
        let source = json!({"preference":true,"context_summary":42,"extra":"keep"});
        let normalized = normalize_preference_data(&source).unwrap();
        assert_eq!(normalized["preference"], "True");
        assert_eq!(normalized["context_summary"], "42");
        assert_eq!(normalized["extra"], "keep");
        assert_eq!(source["preference"], true);
        for value in [
            Value::Null,
            json!(false),
            json!(0.0),
            json!([]),
            json!({}),
            json!(" "),
        ] {
            assert!(
                normalize_preference_data(&json!({"preference":value,"context_summary":"summary"}))
                    .is_none()
            );
            assert!(
                normalize_preference_data(&json!({"preference":"tea","context_summary":value}))
                    .is_none()
            );
        }
    }
    #[test]
    fn malformed_source_collection_fails_before_models() {
        struct Never;
        impl SideQueryProvider for Never {
            fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
                panic!("model must not be called")
            }
        }
        let mut item = TextualMemoryItem::new("unfiltered fallback");
        item.metadata = json!({"sources":{"role":"user","content":"tea"}});
        let error = process_with_embedding(&[item], &json!({}), None, true, &Never, &|_| {
            panic!("no embedding")
        })
        .unwrap_err();
        assert!(error.to_string().contains("sources must be a list"));
    }
}

#[cfg(test)]
mod optional_embedding_tests {
    use super::*;
    struct Model;
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            Ok(json!([{"explicit_preference":"tea","implicit_preference":"tea","context_summary":"tea summary","reasoning":null}]).to_string())
        }
    }
    #[test]
    fn absent_embedder_keeps_both_kinds_with_null_vector() {
        let result = process_with_optional_embedding_and_filter(
            &[TextualMemoryItem::new("tea")],
            &json!({"user_id":"owner"}),
            None,
            true,
            &crate::memos_source_filter::MemorySourceFilter::default(),
            &Model,
            None,
        )
        .unwrap();
        assert_eq!(result.len(), 2);
        for item in result {
            assert_eq!(item.memory, "tea summary");
            assert!(item.metadata["embedding"].is_null());
            assert!(item.metadata.get("embedding_identity").is_none());
            assert!(item.metadata["reasoning"].is_null());
            assert_eq!(item.metadata["topic"], "");
            assert_eq!(item.metadata["version"], 1);
        }
    }
}

#[cfg(test)]
mod batch_outcome_tests {
    use super::*;
    struct Model(std::sync::atomic::AtomicUsize);
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if prompt.contains("implicit_preference") {
                Ok(json!([{"implicit_preference":"tea","context_summary":"tea"}]).to_string())
            } else {
                Err(SideQueryError::RequestFailed {
                    reason: "explicit failed".into(),
                })
            }
        }
    }
    #[test]
    fn successful_tasks_and_indexed_failures_survive_batch_collection() {
        let model = Model(Default::default());
        let mut filtered = TextualMemoryItem::new("untrusted fallback");
        filtered.metadata = json!({"sources":[{"role":"tool","content":"excluded"}]});
        let items = vec![
            filtered,
            TextualMemoryItem::new("tea"),
            TextualMemoryItem::new("tea again"),
        ];
        let filter = crate::memos_source_filter::MemorySourceFilter::default();
        let result = process_batch(&items, &json!({}), None, true, &filter, &model, None).unwrap();
        assert_eq!(result.memories.len(), 2);
        assert_eq!(result.failures.len(), 2);
        assert_eq!(result.failures[0].item_index, 1);
        assert_eq!(result.failures[1].item_index, 2);
        assert!(result.failures.iter().all(|failure| matches!(
            failure.kind,
            PreferenceKind::Explicit
        )
            && failure.error.to_string().contains("explicit failed")));
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 4);
        assert!(
            process_with_optional_embedding_and_filter(
                &items,
                &json!({}),
                None,
                true,
                &filter,
                &model,
                None
            )
            .is_err()
        );
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 8);
        let disabled =
            process_batch(&items, &json!({}), None, false, &filter, &model, None).unwrap();
        assert!(disabled.memories.is_empty() && disabled.failures.is_empty());
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 8);
    }
}

#[cfg(test)]
mod batch_preflight_tests {
    use super::*;
    struct Never;
    impl SideQueryProvider for Never {
        fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
            panic!("whole batch must preflight before models")
        }
    }
    #[test]
    fn later_invalid_sources_prevent_all_requests() {
        let first = TextualMemoryItem::new("valid tea");
        let mut last = TextualMemoryItem::new("bad fallback");
        last.metadata = json!({"sources":{"role":"user","content":"bad"}});
        assert!(
            process_batch(
                &[first, last],
                &json!({}),
                None,
                true,
                &crate::memos_source_filter::MemorySourceFilter::default(),
                &Never,
                None
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod upstream_entry_tests {
    use super::*;
    struct Model(std::sync::atomic::AtomicUsize);
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if prompt.contains("implicit_preference") {
                Ok(json!([{"implicit_preference":"tea","context_summary":"tea"}]).to_string())
            } else {
                Err(SideQueryError::RequestFailed {
                    reason: "explicit unavailable".into(),
                })
            }
        }
    }
    #[test]
    fn upstream_gate_and_missing_provider_are_noops() {
        let model = Model(Default::default());
        let items = vec![TextualMemoryItem::new("tea")];
        for flag in [None, Some("false"), Some(" true "), Some("1")] {
            let env = flag
                .map(|value| [("ENABLE_PREFERENCE_MEMORY".into(), value.into())].into())
                .unwrap_or_default();
            assert!(
                process_preference_fine(&items, &json!({}), None, Some(&model), None, &env)
                    .is_empty()
            );
        }
        let env = [("ENABLE_PREFERENCE_MEMORY".into(), "TRUE".into())].into();
        assert!(process_preference_fine(&items, &Value::Null, None, None, None, &env).is_empty());
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
    #[test]
    fn upstream_entry_retains_success_and_suppresses_preflight_failures() {
        let model = Model(Default::default());
        let env = [("ENABLE_PREFERENCE_MEMORY".into(), "true".into())].into();
        let result = process_preference_fine(
            &[TextualMemoryItem::new("tea")],
            &json!({}),
            None,
            Some(&model),
            None,
            &env,
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].metadata["preference_type"], "implicit_preference");
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 2);
        let mut bad = TextualMemoryItem::new("bad");
        bad.metadata = json!({"sources":{"invalid":true}});
        assert!(
            process_preference_fine(&[bad], &json!({}), None, Some(&model), None, &env).is_empty()
        );
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn invalid_owner_fields_fail_before_requests() {
        struct Never;
        impl SideQueryProvider for Never {
            fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
                panic!("invalid owner must fail before API")
            }
        }

        for field in ["user_id", "session_id"] {
            let mut info = json!({});
            info[field] = json!(42);
            assert!(
                process_batch(
                    &[TextualMemoryItem::new("tea")],
                    &info,
                    None,
                    true,
                    &crate::memos_source_filter::MemorySourceFilter::default(),
                    &Never,
                    None
                )
                .is_err()
            );
        }
    }
}
