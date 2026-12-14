//! Native local subclustering and summary-parent planning from MemOS reorganizer.
use crate::{SideQueryError, SideQueryProvider, memos::TextualMemoryItem};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn invalid(reason: &str) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: reason.into(),
    }
}
fn prompt(name: &str) -> String {
    let value: Value =
        serde_json::from_str(include_str!("../third_party/memos/structure-prompts.json"))
            .expect("bundled structure prompts");
    value[name]
        .as_str()
        .expect("bundled structure prompt")
        .into()
}
fn parse(text: &str) -> Result<Value, SideQueryError> {
    // Preserve literal 'json' in data; upstream global replacement corrupts it.
    let start = text
        .find('{')
        .ok_or_else(|| invalid("structure JSON missing"))?;
    let end = text
        .rfind('}')
        .ok_or_else(|| invalid("structure JSON missing"))?;
    serde_json::from_str(&text[start..=end]).map_err(|_| invalid("invalid structure JSON"))
}
fn validate(nodes: &[TextualMemoryItem], scope: &str) -> Result<(), SideQueryError> {
    if !matches!(scope, "LongTermMemory" | "UserMemory") {
        return Err(invalid("invalid structure scope"));
    }
    let mut seen = BTreeSet::new();
    for node in nodes {
        if node.id.trim().is_empty()
            || !seen.insert(&node.id)
            || node.memory.trim().is_empty()
            || !node.metadata.is_object()
        {
            return Err(invalid("invalid structure child"));
        }
        if node.metadata["memory_type"].as_str() != Some(scope) {
            return Err(invalid("structure memory type mismatch"));
        }
        for key in ["user_id", "mem_cube_id", "project_id", "manager_user_id"] {
            if node.metadata.get(key) != nodes[0].metadata.get(key) {
                return Err(invalid("structure child identity mismatch"));
            }
        }
    }
    Ok(())
}
pub fn local_subcluster(
    nodes: &[TextualMemoryItem],
    scope: &str,
    max_length: usize,
    model: &dyn SideQueryProvider,
) -> Result<Vec<Vec<TextualMemoryItem>>, SideQueryError> {
    validate(nodes, scope)?;
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    let scene = nodes
        .iter()
        .map(|node| {
            format!(
                "- ID: {} | Key: {} | Value: {}",
                node.id,
                node.metadata["key"].as_str().unwrap_or(""),
                node.memory
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    // Python slices Unicode codepoints, not UTF-8 bytes.
    let scene = scene.chars().take(max_length).collect::<String>();
    let response = model.query(
        "",
        &prompt("LOCAL_SUBCLUSTER_PROMPT").replace("{joined_scene}", &scene),
    )?;
    let result = parse(&response)?;
    let Some(clusters) = result.get("clusters") else {
        return Ok(Vec::new());
    };
    let clusters = clusters
        .as_array()
        .ok_or_else(|| invalid("structure clusters must be a list"))?;
    let mut assigned = BTreeSet::new();
    let mut output = Vec::new();
    for cluster in clusters {
        let ids = cluster["ids"]
            .as_array()
            .ok_or_else(|| invalid("structure cluster IDs missing"))?;
        let mut selected = BTreeSet::new();
        for id in ids {
            let id = id
                .as_str()
                .ok_or_else(|| invalid("structure ID must be a string"))?;
            if assigned.insert(id.to_string()) {
                selected.insert(id);
            }
        }
        let group: Vec<_> = nodes
            .iter()
            .filter(|node| selected.contains(node.id.as_str()))
            .cloned()
            .collect();
        if group.len() >= 2 {
            output.push(group);
        }
    }
    Ok(output)
}
pub fn summarize(
    nodes: &[TextualMemoryItem],
    scope: &str,
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<TextualMemoryItem, SideQueryError> {
    validate(nodes, scope)?;
    if nodes.is_empty() {
        return Err(invalid("summary children cannot be empty"));
    }
    let items = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            format!(
                "{i}. key: {}\nvalue: {}\nsummary:{}",
                node.metadata["key"].as_str().unwrap_or(""),
                node.memory,
                node.metadata["background"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let result = parse(&model.query(
        "",
        &prompt("REORGANIZE_PROMPT").replace("{memory_items_text}", &items),
    )?)?;
    let value = result["value"]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| invalid("summary value missing"))?
        .trim();
    let key = result["key"]
        .as_str()
        .ok_or_else(|| invalid("summary key missing"))?
        .trim();
    let tags = result.get("tags").cloned().unwrap_or(json!([]));
    if tags
        .as_array()
        .is_none_or(|tags| tags.iter().any(|tag| !tag.is_string()))
    {
        return Err(invalid("summary tags must be strings"));
    }
    let background = match result.get("summary") {
        None => "",
        Some(v) => v
            .as_str()
            .ok_or_else(|| invalid("summary background must be a string"))?,
    }
    .trim();
    let vector = embed(value)?;
    if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
        return Err(invalid("summary embedding must be finite and nonempty"));
    }
    let mut parent = TextualMemoryItem::new(value);
    for field in [
        "user_id",
        "mem_cube_id",
        "user_name",
        "project_id",
        "manager_user_id",
    ] {
        if let Some(value) = nodes[0].metadata.get(field) {
            parent.metadata[field] = value.clone();
        }
    }
    let now = chrono::Utc::now().to_rfc3339();
    parent.metadata["created_at"] = json!(now);
    parent.metadata["updated_at"] = json!(now);
    parent.metadata["memory_type"] = json!(scope);
    parent.metadata["status"] = json!("activated");
    parent.metadata["key"] = json!(key);
    parent.metadata["tags"] = tags;
    parent.metadata["background"] = json!(background);
    parent.metadata["embedding"] = json!(vector);
    parent.metadata["usage"] = json!([]);
    parent.metadata["confidence"] = json!(0.66);
    parent.metadata["type"] = json!("topic");
    parent.metadata["sources"]=json!(nodes.iter().map(|node|json!({"type":"chat","role":null,"chat_time":null,"message_id":null,"content":node.memory,"node_id":node.id})).collect::<Vec<_>>());
    Ok(parent)
}

#[derive(Debug, Default)]
pub struct StructurePlan {
    pub parents: Vec<TextualMemoryItem>,
    pub parent_edges: Vec<(String, String)>,
}
pub fn plan_cluster(
    nodes: &[TextualMemoryItem],
    scope: &str,
    min_cluster_size: usize,
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<Vec<f64>, SideQueryError>,
) -> Result<StructurePlan, SideQueryError> {
    validate(nodes, scope)?;
    if min_cluster_size == 0 {
        return Err(invalid("minimum structure cluster size must be positive"));
    }
    let mut plan = StructurePlan::default();
    if nodes.len() <= min_cluster_size {
        return Ok(plan);
    }
    for group in local_subcluster(nodes, scope, 15000, model)? {
        if group.len() < min_cluster_size {
            continue;
        }
        let parent = summarize(&group, scope, model, embed)?;
        plan.parent_edges.extend(
            group
                .iter()
                .map(|child| (parent.id.clone(), child.id.clone())),
        );
        plan.parents.push(parent);
    }
    if !plan.parents.is_empty() && plan.parents.len() >= min_cluster_size {
        let parent = summarize(nodes, scope, model, embed)?;
        plan.parent_edges.extend(
            plan.parents
                .iter()
                .map(|child| (parent.id.clone(), child.id.clone())),
        );
        plan.parents.push(parent);
    }
    // Upstream optional relation_detector.process_node stages are disabled.
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    struct Model(Mutex<Vec<String>>);
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            assert!(!prompt.is_empty());
            Ok(self.0.lock().unwrap().remove(0))
        }
    }
    fn nodes(n: usize) -> Vec<TextualMemoryItem> {
        (0..n)
            .map(|i| {
                let mut node = TextualMemoryItem::new(format!("json中文{i}"));
                node.id = i.to_string();
                node.metadata["user_id"] = json!("owner");
                node.metadata["mem_cube_id"] = json!("cube");
                node.metadata["memory_type"] = json!("LongTermMemory");
                node
            })
            .collect()
    }
    fn summary() -> String {
        "```json\n{\"key\":\" topic \",\"value\":\" json保留 \",\"tags\":[\"topic\"],\"summary\":\" detail \"}\n```".into()
    }
    #[test]
    fn subgroup_dedup_order_and_two_level_parent_provenance() {
        let model = Model(Mutex::new(vec![
            r#"{"clusters":[{"ids":["1","0","unknown"]},{"ids":["1","2","3"]}]}"#.into(),
            summary(),
            summary(),
            summary(),
        ]));
        let plan = plan_cluster(&nodes(5), "LongTermMemory", 2, &model, &|_| {
            Ok(vec![1., 2.])
        })
        .unwrap();
        assert_eq!(plan.parents.len(), 3);
        assert_eq!(plan.parent_edges.len(), 6);
        let p = &plan.parents[0];
        assert_eq!(p.memory, "json保留");
        assert_eq!(p.metadata["user_id"], "owner");
        assert_eq!(p.metadata["sources"][0]["node_id"], "0");
        assert_eq!(p.metadata["sources"][1]["node_id"], "1");
        assert_eq!(
            plan.parents[2].metadata["sources"]
                .as_array()
                .unwrap()
                .len(),
            5
        );
        assert!(model.0.lock().unwrap().is_empty());
    }
    #[test]
    fn invalid_model_or_identity_never_produces_a_parent() {
        let mut children = nodes(2);
        children[1].metadata["user_id"] = json!("foreign");
        let model = Model(Mutex::new(vec!["bad".into()]));
        assert!(
            summarize(&children, "LongTermMemory", &model, &|_| panic!(
                "must not embed"
            ))
            .is_err()
        );
        assert_eq!(model.0.lock().unwrap().len(), 1);
        assert!(
            summarize(&nodes(2), "LongTermMemory", &model, &|_| panic!(
                "must not embed"
            ))
            .is_err()
        );
        let model = Model(Mutex::new(vec![summary()]));
        assert!(summarize(&nodes(2), "LongTermMemory", &model, &|_| Ok(vec![])).is_err());
    }
}
