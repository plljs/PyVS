//! MemoryManager batch preparation, including the upstream disabled working-copy path.
use crate::memos::TextualMemoryItem;
use serde_json::{Value, json};
pub struct BatchPlan {
    pub nodes: Vec<Value>,
    pub ids: Vec<String>,
}
pub fn prepare_batch(items: &[TextualMemoryItem], now: &str) -> Result<BatchPlan, String> {
    let mut nodes = Vec::new();
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        item.to_dict_checked()?;
        if !seen.insert(item.id.clone()) {
            return Err("duplicate tree memory ID in batch".into());
        }
        let kind = item.metadata["memory_type"]
            .as_str()
            .unwrap_or("WorkingMemory");
        // Upstream _submit_batches(working_nodes) is explicitly disabled because
        // its ID aliases the graph node. Do not overwrite graph nodes with a copy.
        if !matches!(
            kind,
            "LongTermMemory"
                | "UserMemory"
                | "ToolSchemaMemory"
                | "ToolTrajectoryMemory"
                | "RawFileMemory"
                | "SkillMemory"
                | "PreferenceMemory"
        ) {
            continue;
        }
        let mut metadata = item
            .metadata
            .as_object()
            .cloned()
            .ok_or("tree metadata must be an object")?;
        metadata.retain(|_, value| !value.is_null());
        metadata.insert("updated_at".into(), json!(now));
        metadata.insert("working_binding".into(), json!(item.id));
        if metadata
            .get("tags")
            .and_then(Value::as_array)
            .is_some_and(|tags| tags.iter().any(|tag| tag == "mode:fast"))
        {
            metadata.insert("is_fast".into(), json!(true));
            let binding = format!("[working_binding:{}] direct built from raw inputs", item.id);
            let previous = metadata
                .get("background")
                .and_then(Value::as_str)
                .unwrap_or("");
            metadata.insert(
                "background".into(),
                json!(if previous.is_empty() {
                    binding
                } else {
                    format!("{previous} || {binding}")
                }),
            );
        }
        nodes.push(json!({"id":item.id,"memory":item.memory,"metadata":metadata}));
        ids.push(item.id.clone());
    }
    Ok(BatchPlan { nodes, ids })
}
