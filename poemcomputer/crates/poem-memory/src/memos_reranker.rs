//! CPU cosine and no-op rerankers adapted from MemOS 2.0.33 (Apache-2.0).
use crate::memos::TextualMemoryItem;
use std::collections::{HashMap, HashSet};

pub enum LocalReranker {
    Noop,
    Cosine(poem_config::memos_reranker_config::CosineOptions),
}
impl LocalReranker {
    pub fn from_config(
        config: &poem_config::memos_reranker_config::RerankerConfigFactory,
    ) -> Result<Self, String> {
        match config.backend.to_lowercase().as_str() {
            "noop" | "none" | "disabled" => Ok(Self::Noop),
            "cosine_local" | "cosine" => Ok(Self::Cosine(config.cosine_options()?)),
            "http_bge" | "bge" | "http_bge_strategy" | "bge_strategy" => {
                Err("HTTP reranker execution is not yet implemented by the local factory".into())
            }
            _ => Err("unknown reranker backend".into()),
        }
    }
    pub fn rerank(
        &self,
        items: &[TextualMemoryItem],
        query: Option<&[f64]>,
        top_k: usize,
    ) -> Result<Vec<(TextualMemoryItem, f64)>, String> {
        match self {
            Self::Noop => Ok(noop(items, top_k)),
            Self::Cosine(options) => rerank(
                items,
                query,
                top_k,
                &options.level_weights,
                &options.level_field,
            ),
        }
    }
}

pub fn noop(items: &[TextualMemoryItem], top_k: usize) -> Vec<(TextualMemoryItem, f64)> {
    items
        .iter()
        .take(top_k)
        .cloned()
        .map(|item| (item, 0.0))
        .collect()
}

/// Rejects dimension mismatch and non-finite vectors rather than silently truncating coordinates.
pub fn cosine(query: &[f64], vector: &[f64]) -> Result<f64, String> {
    if query.len() != vector.len() || query.is_empty() {
        return Err("embedding dimensions must match and be nonzero".into());
    }
    if query.iter().chain(vector).any(|value| !value.is_finite()) {
        return Err("embedding values must be finite".into());
    }
    // Scale before squaring to avoid overflow for finite, large vectors.
    let scale_q = query.iter().fold(0.0_f64, |max, x| max.max(x.abs()));
    let scale_v = vector.iter().fold(0.0_f64, |max, x| max.max(x.abs()));
    if scale_q == 0.0 || scale_v == 0.0 {
        return Ok(0.0);
    }
    let q: Vec<_> = query.iter().map(|x| x / scale_q).collect();
    let v: Vec<_> = vector.iter().map(|x| x / scale_v).collect();
    let dot: f64 = q.iter().zip(&v).map(|(x, y)| x * y).sum();
    Ok((dot
        / (q.iter().map(|x| x * x).sum::<f64>().sqrt()
            * v.iter().map(|x| x * x).sum::<f64>().sqrt()))
    .clamp(-1.0, 1.0))
}

pub fn rerank(
    items: &[TextualMemoryItem],
    query: Option<&[f64]>,
    top_k: usize,
    weights: &HashMap<String, f64>,
    level_field: &str,
) -> Result<Vec<(TextualMemoryItem, f64)>, String> {
    let Some(query) = query.filter(|query| !query.is_empty()) else {
        return Ok(noop(items, top_k));
    };
    let mut ranked = Vec::new();
    for item in items {
        if let Some(value) = item
            .metadata
            .get("embedding")
            .filter(|value| !value.is_null())
        {
            let vector: Vec<f64> =
                serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
            if vector.is_empty() {
                continue;
            }
            let weight = item
                .metadata
                .get(level_field)
                .and_then(|value| value.as_str())
                .and_then(|level| weights.get(level))
                .copied()
                .unwrap_or(1.0);
            if !weight.is_finite() {
                return Err("reranker weights must be finite".into());
            }
            ranked.push((item.clone(), cosine(query, &vector)? * weight));
        }
    }
    if ranked.is_empty() {
        return Ok(items
            .iter()
            .take(top_k)
            .cloned()
            // Python MemoryReranker falls back to each recall-stage relativity
            // score, using 0.5 only when the score is missing or falsey.
            .map(|item| {
                let score = item
                    .metadata
                    .get("relativity")
                    .and_then(serde_json::Value::as_f64)
                    .filter(|score| *score != 0.0)
                    .unwrap_or(0.5);
                (item, score)
            })
            .collect());
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranked.truncate(top_k);
    let chosen: HashSet<_> = ranked.iter().map(|(item, _)| item.id.clone()).collect();
    for item in items.iter().filter(|item| !chosen.contains(&item.id)) {
        if ranked.len() >= top_k {
            break;
        }
        ranked.push((item.clone(), -1.0));
    }
    Ok(ranked)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_local_reranker_factory_executes_configured_weights() {
        use poem_config::memos_reranker_config::RerankerConfigFactory;
        let config=RerankerConfigFactory::parse(&serde_json::json!({"backend":"COSINE","config":{"level_weights":{"fact":0.1,"topic":2.0}}})).unwrap();
        let local = LocalReranker::from_config(&config).unwrap();
        let mut first = TextualMemoryItem::new("first");
        first.metadata["embedding"] = serde_json::json!([1.0, 0.0]);
        first.metadata["background"] = serde_json::json!("fact");
        let mut second = TextualMemoryItem::new("second");
        second.metadata["embedding"] = serde_json::json!([1.0, 1.0]);
        second.metadata["background"] = serde_json::json!("topic");
        let items = [first, second];
        assert_eq!(
            local.rerank(&items, Some(&[1.0, 0.0]), 2).unwrap()[0]
                .0
                .memory,
            "second"
        );
        let noop_config =
            RerankerConfigFactory::parse(&serde_json::json!({"backend":"disabled"})).unwrap();
        assert_eq!(
            LocalReranker::from_config(&noop_config)
                .unwrap()
                .rerank(&items, None, 1)
                .unwrap()[0]
                .0
                .memory,
            "first"
        );
    }
    #[test]
    fn python_cosine_reference_parity() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-cosine.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let query: Vec<f64> = serde_json::from_value(case["query"].clone()).unwrap();
            let vectors: Vec<Vec<f64>> = serde_json::from_value(case["vectors"].clone()).unwrap();
            for (vector, expected) in vectors.iter().zip(case["expected"].as_array().unwrap()) {
                assert!(
                    (cosine(&query, vector).unwrap() - expected.as_f64().unwrap()).abs() < 1e-12
                );
            }
        }
    }
    #[test]
    fn weighted_vectors_rank_and_unembedded_candidates_fill_remaining_slots() {
        let mut a = TextualMemoryItem::new("a");
        a.metadata["embedding"] = serde_json::json!([1., 0.]);
        let mut b = TextualMemoryItem::new("b");
        b.metadata["embedding"] = serde_json::json!([0., 1.]);
        let c = TextualMemoryItem::new("c");
        let result = rerank(
            &[b, a, c],
            Some(&[1., 0.]),
            3,
            &HashMap::new(),
            "background",
        )
        .unwrap();
        assert_eq!(
            result
                .iter()
                .map(|(item, _)| item.memory.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert_eq!(result[2].1, -1.0);
        assert!(cosine(&[1.], &[1., 2.]).is_err());
        assert!(cosine(&[f64::NAN], &[1.]).is_err());
        assert_eq!(cosine(&[0., 0.], &[1., 0.]).unwrap(), 0.0);
        assert!((cosine(&[f64::MAX, f64::MAX], &[1., 1.]).unwrap() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn no_embedding_fallback_preserves_recall_relativity_like_python() {
        let mut high = TextualMemoryItem::new("high");
        high.metadata["relativity"] = serde_json::json!(0.83);
        let mut zero = TextualMemoryItem::new("zero");
        zero.metadata["relativity"] = serde_json::json!(0.0);
        let missing = TextualMemoryItem::new("missing");

        let ranked = rerank(
            &[high, zero, missing],
            Some(&[1.0]),
            3,
            &HashMap::new(),
            "background",
        )
        .unwrap();
        assert_eq!(
            ranked.iter().map(|(_, score)| *score).collect::<Vec<_>>(),
            vec![0.83, 0.5, 0.5]
        );
    }
}
