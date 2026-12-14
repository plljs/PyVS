//! Native tool-result parser: upstream fast path stores chunks without embedding.
use crate::{memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};
pub fn sources(message: &Value) -> Result<Vec<Value>, String> {
    let content = &message["content"];
    let mut output = Vec::new();
    if let Some(parts) = content.as_array() {
        let lang = crate::memos_scene::detect_lang(
            &parts
                .iter()
                .filter_map(|part| {
                    if part["type"] == "text" {
                        part["text"].as_str()
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
        for part in parts {
            let mut source = match part["type"].as_str() {
                Some("text") => {
                    json!({"type":"text","content":part.get("text").cloned().unwrap_or_else(||json!(""))})
                }
                Some("file") => {
                    let file = &part["file"];
                    if !file.is_object() {
                        return Err("tool file source requires object".into());
                    }
                    json!({"type":"file","content":file["file_data"],"filename":file["filename"],"file_id":file["file_id"],"file_info":file})
                }
                Some("image_url") => {
                    json!({"type":"image_url","content":part["image_url"]["url"],"detail":part["image_url"]["detail"].as_str().unwrap_or("auto")})
                }
                Some("input_audio") => {
                    json!({"type":"input_audio","content":part["input_audio"]["data"],"format":part["input_audio"]["format"].as_str().unwrap_or("wav")})
                }
                _ => continue,
            };
            source["lang"] = json!(lang);
            output.push(source);
        }
    } else if !content.is_null() && content.as_str() != Some("") {
        output.push(json!({"type":"chat","content":content,"lang":crate::memos_scene::detect_lang_value(content)}));
    }
    for source in &mut output {
        source["role"] = json!("tool");
        source["tool_call_id"] = message
            .get("tool_call_id")
            .cloned()
            .unwrap_or_else(|| json!(""));
        source["chat_time"] = message["chat_time"].clone();
        source["message_id"] = message["message_id"].clone();
    }
    Ok(output)
}
pub fn parse_fast(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    splitters: &crate::memos_chunker::DocumentTextSplitters,
) -> Result<Vec<TextualMemoryItem>, String> {
    if message["role"] != "tool" {
        return Ok(Vec::new());
    }
    let content = message.get("content").cloned().unwrap_or_else(|| json!(""));
    let text = if content.is_array() || content["type"].is_string() {
        crate::memos_media_text::reference_text(&content)?
    } else if content.is_object() {
        content.to_string()
    } else {
        crate::memos_text_content::python_text(&content, false)
    };
    let line = format!(
        "tool: {}{text}\n",
        message["chat_time"]
            .as_str()
            .filter(|time| !time.is_empty())
            .map(|time| format!("[{time}]: "))
            .unwrap_or_default()
    );
    let sources = sources(message)?;
    let mut information = info
        .as_object()
        .cloned()
        .ok_or("tool parser info must be object")?;
    let user = information.remove("user_id").unwrap_or_else(|| json!(""));
    let session = information
        .remove("session_id")
        .unwrap_or_else(|| json!(""));
    let mut output = Vec::new();
    for text in splitters.chunk(&line, false) {
        if text.trim().is_empty() {
            continue;
        }
        let mut item = TextualMemoryItem::new(&text);
        item.metadata = crate::memos_item_metadata::tree_metadata(json!({"user_id":user,"session_id":session,"memory_type":"LongTermMemory","status":"activated","tags":["mode:fast"],"sources":sources,"info":information,"manager_user_id":context.and_then(|context|context.manager_user_id.as_ref()),"project_id":context.and_then(|context|context.project_id.as_ref())}).as_object().expect("parser metadata object"))?;
        output.push(item);
    }
    Ok(output)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_chunks_retain_call_identity_and_multimodal_sources() {
        let splitters =
            crate::memos_chunker::DocumentTextSplitters::from_environment(&Default::default())
                .unwrap();
        let message = json!({"role":"tool","content":"file contents","tool_call_id":"call1","message_id":"m1"});
        let items = parse_fast(&message, &json!({"user_id":"alice"}), None, &splitters).unwrap();
        assert_eq!(items[0].metadata["sources"][0]["tool_call_id"], "call1");
        assert!(
            items[0]
                .metadata
                .get("embedding")
                .is_some_and(Value::is_null)
        );
        assert_eq!(items[0].metadata["user_id"], "alice");
        let sources=sources(&json!({"role":"tool","tool_call_id":"c2","content":[{"type":"text","text":"text"},{"type":"input_audio","input_audio":{"data":"bytes","format":"mp3"}},{"type":"image_url","image_url":{"url":"https://example.com/image"}}]})).unwrap();
        assert_eq!(sources.len(), 3);
        assert_eq!(sources[1]["format"], "mp3");
        assert!(sources.iter().all(|source| source["tool_call_id"] == "c2"));
    }
}
#[cfg(test)]
mod media_reference_tests {
    use super::*;
    #[test]
    fn tool_audio_bytes_stay_in_source_not_text_memory() {
        let message = json!({"role":"tool","tool_call_id":"c1","content":[{"type":"text","text":"result"},{"type":"input_audio","input_audio":{"data":"SECRETBASE64","format":"mp3"}}]});
        let splitters =
            crate::memos_chunker::DocumentTextSplitters::from_environment(&Default::default())
                .unwrap();
        let items = parse_fast(&message, &json!({}), None, &splitters).unwrap();
        assert!(!items[0].memory.contains("SECRETBASE64"));
        assert!(items[0].memory.contains("mp3"));
        assert_eq!(items[0].metadata["sources"][1]["content"], "SECRETBASE64");
    }
}
