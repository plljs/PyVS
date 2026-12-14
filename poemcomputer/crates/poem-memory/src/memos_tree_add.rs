//! MemoryManager._add_memories_batch node preparation.
//! Upstream deliberately disables the WorkingMemory batch insertion because
//! working and graph nodes share IDs. Preserve that default contract here;
//! do not overwrite graph nodes with a second type under the same ID.
use crate::memos::TextualMemoryItem;
#[derive(Debug)]
pub struct TreeBatchAddPlan {
    pub graph_nodes: Vec<TextualMemoryItem>,
    pub added_ids: Vec<String>,
    pub skipped_working_ids: Vec<String>,
}
pub fn prepare_batch_add(
    items: &[TextualMemoryItem],
    now: chrono::DateTime<chrono::Utc>,
) -> Result<TreeBatchAddPlan, String> {
    let mut plan = TreeBatchAddPlan {
        graph_nodes: Vec::new(),
        added_ids: Vec::new(),
        skipped_working_ids: Vec::new(),
    };
    let mut seen = std::collections::BTreeSet::new();
    for item in items {
        if item.id.trim().is_empty()
            || !seen.insert(&item.id)
            || item.memory.trim().is_empty()
            || !item.metadata.is_object()
        {
            return Err("invalid or duplicate tree memory item".into());
        }
        let kind = item.metadata["memory_type"]
            .as_str()
            .ok_or("tree memory type missing")?;
        let graph = matches!(
            kind,
            "LongTermMemory"
                | "UserMemory"
                | "ToolSchemaMemory"
                | "ToolTrajectoryMemory"
                | "RawFileMemory"
                | "SkillMemory"
                | "PreferenceMemory"
        );
        if !graph {
            if matches!(kind, "WorkingMemory" | "OuterMemory") {
                plan.skipped_working_ids.push(item.id.clone());
                continue;
            }
            return Err(format!("unsupported tree memory type: {kind}"));
        }
        let tags = match item.metadata.get("tags") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(tags)) => tags
                .iter()
                .map(|tag| tag.as_str().ok_or("tree memory tag must be a string"))
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err("tree memory tags must be a list".into()),
        };
        let mut node = item.clone();
        // model_dump(exclude_none=True) excludes top-level null fields.
        node.metadata
            .as_object_mut()
            .unwrap()
            .retain(|_, value| !value.is_null());
        node.metadata["updated_at"] = serde_json::json!(now.to_rfc3339());
        node.metadata["working_binding"] = serde_json::json!(item.id);
        if tags.contains(&"mode:fast") {
            let background = match item.metadata.get("background") {
                None | Some(serde_json::Value::Null) => "",
                Some(serde_json::Value::String(value)) => value.as_str(),
                _ => return Err("fast tree memory background must be text".into()),
            };
            let hint = format!("[working_binding:{}] direct built from raw inputs", item.id);
            node.metadata["is_fast"] = true.into();
            node.metadata["background"] = serde_json::json!(if background.is_empty() {
                hint
            } else {
                format!("{background} || {hint}")
            });
        }
        plan.added_ids.push(node.id.clone());
        plan.graph_nodes.push(node);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(kind: &str) -> TextualMemoryItem {
        let mut item = TextualMemoryItem::new(kind);
        item.metadata["memory_type"] = kind.into();
        item
    }
    #[test]
    fn batch_contract_retains_graph_identity_skips_disabled_working_nodes() {
        let kinds = [
            "LongTermMemory",
            "UserMemory",
            "ToolSchemaMemory",
            "ToolTrajectoryMemory",
            "RawFileMemory",
            "SkillMemory",
            "PreferenceMemory",
            "WorkingMemory",
            "OuterMemory",
        ];
        let items = kinds.into_iter().map(item).collect::<Vec<_>>();
        let now = chrono::Utc::now();
        let plan = prepare_batch_add(&items, now).unwrap();
        assert_eq!(plan.graph_nodes.len(), 7);
        assert_eq!(
            plan.added_ids,
            items[..7]
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            plan.skipped_working_ids,
            items[7..]
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>()
        );
        for node in &plan.graph_nodes {
            assert_eq!(node.metadata["working_binding"], node.id);
            assert_eq!(node.metadata["updated_at"], now.to_rfc3339());
        }
    }
    #[test]
    fn fast_binding_preserves_background_and_rejects_malformed_batch() {
        let mut first = item("LongTermMemory");
        first.metadata["tags"] = serde_json::json!(["mode:fast"]);
        first.metadata["background"] = "source background".into();
        first.metadata["working_binding"] = "spoof".into();
        first.metadata["nullable"] = serde_json::Value::Null;
        let now = chrono::Utc::now();
        let plan = prepare_batch_add(&[first.clone()], now).unwrap();
        let node = &plan.graph_nodes[0];
        assert_eq!(node.metadata["is_fast"], true);
        assert_eq!(
            node.metadata["background"],
            format!(
                "source background || [working_binding:{}] direct built from raw inputs",
                first.id
            )
        );
        assert!(node.metadata.get("nullable").is_none());
        let mut malformed = item("UserMemory");
        malformed.metadata["tags"] = serde_json::json!([7]);
        assert!(prepare_batch_add(&[first.clone(), malformed], now).is_err());
        assert!(prepare_batch_add(&[first.clone(), first], now).is_err());
        assert!(prepare_batch_add(&[item("Unknown")], now).is_err());
    }
}
