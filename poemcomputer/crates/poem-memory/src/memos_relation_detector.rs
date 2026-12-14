//! Native RelationAndReasoningDetector helper methods.
//! The legacy no-provider entry point remains a compatibility shim, while
//! `process_node_with_provider` exposes the complete local relation pipeline
//! for callers that have explicitly configured model and embedding services.
use crate::{SideQueryError, SideQueryProvider, memos::TextualMemoryItem};
use serde_json::{Value, json};
#[derive(Debug, Clone, serde::Serialize)]
pub struct Relation {
    pub source_id: String,
    pub target_id: String,
    pub relation_type: String,
}
#[derive(Debug, Default, serde::Serialize)]
pub struct ReasoningResult {
    pub relations: Vec<Relation>,
    pub inferred_nodes: Vec<TextualMemoryItem>,
    pub sequence_links: Vec<Value>,
    pub aggregate_nodes: Vec<TextualMemoryItem>,
}

#[derive(Debug, Clone, Copy)]
pub struct RelationProcessingOptions {
    pub top_k: usize,
    pub aggregate_min_group: usize,
    pub infer_facts: bool,
    pub aggregate: bool,
    pub sequence: bool,
}

impl Default for RelationProcessingOptions {
    fn default() -> Self {
        Self {
            top_k: 8,
            aggregate_min_group: 3,
            infer_facts: true,
            aggregate: true,
            sequence: true,
        }
    }
}
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
fn prompt(name: &str) -> String {
    let prompts: Value =
        serde_json::from_str(include_str!("../third_party/memos/relation-prompts.json"))
            .expect("bundled relation prompts");
    prompts[name]
        .as_str()
        .expect("bundled prompt constant")
        .into()
}
fn render(template: &str, fields: &[(&str, &str)]) -> String {
    static TOKENS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    TOKENS
        .get_or_init(|| {
            regex::Regex::new(r"\{(node1|node2|source|target|relation_type|joined)\}").unwrap()
        })
        .replace_all(template, |capture: &regex::Captures<'_>| {
            fields
                .iter()
                .find(|(key, _)| *key == &capture[1])
                .map(|(_, value)| (*value).to_string())
                .unwrap_or_else(|| capture[0].into())
        })
        .into_owned()
}
pub fn parse_relation(text: &str) -> String {
    let relation = text.trim().to_uppercase();
    if matches!(
        relation.as_str(),
        "CAUSE" | "CONDITION" | "RELATE" | "CONFLICT" | "NONE"
    ) {
        relation
    } else {
        "NONE".into()
    }
}
pub fn process_node(
    _node: &TextualMemoryItem,
    _exclude_ids: &[String],
    _top_k: usize,
) -> ReasoningResult {
    // Preserve the upstream no-provider behavior: no model calls are possible
    // from this signature, so callers must opt into the provider-backed API.
    ReasoningResult::default()
}

/// Run the optional upstream relation/reasoning stages as one deterministic
/// local pipeline. The legacy `process_node` entry point intentionally remains
/// a no-model compatibility shim; callers with a configured provider should
/// use this function so model work and persistence inputs are explicit.
pub fn process_node_with_provider(
    node: &TextualMemoryItem,
    nearest: &[TextualMemoryItem],
    exclude_ids: &[String],
    options: RelationProcessingOptions,
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<ReasoningResult, SideQueryError> {
    if node.id.trim().is_empty() || node.memory.trim().is_empty() {
        return Err(invalid("relation source node is empty"));
    }
    if !node.metadata.is_object() {
        return Err(invalid("relation source metadata must be an object"));
    }
    if options.top_k == 0 {
        return Err(invalid("relation top_k must be greater than zero"));
    }
    if options.aggregate && options.aggregate_min_group == 0 {
        return Err(invalid("aggregate minimum group must be greater than zero"));
    }
    let excluded = exclude_ids.iter().collect::<std::collections::HashSet<_>>();
    let mut seen = std::collections::BTreeSet::new();
    let candidates = nearest
        .iter()
        .filter(|candidate| {
            !candidate.id.trim().is_empty()
                && candidate.id != node.id
                && !excluded.contains(&candidate.id)
                && seen.insert(candidate.id.clone())
        })
        .take(options.top_k)
        .cloned()
        .collect::<Vec<_>>();
    if candidates
        .iter()
        .any(|candidate| candidate.memory.trim().is_empty() || !candidate.metadata.is_object())
    {
        return Err(invalid(
            "relation candidate has invalid content or metadata",
        ));
    }
    let relations = pairwise(node, &candidates, model)?;
    let all_nodes = std::iter::once(node.clone())
        .chain(candidates.iter().cloned())
        .collect::<Vec<_>>();
    let inferred_nodes = if options.infer_facts {
        infer(&relations, &all_nodes, model, embed)?
    } else {
        Vec::new()
    };
    let sequence_links = if options.sequence {
        sequence_links(node, &candidates)?
    } else {
        Vec::new()
    };
    let aggregate_nodes = if options.aggregate {
        aggregate(node, &candidates, options.aggregate_min_group, model, embed)?
            .into_iter()
            .collect()
    } else {
        Vec::new()
    };
    Ok(ReasoningResult {
        relations,
        inferred_nodes,
        sequence_links,
        aggregate_nodes,
    })
}
pub fn pairwise(
    node: &TextualMemoryItem,
    nearest: &[TextualMemoryItem],
    model: &dyn SideQueryProvider,
) -> Result<Vec<Relation>, SideQueryError> {
    let prompts = nearest
        .iter()
        .map(|candidate| {
            render(
                &prompt("PAIRWISE_RELATION_PROMPT"),
                &[("node1", &node.memory), ("node2", &candidate.memory)],
            )
        })
        .collect::<Vec<_>>();
    let mut answers = Vec::new();
    for batch in prompts.chunks(32) {
        let results = model.query_batch("", batch)?;
        if results.len() != batch.len() {
            return Err(invalid("organizer batch response count mismatch"));
        }
        answers.extend(results);
    }
    let mut output = Vec::new();
    for (candidate, response) in nearest.iter().zip(answers) {
        let relation = parse_relation(&response);
        if relation != "NONE" {
            output.push(Relation {
                source_id: node.id.clone(),
                target_id: candidate.id.clone(),
                relation_type: relation,
            });
        }
    }
    Ok(output)
}
fn checked_embedding(
    text: &str,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Vec<f64>, SideQueryError> {
    let vector = embed(text)?;
    if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
        return Err(invalid("reasoning embedding is empty or nonfinite"));
    }
    Ok(vector)
}
fn reasoning_node(
    source: &TextualMemoryItem,
    text: &str,
    vector: Vec<f64>,
) -> Result<TextualMemoryItem, SideQueryError> {
    if !source.metadata.is_object() {
        return Err(invalid("reasoning source metadata must be an object"));
    }
    let mut node = TextualMemoryItem::new(text);
    // New facts must retain trusted identity without inheriting stale version,
    // fast-mode bindings, embedding descriptors or previous merge instructions.
    for field in [
        "user_id",
        "session_id",
        "mem_cube_id",
        "user_name",
        "project_id",
        "manager_user_id",
        "memory_type",
    ] {
        if let Some(value) = source.metadata.get(field) {
            node.metadata[field] = value.clone();
        }
    }
    let now = chrono::Utc::now().to_rfc3339();
    node.metadata["created_at"] = json!(now);
    node.metadata["updated_at"] = json!(now);
    node.metadata["type"] = "reasoning".into();
    node.metadata["status"] = "activated".into();
    node.metadata["embedding"] = json!(vector);
    node.metadata["usage"] = json!([]);
    node.metadata["version"] = 1.into();
    node.metadata["history"] = json!([]);
    Ok(node)
}
pub fn infer(
    relations: &[Relation],
    nodes: &[TextualMemoryItem],
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    let mut output = Vec::new();
    for relation in relations {
        if !matches!(relation.relation_type.as_str(), "CAUSE" | "CONDITION") {
            continue;
        }
        let Some(source) = nodes.iter().find(|node| node.id == relation.source_id) else {
            continue;
        };
        let Some(target) = nodes.iter().find(|node| node.id == relation.target_id) else {
            continue;
        };
        let text = render(
            &prompt("INFER_FACT_PROMPT"),
            &[
                ("source", &source.memory),
                ("target", &target.memory),
                ("relation_type", &relation.relation_type),
            ],
        );
        let response = model.query("", &text)?.trim().to_string();
        if response.is_empty() || response.eq_ignore_ascii_case("none") {
            continue;
        }
        let vector = checked_embedding(&response, embed)?;
        let mut node = reasoning_node(source, &response, vector)?;
        node.metadata["memory_type"] = "LongTermMemory".into();
        node.metadata["key"] = json!(format!("InferredFact:{}", relation.relation_type));
        node.metadata["tags"] = json!(["inferred"]);
        node.metadata["sources"] = json!([source.id, target.id]);
        node.metadata["background"] = json!(format!("Inferred from {}", relation.relation_type));
        node.metadata["confidence"] = json!(0.9);
        output.push(node);
    }
    Ok(output)
}
pub fn aggregate(
    node: &TextualMemoryItem,
    nearest: &[TextualMemoryItem],
    min_group: usize,
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<Option<TextualMemoryItem>, SideQueryError> {
    if nearest.len() < min_group {
        return Ok(None);
    }
    let joined = std::iter::once(node)
        .chain(nearest)
        .map(|item| format!("- {}", item.memory))
        .collect::<Vec<_>>()
        .join("\n");
    let response = model.query(
        "",
        &render(&prompt("AGGREGATE_PROMPT"), &[("joined", &joined)]),
    )?;
    if response.trim().eq_ignore_ascii_case("none") || response.trim().is_empty() {
        return Ok(None);
    }
    let text = response
        .trim()
        .strip_prefix("```json")
        .or_else(|| response.trim().strip_prefix("```"))
        .unwrap_or(response.trim())
        .trim()
        .trim_end_matches("```")
        .trim();
    let summary: Value =
        serde_json::from_str(text).map_err(|_| invalid("invalid aggregate JSON"))?;
    if summary == json!({}) {
        return Ok(None);
    }
    let value = summary["value"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("aggregate value missing"))?;
    let key = summary["key"]
        .as_str()
        .ok_or_else(|| invalid("aggregate key missing"))?;
    let tags = summary.get("tags").cloned().unwrap_or(json!([]));
    if tags
        .as_array()
        .is_none_or(|tags| tags.iter().any(|tag| !tag.is_string()))
    {
        return Err(invalid("aggregate tags must be strings"));
    }
    let background = summary
        .get("background")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut parent = reasoning_node(node, value, checked_embedding(value, embed)?)?;
    parent.metadata["key"] = json!(key);
    parent.metadata["tags"] = tags;
    parent.metadata["sources"] = json!(nearest.iter().map(|item| &item.id).collect::<Vec<_>>());
    parent.metadata["background"] = json!(background);
    parent.metadata["confidence"] = json!(0.99);
    Ok(Some(parent))
}
pub fn sequence_links(
    node: &TextualMemoryItem,
    nearest: &[TextualMemoryItem],
) -> Result<Vec<Value>, SideQueryError> {
    fn timestamp(
        item: &TextualMemoryItem,
    ) -> Result<chrono::DateTime<chrono::Utc>, SideQueryError> {
        let value = item.metadata["updated_at"]
            .as_str()
            .ok_or_else(|| invalid("sequence update time missing"))?;
        chrono::DateTime::parse_from_rfc3339(value)
            .map(|value| value.with_timezone(&chrono::Utc))
            .or_else(|_| {
                chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
                    .map(|value| value.and_utc())
            })
            .map_err(|_| invalid("invalid sequence update time"))
    }
    let time = timestamp(node)?;
    let mut links = Vec::new();
    for candidate in nearest {
        let other = timestamp(candidate)?;
        if other < time {
            links.push(json!({"from_id":candidate.id,"to_id":node.id}));
        } else if other > time {
            links.push(json!({"from_id":node.id,"to_id":candidate.id}));
        }
    }
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Model(&'static str);
    impl SideQueryProvider for Model {
        fn query(&self, system: &str, text: &str) -> Result<String, SideQueryError> {
            assert!(system.is_empty());
            assert!(!text.contains("{node1}"));
            assert!(!text.contains("{joined}"));
            Ok(self.0.into())
        }
    }
    fn node(text: &str, time: &str) -> TextualMemoryItem {
        let mut node = TextualMemoryItem::new(text);
        node.metadata = json!({"memory_type":"LongTermMemory","user_id":"owner","session_id":"source-session","mem_cube_id":"cube","updated_at":time,"working_binding":"old","version":7});
        node
    }
    #[test]
    fn organizer_batches_relation_queries_without_losing_candidate_mapping() {
        struct Batch(std::sync::atomic::AtomicUsize);
        impl SideQueryProvider for Batch {
            fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
                panic!("must use batched inference")
            }
            fn query_batch(
                &self,
                _: &str,
                users: &[String],
            ) -> Result<Vec<String>, SideQueryError> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(users.iter().map(|_| "RELATE".into()).collect())
            }
        }
        let batch = Batch(Default::default());
        let source = node("source", "2026-01-01");
        let targets = (0..5)
            .map(|i| node(&format!("candidate {i}"), "2026-01-02"))
            .collect::<Vec<_>>();
        let output = pairwise(&source, &targets, &batch).unwrap();
        assert_eq!(batch.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(output.len(), 5);
        for (relation, target) in output.iter().zip(targets) {
            assert_eq!(relation.target_id, target.id);
        }
    }

    #[test]
    fn relation_helpers_call_models_and_preserve_new_fact_identity() {
        assert_eq!(
            render(
                "{node1} {node2}",
                &[("node1", "literal {node2}"), ("node2", "target")]
            ),
            "literal {node2} target"
        );
        let first = node("campaign ended", "2026-10-01T00:00:00Z");
        let second = node("sales dropped", "2026-10-02T00:00:00Z");
        let relations = pairwise(&first, &[second.clone()], &Model(" cause ")).unwrap();
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].relation_type, "CAUSE");
        assert_eq!(parse_relation("CAUSE extra"), "NONE");
        let inferred = infer(
            &relations,
            &[first.clone(), second.clone()],
            &Model("The ended campaign may explain the drop"),
            &|_| Ok(vec![1., 0.]),
        )
        .unwrap();
        assert_eq!(inferred.len(), 1);
        let fact = &inferred[0];
        assert_ne!(fact.id, first.id);
        assert_eq!(fact.metadata["user_id"], "owner");
        assert_eq!(fact.metadata["mem_cube_id"], "cube");
        assert_eq!(fact.metadata["version"], 1);
        assert!(
            fact.metadata
                .get("working_binding")
                .is_some_and(Value::is_null)
        );
        assert_eq!(fact.metadata["sources"], json!([first.id, second.id]));
        assert!(
            infer(
                &relations,
                &[first.clone(), second.clone()],
                &Model("None"),
                &|_| panic!("None must not be embedded")
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            infer(&relations, &[first, second], &Model("fact"), &|_| Ok(vec![
                f64::NAN
            ]))
            .is_err()
        );
    }
    #[test]
    fn aggregate_preserves_json_text_and_sequence_orders_normalized_times() {
        let first = node("json work", "2026-10-02T08:00:00+08:00");
        let older = node("old", "2026-10-01T00:00:00Z");
        let newer = node("new", "2026-10-03T00:00:00");
        let nearest = vec![older.clone(), newer.clone()];
        let links = sequence_links(&first, &nearest).unwrap();
        assert_eq!(
            links,
            json!([{"from_id":older.id,"to_id":first.id},{"from_id":first.id,"to_id":newer.id}])
                .as_array()
                .unwrap()
                .clone()
        );
        let model = Model(
            "```json\n{\"key\":\"json\",\"value\":\"json remains intact\",\"tags\":[\"json\"]}\n```",
        );
        let summary = aggregate(&first, &nearest, 2, &model, &|text| {
            assert_eq!(text, "json remains intact");
            Ok(vec![1.])
        })
        .unwrap()
        .unwrap();
        assert_eq!(summary.memory, "json remains intact");
        assert_eq!(summary.metadata["user_id"], "owner");
        assert_eq!(summary.metadata["sources"], json!([older.id, newer.id]));
        assert!(
            aggregate(
                &first,
                &nearest,
                2,
                &Model("{\"value\":\"bad\"}"),
                &|_| panic!("invalid summary must not be embedded")
            )
            .is_err()
        );
        assert!(process_node(&first, &[], 5).relations.is_empty());
    }

    #[test]
    fn provider_pipeline_filters_candidates_and_returns_persistable_outputs() {
        let source = node("source", "2026-10-02T00:00:00Z");
        let excluded = node("excluded", "2026-10-01T00:00:00Z");
        let candidate = node("candidate", "2026-10-03T00:00:00Z");
        let result = process_node_with_provider(
            &source,
            &[excluded.clone(), candidate.clone(), candidate.clone()],
            std::slice::from_ref(&excluded.id),
            RelationProcessingOptions {
                top_k: 2,
                aggregate: false,
                ..RelationProcessingOptions::default()
            },
            &Model("CAUSE"),
            &|_| Ok(vec![1.0, 0.0]),
        )
        .unwrap();
        assert_eq!(result.relations.len(), 1);
        assert_eq!(result.relations[0].target_id, candidate.id);
        assert_eq!(result.inferred_nodes.len(), 1);
        assert_eq!(result.sequence_links.len(), 1);
        assert!(result.aggregate_nodes.is_empty());
    }
}
