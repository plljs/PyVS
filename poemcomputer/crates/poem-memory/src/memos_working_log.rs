//! Native scheduler_logger working-memory replacement event.
use crate::{memos::TextualMemoryItem, memos_memory_monitor::mapping_key};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
/// Upstream logs additions only; MD5 is a reference identifier, not a security digest.
pub fn activation_event(
    original: &[String],
    new: &[String],
    user: &str,
    cube: &str,
) -> Option<Value> {
    use md5::{Digest, Md5};
    let old = original.iter().collect::<HashSet<_>>();
    let added = new
        .iter()
        .filter(|text| !old.contains(text))
        .collect::<std::collections::BTreeSet<_>>();
    if added.is_empty() {
        return None;
    }
    let mut content = Vec::new();
    let mut metadata = Vec::new();
    for text in added {
        let key = mapping_key(text);
        let reference = format!("actparam-{:x}", Md5::digest(text.as_bytes()));
        content.push(json!({"content":format!("[ActivationMemory→ParameterMemory] {key}: {text}"),"ref_id":reference}));
        metadata.push(json!({"ref_id":reference,"id":reference,"key":key,"memory":text,"memory_type":"ActivationMemory","status":null,"confidence":null,"tags":null,"updated_at":null}));
    }
    Some(
        json!({"item_id":uuid::Uuid::new_v4().to_string(),"task_id":null,"user_id":user,"mem_cube_id":cube,"label":"scheduleMemory","from_memory_type":"ActivationMemory","to_memory_type":"ParameterMemory","memory_len":content.len(),"memcube_log_content":content,"metadata":metadata,"timestamp":chrono::Utc::now().to_rfc3339()}),
    )
}
pub fn replacement_event(
    original: &[TextualMemoryItem],
    new: &[TextualMemoryItem],
    user: &str,
    cube: &str,
) -> Option<Value> {
    let old = original
        .iter()
        .map(|item| item.memory.as_str())
        .collect::<HashSet<_>>();
    let by_text = new
        .iter()
        .map(|item| (item.memory.as_str(), item))
        .collect::<BTreeMap<_, _>>();
    let mut changes = Vec::new();
    let mut metadata = Vec::new();
    for (text, item) in by_text {
        if old.contains(text) {
            continue;
        }
        let key = mapping_key(
            item.metadata["key"]
                .as_str()
                .filter(|key| !key.is_empty())
                .unwrap_or(&item.memory),
        );
        let kind = item.metadata["memory_type"].as_str().unwrap_or("None");
        changes.push(json!({"content":format!("[{kind}→WorkingMemory] {key}: {}",item.memory),"ref_id":item.id}));
        metadata.push(json!({"ref_id":item.id,"id":item.id,"key":item.metadata["key"],"memory":item.memory,"memory_type":item.metadata["memory_type"],"status":item.metadata["status"],"confidence":item.metadata["confidence"],"tags":item.metadata["tags"],"updated_at":item.metadata.get("updated_at").filter(|value|!value.is_null()&&value.as_str()!=Some("")).or_else(||item.metadata.get("update_at"))}));
    }
    if changes.is_empty() {
        return None;
    }
    Some(
        json!({"item_id":uuid::Uuid::new_v4().to_string(),"task_id":null,"user_id":user,"mem_cube_id":cube,"label":"scheduleMemory","from_memory_type":"TextMemory","to_memory_type":"WorkingMemory","memcube_log_content":changes,"metadata":metadata,"memory_len":changes.len(),"timestamp":chrono::Utc::now().to_rfc3339()}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activation_logs_only_unique_additions_with_upstream_references() {
        let event = activation_event(
            &["tea".into()],
            &["tea".into(), "hello".into(), "hello".into()],
            "alice",
            "cube",
        )
        .unwrap();
        assert_eq!(event["memory_len"], 1);
        assert_eq!(
            event["metadata"][0]["ref_id"],
            "actparam-5d41402abc4b2a76b9719d911017c592"
        );
        let normalized = crate::memos_web_log::normalize(&event, Some("Cube")).unwrap();
        assert_eq!(normalized["label"], "scheduleMemory");
        assert_eq!(normalized["to_memory_type"], "ParameterMemory");
        assert!(activation_event(&["tea".into()], &[], "alice", "cube").is_none());
        assert!(activation_event(&["tea".into()], &["tea".into()], "alice", "cube").is_none());
    }
    #[test]
    fn replacement_only_logs_new_text_and_preserves_record_metadata() {
        let old = TextualMemoryItem::new("tea");
        let mut new = TextualMemoryItem::new("coffee");
        new.metadata = json!({"key":"Drink!","memory_type":"LongTermMemory","updated_at":"","update_at":"yesterday"});
        let event = replacement_event(&[old.clone()], &[old.clone(), new.clone()], "alice", "cube")
            .unwrap();
        assert_eq!(event["memory_len"], 1);
        assert_eq!(event["memcube_log_content"][0]["ref_id"], new.id);
        assert_eq!(event["metadata"][0]["updated_at"], "yesterday");
        assert!(replacement_event(&[old.clone()], &[old], "alice", "cube").is_none());
    }
}
