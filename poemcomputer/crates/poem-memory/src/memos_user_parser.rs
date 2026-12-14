//! Native UserParser fast memory and multimodal source creation.
use crate::{memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};
pub fn sources(message: &Value) -> Result<Vec<Value>, String> {
    if !message.is_object() {
        return Ok(Vec::new());
    }
    let role = message
        .get("role")
        .cloned()
        .unwrap_or_else(|| json!("user"));
    let content = message.get("content").cloned().unwrap_or_else(|| json!(""));
    let time = &message["chat_time"];
    let id = &message["message_id"];
    let mut output = Vec::new();
    if let Some(parts) = content.as_array() {
        let text = parts
            .iter()
            .filter_map(|part| match part["type"].as_str() {
                Some("text") => part["text"].as_str(),
                Some("file") => part["file"]["file_data"].as_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        let lang = crate::memos_scene::detect_lang(&text);
        for part in parts {
            if !part.is_object() {
                continue;
            }
            let kind = part["type"].as_str().unwrap_or("");
            let mut source = match kind {
                "text" => {
                    json!({"type":"chat","content":part.get("text").cloned().unwrap_or_else(||json!(""))})
                }
                "file" => {
                    let file = &part["file"];
                    if !file.is_object() {
                        return Err("user file source requires file object".into());
                    }
                    json!({"type":"file","doc_path":file["filename"].as_str().filter(|name|!name.is_empty()).or_else(||file["file_id"].as_str()).unwrap_or(""),"content":file.get("file_data").cloned().unwrap_or_else(||json!("")),"file_info":file})
                }
                "image_url" => {
                    let image = &part["image_url"];
                    if !image.is_object() {
                        return Err("user image source requires image object".into());
                    }
                    json!({"type":"image","image_path":image["url"],"image_info":image,"detail":image["detail"].as_str().unwrap_or("auto")})
                }
                _ => json!({"type":kind,"content":format!("[{kind}]"),"content_part":part}),
            };
            source["role"] = role.clone();
            source["chat_time"] = time.clone();
            source["message_id"] = id.clone();
            source["lang"] = json!(lang);
            output.push(source);
        }
    } else {
        let text = if content.is_null() {
            String::new()
        } else {
            crate::memos_text_content::python_text(&content, false)
        };
        if !text.is_empty() {
            output.push(json!({"type":"chat","role":role,"chat_time":time,"message_id":id,"content":text,"lang":crate::memos_scene::detect_lang(&text)}));
        }
    }
    if output.is_empty() {
        output.push(json!({"type":"chat","role":role,"lang":"en"}));
    }
    Ok(output)
}
pub fn parse_fast(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    need_embedding: bool,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    if !message.is_object() || message["role"] != "user" {
        return Ok(Vec::new());
    }
    let content = message.get("content").cloned().unwrap_or_else(|| json!(""));
    let time = message["chat_time"]
        .as_str()
        .filter(|time| !time.is_empty());
    let line = format!(
        "user: {}{}\n",
        time.map(|time| format!("[{time}]: ")).unwrap_or_default(),
        crate::memos_media_text::reference_text(&content)?
    );
    let sources = sources(message)?;
    let mut information = info
        .as_object()
        .cloned()
        .ok_or("user parser info must be object")?;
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
            return Err("user parser embedding must be one finite nonempty vector".into());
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
    item.metadata = crate::memos_item_metadata::tree_metadata(json!({"user_id":user,"session_id":session,"memory_type":"UserMemory","status":"activated","tags":["mode:fast"],"key":key,"embedding":vector,"usage":[],"sources":sources,"background":"","confidence":0.99,"type":"fact","info":information,"manager_user_id":context.and_then(|context|context.manager_user_id.as_ref()),"project_id":context.and_then(|context|context.project_id.as_ref())}).as_object().expect("parser metadata object"))?;
    Ok(vec![item])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_embedding_and_multimodal_sources_preserve_message_identity() {
        let message =
            json!({"role":"user","content":"喜欢茶","chat_time":"today","message_id":"m1"});
        let items = parse_fast(
            &message,
            &json!({"user_id":"alice"}),
            None,
            true,
            &|texts| {
                assert_eq!(texts, &["user: [today]: 喜欢茶\n".to_owned()]);
                Ok(vec![vec![1., 0.]])
            },
        )
        .unwrap();
        assert_eq!(items[0].metadata["memory_type"], "UserMemory");
        assert_eq!(items[0].metadata["sources"][0]["message_id"], "m1");
        let source=sources(&json!({"role":"user","message_id":"m2","content":[{"type":"text","text":"茶"},{"type":"image_url","image_url":{"url":"https://example.com/image","detail":"high"}},{"type":"file","file":{"filename":"file.md","file_data":"内容"}}]})).unwrap();
        assert_eq!(source.len(), 3);
        assert_eq!(source[1]["image_path"], "https://example.com/image");
        assert_eq!(source[2]["doc_path"], "file.md");
        assert!(source.iter().all(|source| source["message_id"] == "m2"));
        assert!(
            parse_fast(
                &json!({"role":"assistant","content":"ignored"}),
                &json!({}),
                None,
                true,
                &|_| panic!()
            )
            .unwrap()
            .is_empty()
        );
        let items = parse_fast(&message, &json!({}), None, false, &|_| panic!()).unwrap();
        assert!(items[0].metadata["embedding"].is_null());
    }
}
#[cfg(test)]
mod embedding_media_tests {
    use super::*;
    #[test]
    fn user_embedding_excludes_audio_and_image_bytes_while_sources_retain_them() {
        let message = json!({"role":"user","content":[{"type":"text","text":"describe"},{"type":"image_url","image_url":{"url":"data:image/png;base64,SECRETBASE64"}},{"type":"input_audio","input_audio":{"data":"SECRETBASE64","format":"mp3"}}]});
        let items = parse_fast(&message, &json!({}), None, true, &|texts| {
            assert!(texts[0].contains("describe"));
            assert!(!texts[0].contains("SECRETBASE64"));
            assert!(texts[0].contains("mp3"));
            Ok(vec![vec![1., 0.]])
        })
        .unwrap();
        assert!(!items[0].memory.contains("SECRETBASE64"));
        assert!(
            items[0].metadata["sources"]
                .to_string()
                .contains("SECRETBASE64")
        );
    }
}
