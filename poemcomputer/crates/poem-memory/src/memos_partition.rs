//! GraphStructureReorganizer recursive partitioning with native MiniBatchKMeans.
use crate::memos::TextualMemoryItem;

pub trait ClusterBackend {
    fn labels(&mut self, vectors: &[Vec<f64>], clusters: usize) -> Result<Vec<usize>, String>;
}

/// Upstream's default min=10/max=20, with a fresh seed 42 at each recursive fit.
pub fn partition_default(
    nodes: &[TextualMemoryItem],
) -> Result<Vec<Vec<TextualMemoryItem>>, String> {
    partition(nodes, 10, 20, &mut crate::memos_minibatch::MiniBatchKMeans)
}

pub fn partition(
    nodes: &[TextualMemoryItem],
    min: usize,
    max: usize,
    backend: &mut impl ClusterBackend,
) -> Result<Vec<Vec<TextualMemoryItem>>, String> {
    if min == 0 || max == 0 {
        return Err("cluster sizes must be positive".into());
    }
    // Upstream's small-input fast path intentionally bypasses final filtering.
    if nodes.len() <= max {
        return Ok(vec![nodes.to_vec()]);
    }
    let groups = split(nodes, min, max, backend);
    Ok(groups
        .into_iter()
        .filter(|group| group.len() > min)
        .collect())
}

fn split(
    nodes: &[TextualMemoryItem],
    min: usize,
    max: usize,
    backend: &mut impl ClusterBackend,
) -> Vec<Vec<TextualMemoryItem>> {
    if nodes.len() <= max {
        return vec![nodes.to_vec()];
    }
    let mut embedded = Vec::new();
    let mut missing = Vec::new();
    let mut vectors = Vec::new();
    for node in nodes {
        match node.metadata.get("embedding") {
            None | Some(serde_json::Value::Null) => missing.push(node.clone()),
            Some(serde_json::Value::Array(values)) if values.is_empty() => {
                missing.push(node.clone())
            }
            Some(serde_json::Value::Array(values)) => {
                let vector = values
                    .iter()
                    .map(|v| v.as_f64().filter(|v| v.is_finite()))
                    .collect::<Option<Vec<_>>>();
                let Some(vector) = vector else {
                    return vec![nodes.to_vec()];
                };
                if vectors
                    .first()
                    .is_some_and(|v: &Vec<f64>| v.len() != vector.len())
                {
                    return vec![nodes.to_vec()];
                }
                vectors.push(vector);
                embedded.push(node.clone());
            }
            _ => return vec![nodes.to_vec()],
        }
    }
    if vectors.len() < min {
        return vec![nodes.to_vec()];
    }
    let k = vectors.len().min(nodes.len().div_ceil(max)).max(1);
    let labels = match backend.labels(&vectors, k) {
        Ok(labels) if labels.len() == vectors.len() && labels.iter().all(|label| *label < k) => {
            labels
        }
        _ => return vec![nodes.to_vec()],
    };
    // Python dictionaries preserve first label occurrence, including tie order.
    let mut groups: Vec<(usize, Vec<TextualMemoryItem>)> = Vec::new();
    for (node, label) in embedded.into_iter().zip(labels) {
        if let Some((_, group)) = groups.iter_mut().find(|(key, _)| *key == label) {
            group.push(node);
        } else {
            groups.push((label, vec![node]));
        }
    }
    let Some(largest) =
        (0..groups.len()).max_by_key(|i| (groups[*i].1.len(), std::cmp::Reverse(*i)))
    else {
        return vec![nodes.to_vec()];
    };
    groups[largest].1.extend(missing);
    // Identical vectors can produce only one label. Prevent infinite recursion.
    if groups.iter().any(|(_, group)| group.len() == nodes.len()) {
        return vec![nodes.to_vec()];
    }
    groups
        .into_iter()
        .flat_map(|(_, group)| split(&group, min, max, backend))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Backend {
        calls: usize,
        degenerate: bool,
    }
    impl ClusterBackend for Backend {
        fn labels(&mut self, vectors: &[Vec<f64>], k: usize) -> Result<Vec<usize>, String> {
            self.calls += 1;
            Ok(vectors
                .iter()
                .enumerate()
                .map(|(i, _)| if self.degenerate { 0 } else { i % k })
                .collect())
        }
    }
    fn nodes(n: usize) -> Vec<TextualMemoryItem> {
        (0..n)
            .map(|i| TextualMemoryItem {
                id: uuid::Uuid::from_u128(i as u128).to_string(),
                memory: "value".into(),
                extra: Default::default(),
                metadata: serde_json::json!({"embedding": [i as f64, 1.0]}),
                metadata_model: crate::memos::ItemMetadataModel::Auto,
            })
            .collect()
    }
    #[test]
    fn small_input_bypasses_filter_and_backend() {
        let mut b = Backend {
            calls: 0,
            degenerate: false,
        };
        assert_eq!(partition(&nodes(2), 10, 20, &mut b).unwrap()[0].len(), 2);
        assert_eq!(b.calls, 0);
    }
    #[test]
    fn missing_vectors_join_first_largest_cluster_and_filter_is_strict() {
        let mut input = nodes(25);
        for node in &mut input[22..] {
            node.metadata["embedding"] = serde_json::Value::Null;
        }
        let mut b = Backend {
            calls: 0,
            degenerate: false,
        };
        let groups = partition(&input, 10, 20, &mut b).unwrap();
        assert_eq!(
            groups.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![14, 11]
        );
        assert_eq!(
            groups[0].last().unwrap().id,
            uuid::Uuid::from_u128(24).to_string()
        );
        assert_eq!(partition(&nodes(22), 11, 20, &mut b).unwrap().len(), 0);
    }
    #[test]
    fn degenerate_or_invalid_vectors_terminate_without_losing_nodes() {
        let mut b = Backend {
            calls: 0,
            degenerate: true,
        };
        assert_eq!(partition(&nodes(25), 10, 20, &mut b).unwrap()[0].len(), 25);
        assert_eq!(b.calls, 1);
        let mut input = nodes(25);
        input[2].metadata["embedding"] = serde_json::json!(["bad"]);
        assert_eq!(partition(&input, 10, 20, &mut b).unwrap()[0].len(), 25);
        assert_eq!(b.calls, 1);
        assert!(partition(&input, 10, 0, &mut b).is_err());
    }
    #[test]
    fn native_default_partition_uses_vectors_and_preserves_membership() {
        let mut input = nodes(60);
        for (i, node) in input.iter_mut().enumerate() {
            node.metadata["embedding"] =
                serde_json::json!([(i % 3) as f64 * 100.0, (i / 3) as f64 * 0.01]);
        }
        let groups = partition_default(&input).unwrap();
        assert_eq!(groups.len(), 3);
        let mut ids = std::collections::BTreeSet::new();
        for group in groups {
            assert_eq!(group.len(), 20);
            let class = uuid::Uuid::parse_str(&group[0].id).unwrap().as_u128() % 3;
            for node in group {
                assert_eq!(
                    uuid::Uuid::parse_str(&node.id).unwrap().as_u128() % 3,
                    class
                );
                assert!(ids.insert(node.id));
            }
        }
        assert_eq!(ids.len(), 60);
    }
}
