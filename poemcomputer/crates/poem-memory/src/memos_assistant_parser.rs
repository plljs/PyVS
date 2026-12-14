//! Native assistant-role fast extraction including refusal, tools and audio sources.
use crate::{memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};
fn content(value: &Value) -> String {
    crate::memos_media_text::reference_text(value).unwrap_or_else(|_| "[invalid media part]".into())
}
pub fn sources(message: &Value) -> Vec<Value> {
    let mut output = Vec::new();
    let raw = &message["content"];
    let mut add = |kind: &str, text: Value| {
        output.push(json!({"type":kind,"role":"assistant","chat_time":message["chat_time"],"message_id":message["message_id"],"content":text}));
    };
    if let Some(parts) = raw.as_array() {
        for part in parts {
            if !part.is_object() {
                continue;
            }
            match part["type"].as_str() {
                Some("text") => add("chat", part["text"].clone()),
                Some("refusal") => add("refusal", part["refusal"].clone()),
                Some(kind) => add("chat", json!(format!("[{kind}]"))),
                None => {}
            }
        }
    } else {
        let text = content(raw);
        if !text.is_empty() {
            add("chat", json!(text));
        }
    }
    if let Some(refusal) = message["refusal"].as_str().filter(|text| !text.is_empty()) {
        add("refusal", json!(refusal));
    }
    if message["tool_calls"]
        .as_array()
        .is_some_and(|calls| !calls.is_empty())
    {
        add(
            "tool_calls",
            json!(format!("[tool_calls]: {}", message["tool_calls"])),
        );
    }
    if message["audio"].is_object() {
        add(
            "audio",
            json!(format!(
                "[audio]: {}",
                message["audio"]["id"].as_str().unwrap_or("")
            )),
        );
    }
    if let Some(parts) = raw.as_array() {
        for (source, part) in output
            .iter_mut()
            .zip(parts.iter().filter(|part| part.is_object()))
        {
            if matches!(
                part["type"].as_str(),
                Some("file" | "image_url" | "input_audio")
            ) {
                source["type"] = part["type"].clone();
                source["content_part"] = part.clone();
                if part["type"] == "file" {
                    source["file_info"] = part["file"].clone();
                    source["content"] = part["file"]["file_data"].clone();
                }
                if part["type"] == "image_url" {
                    source["content"] = part["image_url"]["url"].clone();
                    source["detail"] = part["image_url"]["detail"]
                        .as_str()
                        .map(|detail| json!(detail))
                        .unwrap_or_else(|| json!("auto"));
                }
            }
        }
    }
    let lang = crate::memos_scene::detect_lang(&content(raw));
    for source in &mut output {
        source["lang"] = json!(lang);
        if source["type"] == "tool_calls" {
            source["tool_calls"] = message["tool_calls"].clone();
        }
    }
    output
}
pub fn parse_fast(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    need_embedding: bool,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    if message["role"] != "assistant" {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    let text = crate::memos_media_text::reference_text(&message["content"])?;
    if !text.is_empty() {
        parts.push(text);
    }
    if let Some(refusal) = message["refusal"].as_str().filter(|text| !text.is_empty()) {
        parts.push(format!("[refusal]: {refusal}"));
    }
    if message["tool_calls"]
        .as_array()
        .is_some_and(|calls| !calls.is_empty())
    {
        parts.push(format!("[tool_calls]: {}", message["tool_calls"]));
    }
    if message["audio"].is_object() {
        parts.push(format!(
            "[audio]: {}",
            message["audio"]["id"].as_str().unwrap_or("")
        ));
    }
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    let line = format!(
        "assistant: {}{}\n",
        message["chat_time"]
            .as_str()
            .filter(|time| !time.is_empty())
            .map(|time| format!("[{time}]: "))
            .unwrap_or_default(),
        parts.join(" ")
    );
    let mut information = info
        .as_object()
        .cloned()
        .ok_or("assistant info must be object")?;
    let user = information.remove("user_id").unwrap_or_else(|| json!(""));
    let session = information
        .remove("session_id")
        .unwrap_or_else(|| json!(""));
    let vector = if need_embedding {
        let vectors = embed(&[line.clone()])?;
        if vectors.len() != 1
            || vectors[0].is_empty()
            || vectors[0].iter().any(|number| !number.is_finite())
        {
            return Err("assistant embedding must be one nonempty finite vector".into());
        }
        json!(vectors[0])
    } else {
        Value::Null
    };
    let key = line
        .trim()
        .split(['。', '！', '？', '!', '?', '\n'])
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_owned();
    let mut item = TextualMemoryItem::new(&line);
    item.metadata = crate::memos_item_metadata::tree_metadata(json!({"user_id":user,"session_id":session,"memory_type":"LongTermMemory","status":"activated","tags":["mode:fast"],"key":key,"embedding":vector,"usage":[],"sources":sources(message),"background":"","confidence":0.99,"type":"fact","info":information,"manager_user_id":context.and_then(|context|context.manager_user_id.as_ref()),"project_id":context.and_then(|context|context.project_id.as_ref())}).as_object().expect("parser metadata object"))?;
    Ok(vec![item])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_only_assistant_retains_calls_and_ids_without_fake_text() {
        let message = json!({"role":"assistant","content":null,"message_id":"m1","tool_calls":[{"id":"call1","function":{"name":"read","arguments":"{}"}}]});
        let items = parse_fast(
            &message,
            &json!({"user_id":"alice"}),
            None,
            true,
            &|texts| {
                assert!(texts[0].starts_with("assistant: [tool_calls]: "));
                Ok(vec![vec![1., 0.]])
            },
        )
        .unwrap();
        assert_eq!(items[0].metadata["memory_type"], "LongTermMemory");
        assert_eq!(
            items[0].metadata["sources"][0]["tool_calls"][0]["id"],
            "call1"
        );
        assert_eq!(items[0].metadata["sources"][0]["message_id"], "m1");
        assert!(
            parse_fast(
                &json!({"role":"assistant","content":null}),
                &json!({}),
                None,
                true,
                &|_| panic!()
            )
            .unwrap()
            .is_empty()
        );
        let refusal = json!({"role":"assistant","content":[{"type":"refusal","refusal":"cannot comply"}],"audio":{"id":"audio1"}});
        let result = sources(&refusal);
        assert_eq!(result[0]["type"], "refusal");
        assert_eq!(result[1]["type"], "audio");
    }
}
#[cfg(test)]
mod media_embedding_tests {
    use super::*;
    #[test]
    fn assistant_file_binary_stays_in_source_not_embedding() {
        let message = json!({"role":"assistant","content":[{"type":"text","text":"report"},{"type":"file","file":{"filename":"report.pdf","file_data":"data:application/pdf;base64,SECRETBASE64"}}]});
        let items = parse_fast(&message, &json!({}), None, true, &|texts| {
            assert!(texts[0].contains("report.pdf"));
            assert!(!texts[0].contains("SECRETBASE64"));
            Ok(vec![vec![1., 0.]])
        })
        .unwrap();
        assert!(!items[0].memory.contains("SECRETBASE64"));
        assert!(
            items[0].metadata["sources"]
                .to_string()
                .contains("SECRETBASE64")
        );
        let source = &items[0].metadata["sources"][1];
        assert_eq!(
            crate::memos_multimodal_dispatch::rebuild(source).unwrap(),
            message["content"][1]
        );
    }
}
