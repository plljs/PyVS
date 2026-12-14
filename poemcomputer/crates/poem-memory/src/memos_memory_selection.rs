//! Native model reranking/filtering with explicit conservative fallback reports.
use crate::{SideQueryError, SideQueryProvider, memos::TextualMemoryItem};
use serde_json::Value;
use std::collections::HashSet;
pub struct SelectionResult {
    pub memories: Vec<TextualMemoryItem>,
    pub failure: Option<SideQueryError>,
}
pub struct RerankPipelineResult {
    pub memories: Vec<TextualMemoryItem>,
    pub failures: Vec<SideQueryError>,
    pub rerank_succeeded: bool,
}
/// Upstream preprocessing order: TF-IDF, short text, exact uniqueness, model rerank.
pub fn process_and_rerank(
    provider: &dyn SideQueryProvider,
    queries: &[String],
    original: &[TextualMemoryItem],
    new: &[TextualMemoryItem],
    top_k: usize,
    similarity: f64,
    minimum: usize,
) -> RerankPipelineResult {
    let combined = original.iter().chain(new).cloned().collect::<Vec<_>>();
    let mapping = combined
        .iter()
        .map(|item| {
            (
                crate::memos_memory_monitor::mapping_key(&item.memory),
                item.clone(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let texts = combined
        .iter()
        .map(|item| item.memory.clone())
        .collect::<Vec<_>>();
    let filtered = crate::memos_similarity_filter::similar_indices(&texts, similarity);
    let mut failures = Vec::new();
    if let Some(error) = filtered.failure {
        failures.push(invalid(&error));
    }
    let mut seen = HashSet::new();
    let prepared = filtered
        .indices
        .into_iter()
        .filter_map(|index| {
            let text = &texts[index];
            if crate::memos_similarity_filter::meets_minimum_length(text, minimum)
                && seen.insert(text.clone())
            {
                mapping
                    .get(&crate::memos_memory_monitor::mapping_key(text))
                    .cloned()
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let result = rerank(provider, queries, &prepared, top_k);
    let success = result.failure.is_none();
    if let Some(error) = result.failure {
        failures.push(error);
    }
    RerankPipelineResult {
        memories: result.memories,
        failures,
        rerank_succeeded: success,
    }
}
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
fn render(
    name: &str,
    a: (&str, Vec<String>),
    b: (&str, Vec<String>),
) -> Result<String, SideQueryError> {
    let prompts: Value =
        serde_json::from_str(include_str!("../third_party/memos/selection-prompts.json"))
            .expect("bundled selection prompts");
    let template = prompts[name]
        .as_str()
        .expect("selection prompt key")
        .replace("{{", "{")
        .replace("}}", "}");
    let first =
        serde_json::to_string(&a.1).map_err(|_| invalid("selection input serialization failed"))?;
    let second =
        serde_json::to_string(&b.1).map_err(|_| invalid("selection input serialization failed"))?;
    Ok(template
        .split(a.0)
        .map(|part| part.split(b.0).collect::<Vec<_>>().join(&second))
        .collect::<Vec<_>>()
        .join(&first))
}
fn indexed(text: &[String]) -> Vec<String> {
    text.iter()
        .enumerate()
        .map(|(index, text)| format!("[{index}] {text}"))
        .collect()
}
fn response(
    provider: &dyn SideQueryProvider,
    operation: &str,
    prompt: &str,
) -> Result<Value, SideQueryError> {
    let raw = provider.query_for_operation(operation, "", prompt)?;
    let text = raw.trim();
    let text = if let Some(body) = text.strip_prefix("```") {
        body.split_once('\n')
            .and_then(|(_, body)| body.strip_suffix("```"))
            .ok_or_else(|| invalid("invalid selection response fence"))?
            .trim()
    } else {
        text
    };
    serde_json::from_str(text).map_err(|_| invalid("invalid selection JSON response"))
}
fn select(
    value: &Value,
    key: &str,
    memories: &[TextualMemoryItem],
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    let indices = value[key]
        .as_array()
        .ok_or_else(|| invalid("selection indices must be a list"))?;
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    for index in indices {
        let index = index
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .ok_or_else(|| invalid("selection index must be nonnegative integer"))?;
        if index >= memories.len() || !seen.insert(index) {
            return Err(invalid("selection index out of range or duplicated"));
        }
        selected.push(memories[index].clone());
    }
    Ok(selected)
}
pub fn rerank(
    provider: &dyn SideQueryProvider,
    queries: &[String],
    memories: &[TextualMemoryItem],
    top_k: usize,
) -> SelectionResult {
    let result = (|| {
        if top_k == 0 {
            return Err(invalid("rerank top_k must be positive"));
        }
        if memories.is_empty() {
            return Ok(Vec::new());
        }
        let query = queries
            .first()
            .ok_or_else(|| invalid("rerank requires query history"))?;
        let texts = memories
            .iter()
            .map(|item| item.memory.clone())
            .collect::<Vec<_>>();
        let prompt = render(
            "MEMORY_RERANKING_PROMPT",
            ("{queries}", vec![format!("[0] {query}")]),
            ("{current_order}", indexed(&texts)),
        )?;
        let value = response(provider, "memory_extract", &prompt)?;
        if !value["reasoning"].is_string() {
            return Err(invalid("rerank reasoning must be a string"));
        }
        let mut selected = select(&value, "new_order", memories)?;
        if selected.len() != memories.len() {
            return Err(invalid("rerank must order every original memory"));
        }
        selected.truncate(top_k);
        Ok(selected)
    })();
    match result {
        Ok(memories) => SelectionResult {
            memories,
            failure: None,
        },
        Err(error) => SelectionResult {
            memories: memories.iter().take(top_k).cloned().collect(),
            failure: Some(error),
        },
    }
}
pub fn filter_unrelated(
    provider: &dyn SideQueryProvider,
    queries: &[String],
    memories: &[TextualMemoryItem],
) -> SelectionResult {
    if memories.is_empty() || queries.is_empty() {
        return SelectionResult {
            memories: memories.to_vec(),
            failure: None,
        };
    }
    let result = (|| {
        let texts = memories
            .iter()
            .map(|item| item.memory.clone())
            .collect::<Vec<_>>();
        let prompt = render(
            "MEMORY_FILTERING_PROMPT",
            ("{query_history}", indexed(queries)),
            ("{memories}", indexed(&texts)),
        )?;
        let value = response(provider, "memory_select", &prompt)?;
        let selected = select(&value, "relevant_memories", memories)?;
        if !value["reasoning"].is_string()
            || value["filtered_count"].as_u64() != Some((memories.len() - selected.len()) as u64)
        {
            return Err(invalid("inconsistent filter report"));
        }
        Ok(selected)
    })();
    match result {
        Ok(memories) => SelectionResult {
            memories,
            failure: None,
        },
        Err(error) => SelectionResult {
            memories: memories.to_vec(),
            failure: Some(error),
        },
    }
}
pub fn filter_redundant(
    provider: &dyn SideQueryProvider,
    queries: &[String],
    memories: &[TextualMemoryItem],
) -> SelectionResult {
    filter_kept(provider, queries, memories, false)
}
pub fn filter_unrelated_and_redundant(
    provider: &dyn SideQueryProvider,
    queries: &[String],
    memories: &[TextualMemoryItem],
) -> SelectionResult {
    filter_kept(provider, queries, memories, true)
}
fn filter_kept(
    provider: &dyn SideQueryProvider,
    queries: &[String],
    memories: &[TextualMemoryItem],
    combined: bool,
) -> SelectionResult {
    if memories.len() <= 1 || queries.is_empty() {
        return SelectionResult {
            memories: memories.to_vec(),
            failure: None,
        };
    }
    let result = (|| {
        let texts = memories
            .iter()
            .map(|item| item.memory.clone())
            .collect::<Vec<_>>();
        let name = if combined {
            "MEMORY_COMBINED_FILTERING_PROMPT"
        } else {
            "MEMORY_REDUNDANCY_FILTERING_PROMPT"
        };
        let prompt = render(
            name,
            ("{query_history}", indexed(queries)),
            ("{memories}", indexed(&texts)),
        )?;
        let value = response(provider, "memory_extract", &prompt)?;
        let selected = select(&value, "kept_memories", memories)?;
        if !value["reasoning"].is_string() {
            return Err(invalid("filter reasoning must be a string"));
        }
        if let Some(groups) = value.get("redundant_groups") {
            if !groups.is_array() {
                return Err(invalid("redundant groups must be a list"));
            }
        }
        if combined {
            let count = |key: &str| match value.get(key) {
                None => Ok(0),
                Some(value) => value
                    .as_u64()
                    .ok_or_else(|| invalid("removed count must be nonnegative integer")),
            };
            let total = count("unrelated_removed_count")?
                .checked_add(count("redundant_removed_count")?)
                .ok_or_else(|| invalid("removed count overflow"))?;
            if total != (memories.len() - selected.len()) as u64 {
                return Err(invalid("combined filter counts do not match selection"));
            }
        }
        Ok(selected)
    })();
    match result {
        Ok(memories) => SelectionResult {
            memories,
            failure: None,
        },
        Err(error) => SelectionResult {
            memories: memories.to_vec(),
            failure: Some(error),
        },
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Provider(&'static str);
    impl SideQueryProvider for Provider {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(prompt.contains("tea"));
            Ok(self.0.into())
        }
    }
    #[test]
    fn ranking_and_filtering_keep_ids_and_fallback_on_invalid_selection() {
        let memories = vec![
            TextualMemoryItem::new("tea"),
            TextualMemoryItem::new("coffee"),
        ];
        let queries = vec!["tea?".into()];
        let ranked = rerank(
            &Provider(r#"{"new_order":[1,0],"reasoning":"relevance"}"#),
            &queries,
            &memories,
            1,
        );
        assert!(ranked.failure.is_none());
        assert_eq!(ranked.memories[0].id, memories[1].id);
        let bad = rerank(
            &Provider(r#"{"new_order":[1,1],"reasoning":"bad"}"#),
            &queries,
            &memories,
            1,
        );
        assert!(bad.failure.is_some());
        assert_eq!(bad.memories[0].id, memories[0].id);
        let filtered = filter_unrelated(
            &Provider(r#"{"relevant_memories":[0],"filtered_count":1,"reasoning":"tea"}"#),
            &queries,
            &memories,
        );
        assert!(filtered.failure.is_none());
        assert_eq!(filtered.memories.len(), 1);
        let bad = filter_unrelated(
            &Provider(r#"{"relevant_memories":[9],"filtered_count":1,"reasoning":"bad"}"#),
            &queries,
            &memories,
        );
        assert!(bad.failure.is_some());
        assert_eq!(bad.memories.len(), 2);
    }
    #[test]
    fn redundancy_and_combined_filters_preserve_conservative_failures() {
        let memories = vec![
            TextualMemoryItem::new("tea"),
            TextualMemoryItem::new("tea duplicate"),
            TextualMemoryItem::new("coffee"),
        ];
        let queries = vec!["tea?".into()];
        let result = filter_redundant(
            &Provider(r#"{"kept_memories":[0,2],"redundant_groups":[],"reasoning":"duplicate"}"#),
            &queries,
            &memories,
        );
        assert!(result.failure.is_none());
        assert_eq!(result.memories.len(), 2);
        assert_eq!(result.memories[1].id, memories[2].id);
        let result = filter_unrelated_and_redundant(
            &Provider(
                r#"{"kept_memories":[0],"unrelated_removed_count":1,"redundant_removed_count":1,"reasoning":"tea"}"#,
            ),
            &queries,
            &memories,
        );
        assert!(result.failure.is_none());
        let result = filter_unrelated_and_redundant(
            &Provider(
                r#"{"kept_memories":[0],"unrelated_removed_count":0,"redundant_removed_count":1,"reasoning":"wrong count"}"#,
            ),
            &queries,
            &memories,
        );
        assert!(result.failure.is_some());
        assert_eq!(result.memories.len(), 3);
        assert!(
            filter_redundant(&Provider("must not call"), &queries, &memories[..1])
                .failure
                .is_none()
        );
    }
    #[test]
    fn preprocessing_deduplicates_before_model_rerank() {
        let memories = vec![
            TextualMemoryItem::new("tea coffee"),
            TextualMemoryItem::new("TEA COFFEE"),
            TextualMemoryItem::new("tiny"),
        ];
        let result = process_and_rerank(
            &Provider(r#"{"new_order":[0],"reasoning":"tea"}"#),
            &["tea?".into()],
            &memories,
            &[],
            2,
            0.75,
            2,
        );
        assert!(result.failures.is_empty());
        assert!(result.rerank_succeeded);
        assert_eq!(result.memories.len(), 1);
    }
}
