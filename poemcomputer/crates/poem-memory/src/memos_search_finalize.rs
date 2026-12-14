//! Searcher post_retrieve: best text duplicate, per-type quotas, scored metadata.
use crate::{memos::TextualMemoryItem, memos_search_paths::PathOptions};
pub fn finalize(
    results: Vec<(TextualMemoryItem, f64)>,
    options: &PathOptions,
    dedup: bool,
    plugin: bool,
) -> Result<Vec<TextualMemoryItem>, String> {
    if results.iter().any(|(_, score)| !score.is_finite()) {
        return Err("nonfinite search result score".into());
    }
    let results = if dedup {
        let mut positions = std::collections::HashMap::<String, usize>::new();
        let mut unique: Vec<(TextualMemoryItem, f64)> = Vec::new();
        for (item, score) in results {
            if let Some(index) = positions.get(&item.memory).copied() {
                if score > unique[index].1 {
                    unique[index] = (item, score);
                }
            } else {
                positions.insert(item.memory.clone(), unique.len());
                unique.push((item, score));
            }
        }
        unique
    } else {
        results
    };
    let mut buckets = Vec::new();
    if options.tool {
        buckets.push((vec!["ToolSchemaMemory"], options.tool_top_k));
        buckets.push((vec!["ToolTrajectoryMemory"], options.tool_top_k));
    }
    if options.skill {
        buckets.push((vec!["SkillMemory"], options.skill_top_k));
    }
    if options.preference {
        buckets.push((vec!["PreferenceMemory"], options.preference_top_k));
    }
    buckets.push((
        vec![
            "WorkingMemory",
            "LongTermMemory",
            "UserMemory",
            "OuterMemory",
            "RawFileMemory",
        ],
        options.top_k,
    ));
    let mut output = Vec::new();
    for (types, quota) in buckets {
        let mut selected = results
            .iter()
            .filter(|(item, _)| {
                item.metadata["memory_type"]
                    .as_str()
                    .is_some_and(|kind| types.contains(&kind))
            })
            .collect::<Vec<_>>();
        selected.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        for (item, score) in selected.into_iter().take(quota) {
            if plugin && score.abs() < 0.005 {
                continue;
            }
            let mut item = item.clone();
            item.metadata["relativity"] = serde_json::json!(score);
            output.push(item);
        }
    }
    // Upstream _update_usage_history body is disabled; do not invent a write side effect.
    Ok(output)
}
