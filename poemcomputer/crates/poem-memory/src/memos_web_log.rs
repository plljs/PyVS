//! Native normalization from MemOS BaseSchedulerWebLogMixin.
use serde_json::{Value, json};

/// Normalize one event without consuming the durable source or dropping extra fields.
pub fn normalize(event: &Value, cube_name: Option<&str>) -> Result<Value, String> {
    let mut data = event
        .as_object()
        .cloned()
        .ok_or("web log must be an object")?;
    let label = data
        .get("label")
        .and_then(Value::as_str)
        .ok_or("web log label must be a string")?;
    let label = match label {
        "query" | "answer" => "addMessage",
        "add" => "addMemory",
        "mem_update" => "updateMemory",
        "mem_organize" => "mergeMemory",
        "mem_archive" => "archiveMemory",
        other => other,
    }
    .to_owned();
    let list = |key: &str| -> Result<Vec<Value>, String> {
        match data.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => Ok(items.clone()),
            _ => Err(format!("web log {key} must be a list")),
        }
    };
    let content = list("memcube_log_content")?;
    let metadata = list("metadata")?
        .into_iter()
        .map(|item| {
            let mut item = item
                .as_object()
                .cloned()
                .ok_or("web log metadata entry must be an object")?;
            if !item.contains_key("memory_time") {
                let time = item
                    .get("updated_at")
                    .filter(|value| !value.is_null() && value.as_str() != Some(""))
                    .or_else(|| item.get("update_at"))
                    .cloned()
                    .unwrap_or(Value::Null);
                item.insert("memory_time".into(), time);
            }
            Ok(Value::Object(item))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let length = match data.get("memory_len") {
        None | Some(Value::Null) => {
            if label == "mergeMemory" {
                content
                    .iter()
                    .filter(|item| item["type"] != "postMerge")
                    .count()
            } else if !content.is_empty() {
                content.len()
            } else {
                usize::from(
                    data.get("log_content")
                        .is_some_and(|v| !v.is_null() && v.as_str() != Some("")),
                )
            }
        }
        Some(value) => usize::try_from(
            value
                .as_u64()
                .ok_or("web log memory_len must be nonnegative")?,
        )
        .map_err(|_| "web log memory_len overflow")?,
    };
    if data
        .get("memcube_name")
        .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
    {
        data.insert("memcube_name".into(), json!(cube_name));
    }
    data.insert("label".into(), json!(label));
    data.insert("memory_len".into(), json!(length));
    data.insert("memcube_log_content".into(), json!(content));
    data.insert("metadata".into(), json!(metadata));
    data.insert("log_title".into(), json!(""));
    Ok(Value::Object(data))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_merge_counts_and_memory_times_follow_upstream() {
        let event = json!({"label":"mem_organize","extra":42,"memcube_log_content":[{"type":"preMerge"},{"type":"postMerge"}],"metadata":[{"updated_at":"","update_at":"yesterday"},{"memory_time":"explicit"}]});
        let value = normalize(&event, Some("Workspace")).unwrap();
        assert_eq!(value["label"], "mergeMemory");
        assert_eq!(value["memory_len"], 1);
        assert_eq!(value["metadata"][0]["memory_time"], "yesterday");
        assert_eq!(value["metadata"][1]["memory_time"], "explicit");
        assert_eq!(value["extra"], 42);
        assert_eq!(value["memcube_name"], "Workspace");
        assert!(event.get("memory_len").is_none());
        for (label, mapped) in [
            ("query", "addMessage"),
            ("answer", "addMessage"),
            ("add", "addMemory"),
            ("mem_update", "updateMemory"),
            ("mem_archive", "archiveMemory"),
            ("knowledgeBaseUpdate", "knowledgeBaseUpdate"),
        ] {
            let normalized = normalize(
                &json!({"label":label,"metadata":null,"log_content":"changed"}),
                None,
            )
            .unwrap();
            assert_eq!(normalized["label"], mapped);
            assert_eq!(normalized["memory_len"], 1);
        }
        assert!(normalize(&json!({"label":"add","metadata":{}}), None).is_err());
        assert!(normalize(&json!({"label":"add","memory_len":-1}), None).is_err());
    }
}
