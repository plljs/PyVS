//! MultiModalStruct's message expansion and aggregation, ported from 2.0.33.
//! Model parsing and persistence belong to the caller. Token counting, chunking
//! and embedding are injected so the same algorithm can use production services.
use crate::memos::TextualMemoryItem;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, VecDeque};

/// Media parts precede the reconstructed text message in the upstream method,
/// even when a text part appeared first in the original content list.
pub fn expand_messages(messages: &[Value]) -> Result<Vec<Value>, String> {
    let mut expanded = Vec::new();
    for message in messages {
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            expanded.push(message.clone());
            continue;
        };
        let mut texts = Vec::new();
        for part in content {
            if !part.is_object() {
                texts.push(crate::memos_text_content::python_text(part, false));
                continue;
            }
            let kind = part.get("type").unwrap_or(&Value::Null);
            match kind.as_str() {
                Some("text") => texts.push(match part.get("text") {
                    None => String::new(),
                    Some(Value::String(text)) => text.clone(),
                    _ => return Err("multimodal text part must contain text".into()),
                }),
                Some("file" | "image" | "image_url") => expanded.push(part.clone()),
                _ => texts.push(format!(
                    "[{}]",
                    if kind.is_null() && part.get("type").is_none() {
                        String::new()
                    } else {
                        crate::memos_text_content::python_text(kind, false)
                    }
                )),
            }
        }
        let content = texts
            .into_iter()
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !content.trim().is_empty() {
            let mut message = message.clone();
            message["content"] = json!(content);
            expanded.push(message);
        }
    }
    Ok(expanded)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64() != Some(0.),
    }
}
fn object_or_empty(value: &Value) -> Result<Map<String, Value>, String> {
    if value.is_null() {
        Ok(Map::new())
    } else {
        value
            .as_object()
            .cloned()
            .ok_or_else(|| "multimodal metadata info must be an object".into())
    }
}
fn key(text: &str) -> String {
    text.trim()
        .split(['。', '！', '？', '!', '?', '\n'])
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_owned()
}
fn make_item(
    text: &str,
    info: &Value,
    fields: Map<String, Value>,
) -> Result<TextualMemoryItem, String> {
    let mut info = object_or_empty(info)?;
    let user = info.remove("user_id").unwrap_or(json!(""));
    let session = info.remove("session_id").unwrap_or(json!(""));
    let mut metadata = json!({"user_id":user,"session_id":session,"memory_type":"LongTermMemory","status":"activated","tags":[],"key":key(text),"embedding":null,"usage":[],"sources":[],"background":"","confidence":0.99,"type":"fact","info":info});
    metadata.as_object_mut().unwrap().extend(fields);
    let mut item = TextualMemoryItem::new(text);
    item.metadata = crate::memos_item_metadata::tree_metadata(metadata.as_object().unwrap())?;
    item.metadata_model = crate::memos::ItemMetadataModel::Tree;
    Ok(item)
}

pub fn file_url_only(item: &TextualMemoryItem) -> bool {
    item.metadata["sources"].as_array().is_some_and(|sources| {
        !sources.is_empty()
            && sources
                .iter()
                .all(|source| source["type"] == "file" && truthy(&source["file_info"]))
    })
}

pub fn build_window(
    items: &[&TextualMemoryItem],
    info: &Value,
) -> Result<Option<TextualMemoryItem>, String> {
    let text = items
        .iter()
        .map(|item| item.memory.as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut sources = Vec::new();
    let mut roles = BTreeSet::new();
    let mut files = Vec::new();
    let mut batches = BTreeSet::new();
    let mut fields = Map::new();
    for item in items {
        let values = match item.metadata.get("sources") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(sources)) => sources.clone(),
            Some(source) => vec![source.clone()],
        };
        for source in values {
            if truthy(&source["role"]) {
                roles.insert(crate::memos_text_content::python_text(
                    &source["role"],
                    false,
                ));
            }
            sources.push(source);
        }
        if let Some(ids) = item.metadata["file_ids"].as_array() {
            for id in ids {
                if truthy(id) && !files.contains(id) {
                    files.push(id.clone());
                }
            }
        }
        let batch = &item.metadata["internal_info"]["ingest_batch_id"];
        if truthy(batch) {
            batches.insert(crate::memos_text_content::python_text(batch, false));
        }
        for field in ["manager_user_id", "project_id"] {
            if !fields.get(field).is_some_and(truthy) && truthy(&item.metadata[field]) {
                fields.insert(field.into(), item.metadata[field].clone());
            }
        }
    }
    fields.insert("sources".into(), json!(sources));
    fields.insert("tags".into(), json!(["mode:fast"]));
    fields.insert(
        "memory_type".into(),
        json!(if roles.len() == 1 && roles.contains("user") {
            "UserMemory"
        } else {
            "LongTermMemory"
        }),
    );
    if !files.is_empty() {
        fields.insert("file_ids".into(), json!(files));
    }
    if batches.len() == 1 {
        fields.insert(
            "internal_info".into(),
            json!({"ingest_batch_id":batches.first().unwrap()}),
        );
    }
    make_item(&text, info, fields).map(Some)
}

/// Match upstream's error-tolerant batch embedding: assignments before a short
/// batch failure survive, then each valid item is retried independently.
pub fn embed_items(
    items: &mut [TextualMemoryItem],
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) {
    let indices = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| (!item.memory.is_empty()).then_some(index))
        .collect::<Vec<_>>();
    if indices.is_empty() {
        return;
    }
    let texts = indices
        .iter()
        .map(|index| items[*index].memory.clone())
        .collect::<Vec<_>>();
    if let Ok(vectors) = embed(&texts) {
        for (index, vector) in indices.iter().zip(&vectors) {
            items[*index].metadata["embedding"] = json!(vector);
        }
        if vectors.len() == texts.len() {
            return;
        }
    }
    for index in indices {
        if let Ok(vectors) = embed(&[items[index].memory.clone()]) {
            if let Some(vector) = vectors.first() {
                items[index].metadata["embedding"] = json!(vector);
            }
        }
    }
}

pub struct WindowServices<'a> {
    pub count: &'a dyn Fn(&str) -> Result<usize, String>,
    pub chunk: &'a dyn Fn(&str) -> Result<Vec<String>, String>,
    pub embed: &'a dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
}

fn split_large(
    item: TextualMemoryItem,
    maximum: i64,
    services: &WindowServices<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    if item.memory.is_empty()
        || i64::try_from((services.count)(&item.memory)?).map_err(|_| "token count overflow")?
            <= maximum
    {
        return Ok(vec![item]);
    }
    // Upstream wraps chunking, construction and executor failures in one fallback.
    let split = || -> Result<Vec<TextualMemoryItem>, String> {
        let chunks = (services.chunk)(&item.memory)?;
        let total = chunks.len();
        let mut internal = object_or_empty(&item.metadata["internal_info"])?;
        let batch = internal
            .get("ingest_batch_id")
            .filter(|value| truthy(value))
            .map(|value| crate::memos_text_content::python_text(value, false))
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        internal.insert("ingest_batch_id".into(), json!(batch));
        internal.insert("chunk_total".into(), json!(total));
        let mut info =
            json!({"user_id":item.metadata["user_id"],"session_id":item.metadata["session_id"]});
        info.as_object_mut()
            .unwrap()
            .extend(object_or_empty(&item.metadata["info"])?);
        let mut result = Vec::new();
        for (index, text) in chunks.into_iter().enumerate() {
            if text.trim().is_empty() {
                continue;
            }
            internal.insert("chunk_index".into(), json!(index));
            let mut fields = Map::new();
            for field in ["memory_type", "key", "sources", "tags", "background"] {
                if let Some(value) = item.metadata.get(field).filter(|value| !value.is_null()) {
                    fields.insert(field.into(), value.clone());
                }
            }
            fields.insert("internal_info".into(), json!(internal));
            result.push(make_item(&text, &info, fields)?);
        }
        Ok(result)
    };
    match split() {
        Ok(items) if !items.is_empty() => Ok(items),
        _ => Ok(vec![item]),
    }
}

/// Full `_concat_multi_modal_memories`, including whole-item overlap. The
/// newline is used for the boundary check only; persisted text has no inserted
/// separators. A single post-split item retains its original metadata and ID.
pub fn concat(
    items: Vec<TextualMemoryItem>,
    configured_maximum: i64,
    maximum: Option<i64>,
    overlap: i64,
    services: &WindowServices<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let maximum = maximum
        .filter(|value| *value != 0)
        .unwrap_or(configured_maximum);
    let mut processed = Vec::new();
    for item in items {
        processed.extend(split_large(item, maximum, services)?);
    }
    if processed.len() == 1 {
        embed_items(&mut processed, services.embed);
        return Ok(processed);
    }
    let first = &processed[0];
    let mut info =
        json!({"user_id":first.metadata["user_id"],"session_id":first.metadata["session_id"]});
    info.as_object_mut()
        .unwrap()
        .extend(object_or_empty(&first.metadata["info"])?);
    let mut windows = Vec::new();
    let mut buffer = VecDeque::<&TextualMemoryItem>::new();
    let mut text = String::new();
    for item in &processed {
        let line = if item.memory.ends_with('\n') {
            item.memory.clone()
        } else {
            format!("{}\n", item.memory)
        };
        if i64::try_from((services.count)(&format!("{text}{line}"))?)
            .map_err(|_| "token count overflow")?
            > maximum
            && !text.is_empty()
        {
            if let Some(window) = build_window(&buffer.iter().copied().collect::<Vec<_>>(), &info)?
            {
                windows.push(window);
            }
            while !buffer.is_empty()
                && i64::try_from((services.count)(&text)?).map_err(|_| "token count overflow")?
                    > overlap
            {
                buffer.pop_front();
                text = buffer.iter().map(|item| item.memory.as_str()).collect();
            }
        }
        buffer.push_back(item);
        text = buffer.iter().map(|item| item.memory.as_str()).collect();
    }
    if let Some(window) = build_window(&buffer.iter().copied().collect::<Vec<_>>(), &info)? {
        windows.push(window);
    }
    embed_items(&mut windows, services.embed);
    Ok(windows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    fn normalize(item: &TextualMemoryItem) -> Value {
        let mut metadata = Map::new();
        for field in [
            "user_id",
            "session_id",
            "memory_type",
            "status",
            "tags",
            "key",
            "embedding",
            "sources",
            "background",
            "confidence",
            "type",
            "info",
            "file_ids",
            "manager_user_id",
            "project_id",
            "internal_info",
        ] {
            let mut value = item.metadata[field].clone();
            if field == "file_ids" && value == json!([]) {
                value = Value::Null;
            }
            if field == "sources" {
                if let Some(sources) = value.as_array_mut() {
                    for source in sources {
                        if let Some(source) = source.as_object_mut() {
                            source.retain(|key, value| {
                                !value.is_null()
                                    && ["type", "role", "content", "file_info", "message_id"]
                                        .contains(&key.as_str())
                            });
                        }
                    }
                }
            }
            metadata.insert(field.into(), value);
        }
        json!({"memory":item.memory,"metadata":metadata})
    }
    #[test]
    fn unchanged_python_window_and_expansion_reference() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/multimodal_windows_reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let calls = RefCell::new(Vec::<Vec<String>>::new());
            let responses = RefCell::new(
                case["embed_responses"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter(),
            );
            let embed = |texts: &[String]| {
                calls.borrow_mut().push(texts.to_vec());
                match responses.borrow_mut().next() {
                    Some(Value::Object(_)) => Err("fixture failure".into()),
                    Some(value) => serde_json::from_value(value).map_err(|error| error.to_string()),
                    None => Ok(texts
                        .iter()
                        .map(|text| vec![text.chars().count() as f64, 1.])
                        .collect()),
                }
            };
            let chunk = |_: &str| {
                if case["chunk_failure"] == true {
                    return Err("fixture failure".into());
                }
                serde_json::from_value(case["chunks"].clone()).map_err(|error| error.to_string())
            };
            let count = |text: &str| Ok(text.chars().count());
            let inputs = case["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    let mut item = TextualMemoryItem::new(entry["memory"].as_str().unwrap());
                    item.metadata = entry["metadata"].clone();
                    item
                })
                .collect();
            let actual = concat(
                inputs,
                1024,
                case["maximum"].as_i64(),
                case["overlap"].as_i64().unwrap(),
                &WindowServices {
                    count: &count,
                    chunk: &chunk,
                    embed: &embed,
                },
            )
            .unwrap();
            let expected = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    let mut item = TextualMemoryItem::new(entry["memory"].as_str().unwrap());
                    item.metadata = entry["metadata"].clone();
                    normalize(&item)
                })
                .collect::<Vec<_>>();
            assert_eq!(
                actual.iter().map(normalize).collect::<Vec<_>>(),
                expected,
                "{}",
                case["name"]
            );
            assert_eq!(json!(*calls.borrow()), case["calls"], "{}", case["name"]);
        }
        for case in fixture["expansions"].as_array().unwrap() {
            assert_eq!(
                json!(expand_messages(case["input"].as_array().unwrap()).unwrap()),
                case["expected"]
            );
        }
    }
    #[test]
    fn single_item_keeps_identity_and_input_is_not_rewritten_on_failure() {
        let item = TextualMemoryItem::new("single");
        let id = item.id.clone();
        let metadata = item.metadata.clone();
        let result = concat(
            vec![item],
            1024,
            None,
            200,
            &WindowServices {
                count: &|text| Ok(text.len()),
                chunk: &|_| panic!("no splitting"),
                embed: &|_| Err("offline".into()),
            },
        )
        .unwrap();
        assert_eq!(result[0].id, id);
        assert_eq!(result[0].metadata, metadata);
    }
}
