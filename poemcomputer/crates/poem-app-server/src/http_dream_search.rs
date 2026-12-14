//! Dream Context search extension; candidates remain canonical authorized rows.
use poem_db::MemoryEntry;
use serde_json::{Value, json};

pub(crate) struct ContextHit {
    pub source: MemoryEntry,
    pub score: f64,
}
pub(crate) trait ContextRecall: Send + Sync {
    fn recall(&self, query: &str, entries: &[MemoryEntry]) -> Vec<ContextHit>;
}
pub(crate) struct ConfiguredContextRecall {
    pub context: poem_cli::CliContext,
    pub top_k: usize,
}
impl ContextRecall for ConfiguredContextRecall {
    fn recall(&self, query: &str, entries: &[MemoryEntry]) -> Vec<ContextHit> {
        if self.top_k == 0
            || !entries.iter().any(|e| {
                e.metadata["memory_type"] == "Context" && e.metadata["status"] == "activated"
            })
        {
            return vec![];
        }
        let vector =
            poem_cli::memos_embedding_runtime::ConfiguredEmbedding::from_context(&self.context)
                .and_then(|embedder| embedder.embed(&[query.into()]));
        match vector {
            Ok(mut batch) if batch.len() == 1 => rank(&batch.remove(0), entries, self.top_k),
            Ok(_) => vec![],
            Err(error) => {
                tracing::debug!(%error,"Dream Context recall embedding unavailable");
                vec![]
            }
        }
    }
}
pub(crate) fn rank(query: &[f64], entries: &[MemoryEntry], top_k: usize) -> Vec<ContextHit> {
    let mut hits = entries
        .iter()
        .filter(|e| {
            e.metadata["memory_type"] == "Context"
                && e.metadata["status"] == "activated"
                && !e.value.is_empty()
        })
        .filter_map(|e| {
            let vector = e.metadata["embedding"]
                .as_array()?
                .iter()
                .map(Value::as_f64)
                .collect::<Option<Vec<_>>>()?;
            let score = poem_memory::memos_reranker::cosine(query, &vector).ok()?;
            if !score.is_finite() {
                return None;
            }
            Some(ContextHit {
                source: e.clone(),
                score,
            })
        })
        .collect::<Vec<_>>();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(top_k);
    hits
}
pub(crate) fn format_hit(hit: &ContextHit) -> Value {
    let id = &hit.source.id;
    let data = &hit.source.metadata;
    let ref_id = if id.is_empty() {
        "[context]".into()
    } else {
        format!("[{}]", id.split('-').next().unwrap())
    };
    let mut metadata = json!({"id":id,"memory":hit.source.value,"memory_type":"Context","source":data["source"].as_str().filter(|s|!s.is_empty()).unwrap_or("dream"),"key":data.get("key").cloned().unwrap_or(json!("")),"relativity":hit.score,"score":hit.score,"embedding":[],"sources":[],"usage":[],"ref_id":ref_id});
    for field in ["created_at", "updated_at", "internal_info"] {
        if let Some(value) = data.get(field).filter(|v| !v.is_null()) {
            metadata[field] = value.clone();
        }
    }
    json!({"id":id,"memory":hit.source.value,"metadata":metadata,"ref_id":ref_id})
}
pub(crate) fn bucket(cube: &str, hits: Vec<ContextHit>, current: &[MemoryEntry]) -> Vec<Value> {
    let current = current
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect::<std::collections::HashMap<_, _>>();
    let memories = hits
        .iter()
        .filter(|hit| {
            current
                .get(hit.source.id.as_str())
                .is_some_and(|now| **now == hit.source)
        })
        .map(format_hit)
        .collect::<Vec<_>>();
    if memories.is_empty() {
        vec![]
    } else {
        vec![json!({"cube_id":cube,"total_nodes":memories.len(),"memories":memories})]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id: &str, kind: &str, status: &str, embedding: Value) -> MemoryEntry {
        let mut row = MemoryEntry::new(
            poem_protocol::SessionId::new("s").unwrap(),
            poem_db::MemoryScope::Project,
            id.into(),
            "context content".into(),
        );
        row.id = id.into();
        row.metadata =
            json!({"memory_type":kind,"status":status,"embedding":embedding,"key":"context key"});
        row
    }
    #[test]
    fn context_recall_filters_invalid_inactive_and_unrelated_records_and_rechecks_snapshots() {
        let valid = entry("abc-def", "Context", "activated", json!([1., 0.]));
        let changed = entry("next", "Context", "activated", json!([0.5, 0.5]));
        let rows = vec![
            valid.clone(),
            changed.clone(),
            entry("inactive", "Context", "archived", json!([1., 0.])),
            entry("ordinary", "LongTermMemory", "activated", json!([1., 0.])),
            entry("bad", "Context", "activated", json!([1.])),
        ];
        let hits = rank(&[1., 0.], &rows, 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].source.id, "abc-def");
        let mut updated = changed;
        updated.value = "updated after recall".into();
        let buckets = bucket("c", hits, &[valid, updated]);
        assert_eq!(buckets[0]["total_nodes"], 1);
        assert_eq!(buckets[0]["memories"][0]["ref_id"], "[abc]");
        assert_eq!(
            buckets[0]["memories"][0]["metadata"]["memory_type"],
            "Context"
        );
    }
}
