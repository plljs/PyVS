//! GeneralTextMemory's extraction contract, distinct from NaiveTextMemory.
use crate::memos::TextualMemoryItem;
use serde_json::{Value, json};

pub fn extraction_prompt(messages: &[Value]) -> Result<String, String> {
    let mut lines = Vec::new();
    for message in messages {
        let role = message["role"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("general text message role missing")?;
        let content = message["content"]
            .as_str()
            .ok_or("general text requires string message content")?;
        lines.push(format!("{role}:{content}"));
    }
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/simple-reader-prompts.json"
    ))
    .unwrap();
    Ok(prompts["SIMPLE_STRUCT_MEM_READER_PROMPT"]
        .as_str()
        .unwrap()
        .replace("${conversation}", &lines.join("\n"))
        .replace("${custom_tags_prompt}", ""))
}

pub fn parse_extraction(response: &str) -> Result<Vec<TextualMemoryItem>, String> {
    let start = response
        .find('{')
        .ok_or("general text response has no JSON object")?;
    let mut response = response[start..].replace("```", "").trim().to_owned();
    if !response.ends_with('}') {
        response.push('}');
    }
    let object: Value = serde_json::from_str(&response).map_err(|e| e.to_string())?;
    let records = object["memory list"]
        .as_array()
        .ok_or("general text memory list missing")?;
    let timestamp = chrono::Local::now()
        .naive_local()
        .format("%Y-%m-%dT%H:%M:%S%.6f")
        .to_string();
    records
        .iter()
        .map(|record| {
            let memory = record["value"]
                .as_str()
                .ok_or("general text memory value must be a string")?;
            let key = record.get("key").ok_or("general text memory key missing")?;
            let tags = record
                .get("tags")
                .ok_or("general text memory tags missing")?;
            let mut item = TextualMemoryItem::new(memory);
            item.metadata["key"] = key.clone();
            item.metadata["tags"] = tags.clone();
            item.metadata["source"] = json!("conversation");
            item.metadata["updated_at"] = json!(timestamp);
            item.to_dict_checked()?;
            Ok(item)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn general_extraction_uses_structured_records_instead_of_naive_lists() {
        let prompt = extraction_prompt(&[json!({"role":"user","content":"喜欢兰花"})]).unwrap();
        assert!(prompt.contains("user:喜欢兰花"));
        assert!(!prompt.contains("${conversation}"));
        assert!(extraction_prompt(&[json!({"role":"user","content":42})]).is_err());
        let items = parse_extraction("```json\n{\"memory list\":[{\"key\":\"flower\",\"value\":\"orchid\",\"tags\":[\"plant\"]}]}\n```").unwrap();
        assert_eq!(items[0].memory, "orchid");
        assert_eq!(items[0].metadata["source"], "conversation");
        assert!(parse_extraction(r#"[{"memory":"naive"}]"#).is_err());
        assert!(parse_extraction(r#"{"memory list":[{"value":42,"key":"x","tags":[]}]}"#).is_err());
    }
}
