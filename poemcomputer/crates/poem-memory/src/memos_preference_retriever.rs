//! Native preference retrieval; vector adapters must enforce their storage ACL.
use crate::{SideQueryError, memos::TextualMemoryItem};
use serde_json::{Map, Value};
pub struct PreferenceHit {
    pub id: String,
    pub memory: String,
    pub score: f64,
    pub payload: Map<String, Value>,
    pub vector: Option<Vec<f64>>,
}
pub trait PreferenceSearch: Sync {
    fn search(
        &self,
        embedding: &[f64],
        query: &str,
        kind: &str,
        limit: usize,
        filter: &Value,
    ) -> Result<Vec<PreferenceHit>, SideQueryError>;
}
pub type PreferenceRerank<'a> =
    dyn Fn(&str, &[TextualMemoryItem], usize) -> Result<Vec<(String, f64)>, SideQueryError> + 'a;
fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
pub fn retrieve(
    query: &str,
    top_k: usize,
    info: Option<&Map<String, Value>>,
    search_filter: Option<&Value>,
    threshold: f64,
    vector_db: &dyn PreferenceSearch,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
    rerank: Option<&PreferenceRerank<'_>>,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    if !threshold.is_finite() {
        return Err(invalid("preference threshold must be finite"));
    }
    if top_k == 0 {
        return Ok(Vec::new());
    }
    let limit = top_k
        .checked_mul(2)
        .ok_or_else(|| invalid("preference limit overflow"))?;
    let mut info = info.cloned().unwrap_or_default();
    info.remove("chat_history");
    // Consumption session is not a preference filter in the upstream retriever.
    // The persistent adapter independently enforces user/Cube visibility.
    info.remove("session_id");
    let filter = serde_json::json!({"and":[info,search_filter]});
    let embedding = embed(query)?;
    if embedding.is_empty() || embedding.iter().any(|v| !v.is_finite()) {
        return Err(invalid("invalid preference query embedding"));
    }
    let (explicit, implicit) = std::thread::scope(|scope| {
        let explicit = scope
            .spawn(|| vector_db.search(&embedding, query, "explicit_preference", limit, &filter));
        let implicit = scope
            .spawn(|| vector_db.search(&embedding, query, "implicit_preference", limit, &filter));
        (explicit.join(), implicit.join())
    });
    let mut output = Vec::new();
    for hits in [explicit, implicit] {
        let mut hits = hits.map_err(|_| invalid("preference search worker panicked"))??;
        if hits.iter().any(|h| !h.score.is_finite()) {
            return Err(invalid("invalid preference search score"));
        }
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut items = Vec::new();
        for hit in hits {
            if !hit
                .payload
                .get("preference")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
            {
                continue;
            }
            crate::memos::validate_item_id(&hit.id)
                .map_err(|_| invalid("invalid preference memory id"))?;
            let mut item = TextualMemoryItem::new(hit.memory);
            item.id = hit.id;
            let metadata = item.metadata.as_object_mut().unwrap();
            metadata.extend(hit.payload);
            if !metadata.contains_key("embedding") {
                if let Some(vector) = hit.vector {
                    if vector.iter().any(|v| !v.is_finite()) {
                        return Err(invalid("invalid preference result embedding"));
                    }
                    metadata.insert("embedding".into(), serde_json::json!(vector));
                }
            }
            metadata.insert("score".into(), serde_json::json!(hit.score));
            let model =
                crate::memos_item_metadata::PreferenceTextualMemoryMetadata::from_dict_checked(
                    &item.metadata,
                )
                .map_err(|reason| invalid(&reason))?;
            item = TextualMemoryItem::from_preference_model(&item.id, item.memory, model)
                .map_err(|reason| invalid(&reason))?;
            items.push(item);
        }
        if let Some(rerank) = rerank {
            let ranks = rerank(query, &items, top_k)?;
            let mut seen = std::collections::HashSet::new();
            for (id, score) in ranks.into_iter().take(top_k) {
                if !score.is_finite() {
                    return Err(invalid("invalid preference reranker score"));
                }
                if !seen.insert(id.clone()) {
                    return Err(invalid("duplicate preference reranker id"));
                }
                let mut item = items
                    .iter()
                    .find(|item| item.id == id)
                    .cloned()
                    .ok_or_else(|| invalid("unknown preference reranker id"))?;
                item.metadata["score"] = serde_json::json!(score);
                if score >= threshold {
                    output.push(item);
                }
            }
        } else {
            output.extend(
                items
                    .into_iter()
                    .take(top_k)
                    .filter(|item| item.metadata["score"].as_f64().unwrap() >= threshold),
            );
        }
    }
    Ok(output)
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Search;
    impl PreferenceSearch for Search {
        fn search(
            &self,
            embedding: &[f64],
            _: &str,
            kind: &str,
            limit: usize,
            filter: &Value,
        ) -> Result<Vec<PreferenceHit>, SideQueryError> {
            assert_eq!(embedding, &[1.0]);
            assert_eq!(limit, 2);
            assert!(filter["and"][0].get("session_id").is_none());
            assert!(filter["and"][0].get("chat_history").is_none());
            Ok(vec![PreferenceHit {
                id: uuid::Uuid::new_v4().to_string(),
                memory: kind.into(),
                score: 0.8,
                payload: serde_json::json!({"preference":"tea"})
                    .as_object()
                    .unwrap()
                    .clone(),
                vector: Some(vec![1.0]),
            }])
        }
    }
    #[test]
    fn memos_preference_retrieval_scopes_results_and_supports_no_reranker() {
        let info = serde_json::json!({"session_id":"session","chat_history":"omit"})
            .as_object()
            .unwrap()
            .clone();
        let embed = |_: &str| Ok(vec![1.0]);
        let items = retrieve("tea", 1, Some(&info), None, 0.5, &Search, &embed, None).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].memory, "explicit_preference");
        assert_eq!(items[0].metadata["embedding"], serde_json::json!([1.0]));
        assert_eq!(items[0].metadata["preference_type"], "explicit_preference");
        assert_eq!(
            items[0].metadata_model,
            crate::memos::ItemMetadataModel::Preference
        );
        assert!(
            items[0].to_dict_checked().unwrap()["metadata"]
                .get("memory_type")
                .is_none()
        );
        assert!(items[0].metadata["original_text"].is_null());
        assert!(items[0].metadata.get("memory_type").is_none());
        let rerank =
            |_: &str, items: &[TextualMemoryItem], _: usize| Ok(vec![(items[0].id.clone(), 0.2)]);
        assert!(
            retrieve(
                "tea",
                1,
                Some(&info),
                None,
                0.5,
                &Search,
                &embed,
                Some(&rerank)
            )
            .unwrap()
            .is_empty()
        );
        assert!(retrieve("tea", 1, Some(&info), None, f64::NAN, &Search, &embed, None).is_err());
    }
    struct MalformedSearch;
    impl PreferenceSearch for MalformedSearch {
        fn search(
            &self,
            _: &[f64],
            _: &str,
            _: &str,
            _: usize,
            _: &Value,
        ) -> Result<Vec<PreferenceHit>, SideQueryError> {
            Ok(vec![PreferenceHit {
                id: uuid::Uuid::new_v4().to_string(),
                memory: "tea".into(),
                score: 0.8,
                payload: serde_json::json!({"preference":"tea", "original_text":42})
                    .as_object()
                    .unwrap()
                    .clone(),
                vector: Some(vec![1.0]),
            }])
        }
    }
    #[test]
    fn malformed_stored_preference_fields_cannot_reach_reranking() {
        let rerank = |_: &str,
                      _: &[TextualMemoryItem],
                      _: usize|
         -> Result<Vec<(String, f64)>, SideQueryError> {
            panic!("invalid metadata must fail before reranking")
        };
        assert!(
            retrieve(
                "tea",
                1,
                None,
                None,
                0.5,
                &MalformedSearch,
                &|_| Ok(vec![1.0]),
                Some(&rerank)
            )
            .is_err()
        );
    }
}
