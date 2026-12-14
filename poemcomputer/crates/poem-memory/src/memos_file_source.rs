//! FileContentParser source conversion, without file IO or remote fetching.
use serde_json::{Value, json};

pub fn create_source(
    message: &Value,
    chunk_index: Option<i64>,
    chunk_total: Option<i64>,
    chunk_content: Option<&str>,
    file_url_flag: bool,
) -> Result<Value, String> {
    let mut source = if message.is_object() {
        let file = message
            .get("file")
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !file.is_object() {
            return Err("file source requires object file information".into());
        }
        let filename = file
            .get("filename")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let path = filename
            .or_else(|| file.get("file_id").and_then(Value::as_str))
            .unwrap_or("");
        let content = chunk_content
            .filter(|s| !s.is_empty())
            .map(|s| json!(s))
            .unwrap_or_else(|| file.get("file_data").cloned().unwrap_or_else(|| json!("")));
        json!({"type":"file","doc_path":path,"content":content,"file_info":if file_url_flag{file}else{json!({})}})
    } else {
        let path = message
            .as_str()
            .ok_or("file source requires a file message or path string")?;
        let mut source = json!({"type":"file","doc_path":path,"file_info":{}});
        if let Some(content) = chunk_content {
            source["content"] = json!(content);
        }
        source
    };
    if let Some(index) = chunk_index {
        source["chunk_index"] = json!(index);
    }
    if let Some(total) = chunk_total {
        source["chunk_total"] = json!(total);
    }
    Ok(source)
}

pub fn rebuild_from_source(source: &Value) -> Result<Value, String> {
    if !source.is_object() {
        return Err("file source must be an object".into());
    }
    let file = source
        .get("file_info")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !file.is_object() {
        return Err("file source file_info must be an object".into());
    }
    Ok(json!({"type":"file","file":file}))
}
/// Stable document identity excludes per-chunk ordering, but retains payload
/// and location so distinct files cannot share adjacency merely by index.
pub fn document_identity(source: &Value) -> Result<String, String> {
    let mut file = source
        .get("file_info")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for key in ["chunk_index", "chunk_total"] {
        file.remove(key);
    }
    serde_json::to_string(&json!({"file":file,"doc_path":source.get("doc_path")}))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_source_retains_content_ordering_and_rebuilds_message() {
        let message = json!({"type":"file","file":{"filename":"report.md","file_id":"id","file_data":"full text","path":"/report.md"}});
        let source = create_source(&message, Some(2), Some(4), Some("chunk text"), true).unwrap();
        assert_eq!(source["doc_path"], "report.md");
        assert_eq!(source["content"], "chunk text");
        assert_eq!(source["chunk_index"], 2);
        assert_eq!(source["chunk_total"], 4);
        assert_eq!(rebuild_from_source(&source).unwrap(), message);
        let source = create_source(&message, None, None, Some(""), false).unwrap();
        assert_eq!(source["content"], "full text");
        assert_eq!(source["file_info"], json!({}));
        assert!(source.get("chunk_index").is_none());
    }
    #[test]
    fn path_and_missing_file_information_follow_source_rules() {
        let source = create_source(&json!("/report.txt"), None, Some(1), Some(""), true).unwrap();
        assert_eq!(source["content"], "");
        assert_eq!(source["doc_path"], "/report.txt");
        assert_eq!(
            create_source(&json!({"file":null}), None, None, None, false).unwrap()["doc_path"],
            ""
        );
        assert_eq!(
            create_source(
                &json!({"file":{"filename":"","file_id":"id"}}),
                None,
                None,
                None,
                false
            )
            .unwrap()["doc_path"],
            "id"
        );
        assert!(create_source(&json!({"file":[]}), None, None, None, false).is_err());
        assert!(create_source(&json!(3), None, None, None, false).is_err());
        assert!(rebuild_from_source(&json!({"file_info":[]})).is_err());
    }
}
#[cfg(test)]
mod integration_tests {
    use super::*;
    #[test]
    fn parser_source_order_drives_rawfile_adjacency() {
        let mut items = Vec::new();
        for (id, index) in [("second", 1), ("first", 0)] {
            let mut item = crate::memos::TextualMemoryItem::new(id);
            item.id = id.into();
            item.metadata = json!({"memory_type":"RawFileMemory","sources":[create_source(&json!({"file":{"filename":"report.md"}}),Some(index),Some(2),Some(id),true).unwrap()]});
            items.push(item);
        }
        crate::memos_mem_read::relate_rawfile_memories(&mut items).unwrap();
        assert_eq!(items[1].metadata["following_id"], "second");
        assert_eq!(items[0].metadata["preceding_id"], "first");
    }
}
