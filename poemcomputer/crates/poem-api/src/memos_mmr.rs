//! Bucket-aware MemOS SearchHandler MMR, using caller-supplied embedding similarities.
use serde_json::Value;
use std::collections::HashSet;

struct Candidate {
    kind: usize,
    bucket: usize,
    memory: Value,
    score: f64,
}

/// Upstream optional pruning: retain twice each type's final quota per bucket.
pub fn prune_candidates(results: &mut Value, text_top_k: usize, pref_top_k: usize) {
    fn score(memory: &Value) -> f64 {
        let meta = &memory["metadata"];
        let value = meta.get("score").or_else(|| meta.get("relativity"));
        match value {
            Some(Value::String(s)) => s.parse().unwrap_or(0.0),
            Some(Value::Bool(b)) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            Some(v) => v.as_f64().unwrap_or(0.0),
            None => 0.0,
        }
    }
    for (key, quota) in [("text_mem", text_top_k), ("pref_mem", pref_top_k)] {
        if let Some(buckets) = results.get_mut(key).and_then(Value::as_array_mut) {
            for bucket in buckets {
                let Some(memories) = bucket.get("memories").and_then(Value::as_array) else {
                    continue;
                };
                let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
                for memory in memories.iter().filter(|v| v.is_object()) {
                    let kind = memory["metadata"]["memory_type"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(key)
                        .to_owned();
                    let index = groups
                        .iter()
                        .position(|(name, _)| name == &kind)
                        .unwrap_or_else(|| {
                            groups.push((kind, vec![]));
                            groups.len() - 1
                        });
                    groups[index].1.push(memory.clone());
                }
                let mut selected = Vec::new();
                for (_, mut group) in groups {
                    group.sort_by(|a, b| score(b).total_cmp(&score(a)));
                    group.truncate(quota.saturating_mul(2));
                    selected.extend(group);
                }
                selected.sort_by(|a, b| score(b).total_cmp(&score(a)));
                if bucket.get("total_nodes").is_some() {
                    bucket["total_nodes"] = selected.len().into();
                }
                bucket["memories"] = selected.into();
            }
        }
    }
}

/// Normalize once, with scaling to avoid overflow for large finite coordinates.
pub fn normalize_embeddings(vectors: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let dimension = vectors.first().map_or(0, Vec::len);
    if dimension == 0
        || vectors
            .iter()
            .any(|v| v.len() != dimension || v.iter().any(|x| !x.is_finite()))
    {
        return Err("invalid MMR embedding dimensions or coordinates".into());
    }
    Ok(vectors
        .iter()
        .map(|vector| {
            let scale = vector.iter().fold(0.0_f64, |a, x| a.max(x.abs()));
            if scale == 0.0 {
                return vec![0.0; dimension];
            }
            let norm = vector
                .iter()
                .map(|x| (x / scale).powi(2))
                .sum::<f64>()
                .sqrt();
            vector.iter().map(|x| (x / scale) / norm).collect()
        })
        .collect())
}

/// Matrix order: all text buckets followed by all preference buckets.
/// Callers must compute missing embeddings before entering this algorithm.
pub fn deduplicate(
    results: &Value,
    text_top_k: usize,
    pref_top_k: usize,
    matrix: &[Vec<f64>],
) -> Result<Value, String> {
    let count = ["text_mem", "pref_mem"]
        .iter()
        .flat_map(|key| results[*key].as_array().into_iter().flatten())
        .map(|bucket| bucket["memories"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    if count > 1
        && (matrix.len() != count
            || matrix
                .iter()
                .any(|row| row.len() != count || row.iter().any(|v| !v.is_finite())))
    {
        return Err("invalid MMR similarity matrix".into());
    }
    deduplicate_with(results, text_top_k, pref_top_k, |i, j| matrix[i][j])
}

/// Lazy similarity access avoids storing an N-by-N matrix. The callback must
/// return finite values and use the same text-then-preference flatten order.
pub fn deduplicate_with(
    results: &Value,
    text_top_k: usize,
    pref_top_k: usize,
    similarity: impl Fn(usize, usize) -> f64,
) -> Result<Value, String> {
    let mut output = results.clone();
    let mut flat = Vec::new();
    let mut capacities = Vec::new();
    for (kind, key) in ["text_mem", "pref_mem"].iter().enumerate() {
        let buckets = results.get(*key).and_then(Value::as_array);
        capacities.push(vec![0usize; buckets.map_or(0, Vec::len)]);
        if let Some(buckets) = buckets {
            for (bucket, value) in buckets.iter().enumerate() {
                if let Some(memories) = value["memories"].as_array() {
                    for memory in memories {
                        let meta = &memory["metadata"];
                        let value = if kind == 1 {
                            meta.get("score").or_else(|| meta.get("relativity"))
                        } else {
                            meta.get("relativity")
                        };
                        let score = match value {
                            None | Some(Value::Null) => 0.0,
                            Some(Value::String(s)) => s.parse().map_err(|_| "invalid MMR score")?,
                            Some(v) => v.as_f64().ok_or("invalid MMR score")?,
                        };
                        if !score.is_finite() {
                            return Err("nonfinite MMR score".into());
                        }
                        flat.push(Candidate {
                            kind,
                            bucket,
                            memory: memory.clone(),
                            score,
                        });
                    }
                }
            }
        }
    }
    if flat.len() <= 1 {
        return Ok(output);
    }
    let quota = [text_top_k, pref_top_k];
    let mut selected = Vec::<usize>::new();
    let mut selected_flags = vec![false; flat.len()];
    let mut texts = HashSet::new();
    let mut nearest = vec![None; flat.len()];
    let mut max_sim = vec![f64::NEG_INFINITY; flat.len()];
    let update = |new: usize, nearest: &mut Vec<Option<usize>>, max_sim: &mut Vec<f64>| {
        for i in 0..flat.len() {
            let value = similarity(i, new);
            if nearest[i].is_none() || value > max_sim[i] {
                nearest[i] = Some(new);
                max_sim[i] = value;
            }
        }
    };
    let text = |index: usize| flat[index].memory["memory"].as_str().unwrap_or("").trim();
    let acceptable = |index: usize,
                      nearest: &[Option<usize>],
                      max_sim: &[f64],
                      capacities: &[Vec<usize>],
                      texts: &HashSet<String>| {
        let candidate = &flat[index];
        if capacities[candidate.kind][candidate.bucket] >= quota[candidate.kind]
            || texts.contains(text(index))
        {
            return false;
        }
        // Python max preserves the first selected item on equal similarities.
        !nearest[index].is_some_and(|other| {
            max_sim[index] > 0.9
                && crate::memos_text_similarity::combined(text(index), text(other)) >= 0.92
        })
    };
    let mut ordered: Vec<_> = (0..flat.len()).collect();
    ordered.sort_by(|&a, &b| flat[b].score.total_cmp(&flat[a].score));
    let prefill = if capacities[1].is_empty() {
        2.min(text_top_k)
    } else {
        2.min(text_top_k).min(pref_top_k)
    };
    for index in ordered {
        if selected.len() >= prefill {
            break;
        }
        if acceptable(index, &nearest, &max_sim, &capacities, &texts) {
            capacities[flat[index].kind][flat[index].bucket] += 1;
            texts.insert(text(index).to_owned());
            selected.push(index);
            selected_flags[index] = true;
            update(index, &mut nearest, &mut max_sim);
        }
    }
    loop {
        let mut best = None;
        let mut best_score = f64::NEG_INFINITY;
        for index in 0..flat.len() {
            if selected_flags[index] || !acceptable(index, &nearest, &max_sim, &capacities, &texts)
            {
                continue;
            }
            let similarity = if nearest[index].is_none() {
                0.0
            } else {
                max_sim[index]
            };
            let diversity = if similarity > 0.9 {
                similarity * (10.0 * (similarity - 0.9)).exp()
            } else {
                similarity
            };
            let score = 0.8 * flat[index].score - (1.0 - 0.8) * diversity;
            if best.is_none() || score > best_score {
                best = Some(index);
                best_score = score;
            }
        }
        let Some(index) = best else {
            break;
        };
        capacities[flat[index].kind][flat[index].bucket] += 1;
        texts.insert(text(index).to_owned());
        selected.push(index);
        selected_flags[index] = true;
        update(index, &mut nearest, &mut max_sim);
    }
    for (kind, key) in ["text_mem", "pref_mem"].iter().enumerate() {
        if let Some(buckets) = output.get_mut(*key).and_then(Value::as_array_mut) {
            for (bucket, value) in buckets.iter_mut().enumerate() {
                let mut indices = selected
                    .iter()
                    .copied()
                    .filter(|&i| flat[i].kind == kind && flat[i].bucket == bucket)
                    .collect::<Vec<_>>();
                indices.sort_by(|&a, &b| flat[b].score.total_cmp(&flat[a].score));
                value["memories"] = indices
                    .iter()
                    .map(|&i| flat[i].memory.clone())
                    .collect::<Vec<_>>()
                    .into();
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_python_pruning_reference() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-reranker-reference.json"
        ))
        .unwrap();
        for case in fixture["pruning"].as_array().unwrap() {
            let mut output = case["input"].clone();
            prune_candidates(
                &mut output,
                case["text_top_k"].as_u64().unwrap() as usize,
                case["pref_top_k"].as_u64().unwrap() as usize,
            );
            assert_eq!(output, case["expected"]);
        }
    }
    #[test]
    fn upstream_python_mmr_reference() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-reranker-reference.json"
        ))
        .unwrap();
        for case in fixture["mmr"].as_array().unwrap() {
            let matrix: Vec<Vec<f64>> = serde_json::from_value(case["matrix"].clone()).unwrap();
            assert_eq!(
                deduplicate(
                    &case["input"],
                    case["text_top_k"].as_u64().unwrap() as usize,
                    case["pref_top_k"].as_u64().unwrap() as usize,
                    &matrix
                )
                .unwrap(),
                case["expected"]
            );
            let calls = std::cell::Cell::new(0usize);
            let lazy = deduplicate_with(
                &case["input"],
                case["text_top_k"].as_u64().unwrap() as usize,
                case["pref_top_k"].as_u64().unwrap() as usize,
                |i, j| {
                    calls.set(calls.get() + 1);
                    matrix[i][j]
                },
            )
            .unwrap();
            assert_eq!(lazy, case["expected"]);
            let selected = ["text_mem", "pref_mem"]
                .iter()
                .flat_map(|key| lazy[*key].as_array().into_iter().flatten())
                .map(|b| b["memories"].as_array().unwrap().len())
                .sum::<usize>();
            assert!(calls.get() <= matrix.len() * selected);
        }
    }
    #[test]
    fn normalization_rejects_bad_vectors_and_handles_large_coordinates() {
        assert!(normalize_embeddings(&[vec![1.0], vec![1.0, 2.0]]).is_err());
        assert!(normalize_embeddings(&[vec![f64::NAN]]).is_err());
        let result = normalize_embeddings(&[vec![f64::MAX, f64::MAX], vec![0.0, 0.0]]).unwrap();
        assert!((result[0].iter().map(|v| v * v).sum::<f64>() - 1.0).abs() < 1e-12);
        assert_eq!(result[1], vec![0.0, 0.0]);
    }
}
