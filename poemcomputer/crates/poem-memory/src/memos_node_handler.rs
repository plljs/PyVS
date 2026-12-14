//! Model-driven NodeHandler resolution plans; persistence is separately fenced.
use crate::{SideQueryError, SideQueryProvider, memos::TextualMemoryItem};
use serde_json::{Value, json};
#[derive(Debug)]
pub enum ResolutionPlan {
    KeepNewer {
        keep_id: String,
        delete_id: String,
    },
    Merge {
        source_ids: [String; 2],
        merged: TextualMemoryItem,
    },
}
fn invalid(message: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: message.into(),
    }
}
fn prompt(name: &str, fields: &[(&str, String)]) -> String {
    let bundle: Value = serde_json::from_str(include_str!(
        "../third_party/memos/node-handler-prompts.json"
    ))
    .expect("bundled node handler prompts");
    let tokens =
        regex::Regex::new(r"\{(statement_1|statement_2|metadata_1|metadata_2|relation)\}").unwrap();
    tokens
        .replace_all(
            bundle[name].as_str().unwrap(),
            |capture: &regex::Captures<'_>| {
                fields
                    .iter()
                    .find(|(key, _)| *key == &capture[1])
                    .map(|(_, value)| value.clone())
                    .unwrap_or_else(|| capture[0].into())
            },
        )
        .into_owned()
}
fn validate_pair(a: &TextualMemoryItem, b: &TextualMemoryItem) -> Result<(), SideQueryError> {
    if a.id == b.id
        || a.id.trim().is_empty()
        || b.id.trim().is_empty()
        || !a.metadata.is_object()
        || !b.metadata.is_object()
    {
        return Err(invalid("invalid node resolution pair"));
    }
    for field in ["user_id", "mem_cube_id", "project_id", "manager_user_id"] {
        if a.metadata.get(field) != b.metadata.get(field) {
            return Err(invalid("node resolution identity mismatch"));
        }
    }
    Ok(())
}
pub fn detect(
    memory: &TextualMemoryItem,
    candidates: &[TextualMemoryItem],
    top_k: usize,
    model: &dyn SideQueryProvider,
) -> Result<Vec<(String, String)>, SideQueryError> {
    let query: Vec<f64> = serde_json::from_value(memory.metadata["embedding"].clone())
        .map_err(|_| invalid("node query embedding missing"))?;
    let mut nearest = Vec::new();
    for candidate in candidates {
        let vector: Vec<f64> = serde_json::from_value(candidate.metadata["embedding"].clone())
            .map_err(|_| invalid("candidate embedding missing"))?;
        let score =
            crate::memos_reranker::cosine(&query, &vector).map_err(|reason| invalid(&reason))?;
        if score >= 0.8 {
            nearest.push((candidate, score));
        }
    }
    nearest.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.id.cmp(&b.0.id)));
    let mut results = Vec::new();
    for (candidate, _) in nearest.into_iter().take(top_k) {
        if candidate.id == memory.id {
            continue;
        }
        validate_pair(memory, candidate)?;
        let text = prompt(
            "MEMORY_RELATION_DETECTOR_PROMPT",
            &[
                ("statement_1", memory.memory.clone()),
                ("statement_2", candidate.memory.clone()),
            ],
        );
        let relation = model.query("", &text)?.trim().to_string();
        if matches!(relation.as_str(), "contradictory" | "redundant") {
            results.push((candidate.id.clone(), relation));
        }
    }
    Ok(results)
}
fn timestamp(item: &TextualMemoryItem) -> Result<chrono::DateTime<chrono::Utc>, SideQueryError> {
    let text = item.metadata["updated_at"]
        .as_str()
        .ok_or_else(|| invalid("resolution update time missing"))?;
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|time| time.with_timezone(&chrono::Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
                .map(|time| time.and_utc())
        })
        .map_err(|_| invalid("invalid resolution update time"))
}
pub fn resolve(
    a: &TextualMemoryItem,
    b: &TextualMemoryItem,
    relation: &str,
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<ResolutionPlan, SideQueryError> {
    validate_pair(a, b)?;
    if !matches!(relation, "contradictory" | "redundant") {
        return Err(invalid("invalid resolution relation"));
    }
    let metadata = |item: &TextualMemoryItem| {
        let mut selected = serde_json::Map::new();
        for field in ["key", "background", "confidence", "updated_at"] {
            if let Some(value) = item.metadata.get(field) {
                selected.insert(field.into(), value.clone());
            }
        }
        Value::Object(selected).to_string()
    };
    let text = prompt(
        "MEMORY_RELATION_RESOLVER_PROMPT",
        &[
            ("statement_1", a.memory.clone()),
            ("statement_2", b.memory.clone()),
            ("metadata_1", metadata(a)),
            ("metadata_2", metadata(b)),
            ("relation", relation.into()),
        ],
    );
    let response = model.query("", &text)?;
    let answer = regex::Regex::new(r"(?s)<answer>(.*?)</answer>")
        .unwrap()
        .captures(&response)
        .map(|capture| capture[1].trim().to_string())
        .ok_or_else(|| invalid("resolution answer tag missing"))?;
    if answer.is_empty() {
        return Err(invalid("resolution answer is empty"));
    }
    if answer.chars().count() <= 10 && answer.to_lowercase().contains("no") {
        let (keep, delete) = if timestamp(a)? >= timestamp(b)? {
            (a, b)
        } else {
            (b, a)
        };
        return Ok(ResolutionPlan::KeepNewer {
            keep_id: keep.id.clone(),
            delete_id: delete.id.clone(),
        });
    }
    let vector = embed(&answer)?;
    if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
        return Err(invalid("invalid resolved embedding"));
    }
    let mut merged = TextualMemoryItem::new(&answer);
    let mut metadata = a.metadata.as_object().unwrap().clone();
    for (field, value) in &mut metadata {
        if value.is_null() {
            if let Some(other) = b.metadata.get(field) {
                *value = other.clone();
            }
        }
    }
    let mut sources = Vec::new();
    for item in [a, b] {
        match item.metadata.get("sources") {
            None | Some(Value::Null) => {}
            Some(Value::Array(values)) => sources.extend(values.clone()),
            _ => return Err(invalid("resolution sources must be arrays")),
        }
    }
    let now = chrono::Utc::now().to_rfc3339();
    metadata.insert("sources".into(), json!(sources));
    metadata.insert("embedding".into(), json!(vector));
    for field in ["created_at", "updated_at", "update_at"] {
        metadata.insert(field.into(), json!(now));
    }
    metadata.insert("version".into(), json!(1));
    metadata.insert("history".into(), json!([]));
    metadata.insert("status".into(), json!("activated"));
    for field in [
        "working_binding",
        "is_fast",
        "embedding_model",
        "embedding_version",
        "embedding_dimension",
        "embedding_normalized",
    ] {
        metadata.remove(field);
    }
    merged.metadata = Value::Object(metadata);
    Ok(ResolutionPlan::Merge {
        source_ids: [a.id.clone(), b.id.clone()],
        merged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Model(&'static str);
    impl SideQueryProvider for Model {
        fn query(&self, system: &str, text: &str) -> Result<String, SideQueryError> {
            assert!(system.is_empty());
            assert!(text.contains("tea"));
            Ok(self.0.into())
        }
    }
    fn node(time: &str) -> TextualMemoryItem {
        let mut item = TextualMemoryItem::new("tea preference");
        item.metadata = json!({"memory_type":"UserMemory","user_id":"owner","mem_cube_id":"cube","session_id":"session","updated_at":time,"embedding":[1.,0.],"sources":[{"content":"tea"}],"version":7,"working_binding":"old","embedding_dimension":2,"key":"Tea","background":null});
        item
    }
    #[test]
    fn detect_filters_self_similarity_and_independent_relations() {
        let first = node("2026-10-01T00:00:00Z");
        let other = node("2026-10-02T00:00:00Z");
        let mut distant = other.clone();
        distant.id = "distant".into();
        distant.metadata["embedding"] = json!([0., 1.]);
        let results = detect(
            &first,
            &[first.clone(), other.clone(), distant],
            5,
            &Model(" redundant "),
        )
        .unwrap();
        assert_eq!(results, vec![(other.id.clone(), "redundant".into())]);
        assert!(
            detect(&first, &[other], 5, &Model("independent"))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn resolution_keeps_newer_or_creates_fenced_identity_plan() {
        let a = node("2026-10-01T00:00:00Z");
        let mut b = node("2026-10-02T08:00:00+08:00");
        b.metadata["background"] = "second background".into();
        match resolve(
            &a,
            &b,
            "contradictory",
            &Model("<answer>No</answer>"),
            &|_| panic!("hard update must not embed"),
        )
        .unwrap()
        {
            ResolutionPlan::KeepNewer { keep_id, delete_id } => {
                assert_eq!(keep_id, b.id);
                assert_eq!(delete_id, a.id);
            }
            _ => panic!("wrong plan"),
        }
        let plan = resolve(
            &a,
            &b,
            "redundant",
            &Model("<answer>The user consistently prefers tea.</answer>"),
            &|_| Ok(vec![1.]),
        )
        .unwrap();
        match plan {
            ResolutionPlan::Merge { source_ids, merged } => {
                assert_eq!(source_ids, [a.id.clone(), b.id.clone()]);
                assert_ne!(merged.id, a.id);
                assert_ne!(merged.id, b.id);
                assert_eq!(merged.metadata["user_id"], "owner");
                assert_eq!(merged.metadata["background"], "second background");
                assert_eq!(merged.metadata["sources"].as_array().unwrap().len(), 2);
                assert_eq!(merged.metadata["version"], 1);
                assert!(merged.metadata.get("working_binding").is_none());
                assert!(merged.metadata.get("embedding_dimension").is_none());
                assert!(
                    chrono::DateTime::parse_from_rfc3339(
                        merged.metadata["updated_at"].as_str().unwrap()
                    )
                    .is_ok()
                );
            }
            _ => panic!("wrong plan"),
        }
        assert!(
            resolve(
                &a,
                &b,
                "redundant",
                &Model("missing answer tags"),
                &|_| panic!("malformed answer must not embed")
            )
            .is_err()
        );
        b.metadata["user_id"] = "foreign".into();
        assert!(
            resolve(&a, &b, "redundant", &Model("unused"), &|_| panic!(
                "foreign pair must not embed"
            ))
            .is_err()
        );
    }
}
