//! Native FileContentParser fast-mode extraction.
use crate::{memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64() != Some(0.),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}

pub fn content_reference(message: &Value) -> Result<String, String> {
    let file = message
        .get("file")
        .and_then(Value::as_object)
        .ok_or("file message requires object file information")?;
    let mut parts = Vec::new();
    if let Some(data) = file.get("file_data").filter(|v| truthy(v)) {
        if let Some(text) = data.as_str() {
            let encoded = text.starts_with("data:")
                || (text.chars().count() > 100
                    && text
                        .chars()
                        .take(100)
                        .all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)));
            if encoded {
                crate::memos_file_content::check_encoded_size(
                    text.split_once(',').map(|(_, body)| body).unwrap_or(text),
                )?;
            } else if text.len() > crate::memos_file_content::FILE_INPUT_LIMIT {
                return Err("file reference input exceeds 10 MiB".into());
            }
            parts.push(if encoded {
                format!(
                    "[File Data (base64/encoded): {} chars]",
                    text.chars().count()
                )
            } else if ["http://", "https://", "file://"]
                .iter()
                .any(|prefix| text.starts_with(prefix))
            {
                format!("[File URL: {text}]")
            } else {
                text.into()
            });
        } else {
            let kind = match data {
                Value::Array(_) => "list",
                Value::Object(_) => "dict",
                Value::Bool(_) => "bool",
                Value::Number(n) if n.is_i64() || n.is_u64() => "int",
                _ => "float",
            };
            parts.push(format!("[File Data: {kind}]"));
        }
    }
    for (field, label) in [("file_id", "File ID"), ("filename", "Filename")] {
        if let Some(value) = file
            .get(field)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("[{label}: {value}]"));
        }
    }
    Ok(if parts.is_empty() {
        "[File: unknown]".into()
    } else {
        parts.join(" ")
    })
}

pub fn parse_fast(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    splitters: &crate::memos_chunker::DocumentTextSplitters,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    parse_fast_with_chunker(
        message,
        info,
        context,
        &|text| Ok(splitters.chunk(text, false)),
        embed,
    )
}

/// Parse a file using the caller's configured chunker.
///
/// The multimodal dispatcher still uses `DocumentTextSplitters` for its
/// default parser contract. Reader runtimes with an explicit `memoryReader`
/// configuration use this entry point so their sentence/markdown settings are
/// not silently replaced by `FILE_PARSER_*` environment defaults.
pub fn parse_fast_with_chunker(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    chunker: &dyn Fn(&str) -> Result<Vec<String>, String>,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    parse_fast_with_embedding(message, info, context, chunker, true, embed)
}
pub fn parse_fast_with_embedding(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    chunker: &dyn Fn(&str) -> Result<Vec<String>, String>,
    need_embedding: bool,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let content = content_reference(message)?;
    let mut information = info
        .as_object()
        .cloned()
        .ok_or("file reader info must be an object")?;
    let file = &message["file"];
    let file_id = file["file_id"].as_str().filter(|s| !s.is_empty());
    if let Some(id) = file_id {
        information.insert("file_id".into(), json!(id));
    }
    let user = information.remove("user_id").unwrap_or_else(|| json!(""));
    let session = information
        .remove("session_id")
        .unwrap_or_else(|| json!(""));
    let mut chunks = chunker(&content)?;
    chunks.retain(|text| !text.trim().is_empty());
    if chunks.is_empty() {
        chunks.push(content);
    }
    let vectors = if need_embedding {
        embed(&chunks)?
    } else {
        vec![Vec::new(); chunks.len()]
    };
    if vectors.len() != chunks.len() {
        return Err("file reader embedding count mismatch".into());
    }
    let total = chunks.len();
    let mut items = Vec::new();
    for (index, (text, vector)) in chunks.into_iter().zip(vectors).enumerate() {
        if need_embedding && (vector.is_empty() || vector.iter().any(|n| !n.is_finite())) {
            return Err("file reader embedding must be nonempty and finite".into());
        }
        let source = crate::memos_file_source::create_source(
            message,
            Some(index as i64),
            Some(total as i64),
            Some(&text),
            file.as_object().is_some_and(|v| !v.is_empty()),
        )?;
        let key = text
            .trim()
            .split(['。', '！', '？', '!', '?', '\n'])
            .next()
            .unwrap_or("")
            .chars()
            .take(80)
            .collect::<String>()
            .trim()
            .to_string();
        let mut item = TextualMemoryItem::new(&text);
        item.metadata = json!({"user_id":user,"session_id":session,"memory_type":"LongTermMemory","status":"activated","tags":["mode:fast","multimodal:file",format!("chunk:{}/{}",index+1,total)],"key":key,"embedding":vector,"usage":[],"sources":[source],"background":"","confidence":0.99,"type":"fact","info":information,"file_ids":file_id.into_iter().collect::<Vec<_>>(),"manager_user_id":context.and_then(|c|c.manager_user_id.as_ref()),"project_id":context.and_then(|c|c.project_id.as_ref())});
        if !need_embedding {
            item.metadata["embedding"] = Value::Null;
        }
        items.push(item);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_classification() {
        for (data, expected) in [
            (
                json!("data:text/plain;base64,YQ=="),
                "[File Data (base64/encoded): 27 chars]",
            ),
            (
                json!("https://example.test/report"),
                "[File URL: https://example.test/report]",
            ),
            (json!("中文文档"), "中文文档"),
            (json!(3), "[File Data: int]"),
        ] {
            assert_eq!(
                content_reference(&json!({"file":{"file_data":data}})).unwrap(),
                expected
            );
        }
        assert_eq!(
            content_reference(&json!({"file":{}})).unwrap(),
            "[File: unknown]"
        );
    }
    #[test]
    fn batch_embedding_and_source_metadata() {
        let splitters = crate::memos_chunker::DocumentTextSplitters::new(16, 0).unwrap();
        let message = json!({"file":{"file_data":"first long sentence here. second long sentence here.","filename":"report.txt","file_id":"file-id"}});
        let items = parse_fast(
            &message,
            &json!({"user_id":"alice","session_id":"session","custom":"retained"}),
            None,
            &splitters,
            &|chunks| Ok(chunks.iter().map(|_| vec![1., 2.]).collect()),
        )
        .unwrap();
        assert!(items.len() > 1);
        for (index, item) in items.iter().enumerate() {
            assert_eq!(item.metadata["sources"][0]["chunk_index"], index);
            assert_eq!(item.metadata["sources"][0]["chunk_total"], items.len());
            assert_eq!(item.metadata["sources"][0]["content"], item.memory);
            assert_eq!(item.metadata["user_id"], "alice");
            assert_eq!(item.metadata["info"]["custom"], "retained");
            assert!(item.metadata["info"].get("user_id").is_none());
        }
        assert!(parse_fast(&message, &json!({}), None, &splitters, &|_| Ok(vec![])).is_err());
    }

    #[test]
    fn configured_chunker_entry_uses_sentence_configuration() {
        let config = poem_config::memos_reader_config::ChunkerConfigFactory::parse(&json!({
            "backend": "sentence",
            "config": {
                "tokenizer_or_token_counter": "character",
                "chunk_size": 10,
                "chunk_overlap": 0,
                "min_sentences_per_chunk": 1
            }
        }))
        .unwrap();
        let configured = crate::memos_chunker_factory::Chunker::from_config(&config).unwrap();
        let message = json!({
            "file": {
                "file_data": "First sentence. Second sentence.",
                "filename": "report.txt"
            }
        });
        let items = parse_fast_with_chunker(
            &message,
            &json!({"user_id": "alice", "session_id": "session"}),
            None,
            &|text| configured.chunk(text),
            &|chunks| Ok(chunks.iter().map(|_| vec![1., 2.]).collect()),
        )
        .unwrap();
        assert!(items.len() >= 2);
        assert_eq!(items[0].metadata["sources"][0]["chunk_total"], items.len());
    }
}
