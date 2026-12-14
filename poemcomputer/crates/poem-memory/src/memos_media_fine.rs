//! Per-source ImageParser fine extraction, with upstream independent record failures.
use crate::{SideQueryError, memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};
pub type Embed<'a> = dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError> + 'a;
pub fn derive_key(text: &str) -> String {
    text.trim()
        .split(['。', '！', '？', '!', '?', '\n'])
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .into()
}
pub fn make(
    value: &str,
    info: &Value,
    context: Option<&UserContext>,
    fields: Value,
    embed: &Embed<'_>,
) -> Result<TextualMemoryItem, String> {
    let mut info = info
        .as_object()
        .cloned()
        .ok_or("media info must be an object")?;
    let user = info.remove("user_id").unwrap_or(json!(""));
    let session = info.remove("session_id").unwrap_or(json!(""));
    let (vector, identity) = embed(value).map_err(|e| e.to_string())?;
    if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
        return Err("invalid media embedding".into());
    }
    let mut metadata = json!({"user_id":user,"session_id":session,"memory_type":"LongTermMemory","status":"activated","tags":[],"key":derive_key(value),"embedding":vector,"usage":[],"sources":[],"background":"","confidence":0.99,"type":"fact","info":info,"manager_user_id":context.and_then(|c|c.manager_user_id.as_ref()),"project_id":context.and_then(|c|c.project_id.as_ref())});
    metadata.as_object_mut().unwrap().extend(
        fields
            .as_object()
            .ok_or("media fields must be object")?
            .clone(),
    );
    if let Some(identity) = identity {
        if identity["model"].as_str().is_none_or(|v| v.is_empty())
            || identity["version"].as_str().is_none_or(|v| v.is_empty())
        {
            return Err("media embedding identity missing".into());
        }
        metadata["embedding_identity"] = identity;
    }
    let mut item = TextualMemoryItem::new(value);
    item.metadata = crate::memos_item_metadata::tree_metadata(metadata.as_object().unwrap())?;
    item.metadata_model = crate::memos::ItemMetadataModel::Tree;
    Ok(item)
}
pub fn image_fine(
    message: &Value,
    contexts: &[String],
    language: Option<&str>,
    info: &Value,
    context: Option<&UserContext>,
    model: Option<&dyn Fn(&Value) -> Result<String, String>>,
    embed: &Embed<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let Some(model) = model else {
        return Ok(Vec::new());
    };
    let mut source = crate::memos_image_reader::source(message)?;
    let lang = contexts
        .iter()
        .find(|s| !s.is_empty())
        .map(|s| crate::memos_scene::detect_lang(s))
        .or(language)
        .unwrap_or("en");
    source["lang"] = json!(lang);
    let messages = crate::memos_image_reader::messages(message, contexts, language)?;
    let create = |value: &str, kind: &str, tags: Value, key: String, background: Value| {
        make(
            value,
            info,
            context,
            json!({"memory_type":kind,"tags":tags,"key":key,"sources":[source],"background":background}),
            embed,
        )
    };
    let run = || -> Result<Vec<TextualMemoryItem>, String> {
        let response = model(&messages)?;
        if response.is_empty() {
            return Ok(Vec::new());
        }
        let Some(parsed) =
            crate::memos_scene::try_parse_json_result(&response).filter(Value::is_object)
        else {
            return Ok(Vec::new());
        };
        if parsed.as_object().unwrap().is_empty() {
            return Ok(Vec::new());
        }
        if let Some(value) = parsed.get("memory list") {
            match value {
                // Python iterates strings and dictionary keys; each record then
                // fails independently because it has no mapping .get method.
                Value::String(text) if !text.is_empty() => return Ok(Vec::new()),
                Value::Object(map) if !map.is_empty() => return Ok(Vec::new()),
                Value::Bool(true) => return Err("image memory list is not iterable".into()),
                Value::Number(number) if number.as_f64() != Some(0.) => {
                    return Err("image memory list is not iterable".into());
                }
                _ => {}
            }
        }
        let list = parsed.get("memory list").and_then(Value::as_array);
        if list.is_none_or(|l| l.is_empty()) {
            let summary = parsed
                .get("summary")
                .cloned()
                .unwrap_or(json!("Image analyzed but no specific memories extracted."));
            return if let Some(text) = summary.as_str().filter(|v| !v.is_empty()) {
                Ok(vec![create(
                    text,
                    "LongTermMemory",
                    json!(["image", "visual"]),
                    derive_key(text),
                    summary.clone(),
                )?])
            } else {
                Ok(Vec::new())
            };
        }
        let mut result = Vec::new();
        for record in list.unwrap() {
            let build = || -> Result<TextualMemoryItem, String> {
                let value = record["value"]
                    .as_str()
                    .ok_or("image value missing")?
                    .trim();
                if value.is_empty() {
                    return Err("empty image value".into());
                }
                let kind = record
                    .get("memory_type")
                    .unwrap_or(&json!("LongTermMemory"))
                    .as_str()
                    .ok_or("image memory type invalid")?
                    .replace("长期记忆", "LongTermMemory")
                    .replace("用户记忆", "UserMemory");
                let kind = if matches!(kind.as_str(), "LongTermMemory" | "UserMemory") {
                    kind.as_str()
                } else {
                    "LongTermMemory"
                };
                let mut tags = record["tags"].as_array().cloned().unwrap_or_default();
                if tags.iter().any(|v| !v.is_string()) {
                    return Err("image tag invalid".into());
                }
                for tag in ["image", "visual"] {
                    if !tags
                        .iter()
                        .any(|v| v.as_str().unwrap().eq_ignore_ascii_case(tag))
                    {
                        tags.push(json!(tag));
                    }
                }
                let key = record["key"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| derive_key(value));
                create(
                    value,
                    kind,
                    json!(tags),
                    key,
                    parsed.get("summary").cloned().unwrap_or(json!("")),
                )
            };
            if let Ok(item) = build() {
                result.push(item);
            }
        }
        Ok(result)
    };
    match run() {
        Ok(items) => Ok(items),
        Err(_) => {
            let value = format!("Image analyzed: {}", source["url"].as_str().unwrap_or(""));
            Ok(vec![create(
                &value,
                "LongTermMemory",
                json!(["image", "visual"]),
                derive_key(&value),
                json!("Image processing encountered an error."),
            )?])
        }
    }
}

/// File IO, Markdown image expansion and splitting are supplied by the guarded host.
/// Chunk processing preserves upstream raw fallbacks and its raw-file adjacency behavior.
pub fn file_fine(
    message: &Value,
    chunks: &[String],
    info: &Value,
    context: Option<&UserContext>,
    tags: &[String],
    message_context: Option<&str>,
    model: Option<&dyn Fn(&Value) -> Result<String, String>>,
    embed: &Embed<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    file_fine_parsed(
        message,
        &chunks.join("\n"),
        chunks,
        info,
        context,
        tags,
        message_context,
        model,
        embed,
    )
}
pub fn file_fine_parsed(
    message: &Value,
    parsed_text: &str,
    chunks: &[String],
    info: &Value,
    context: Option<&UserContext>,
    tags: &[String],
    message_context: Option<&str>,
    model: Option<&dyn Fn(&Value) -> Result<String, String>>,
    embed: &Embed<'_>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let file = message
        .get("file")
        .and_then(Value::as_object)
        .ok_or("file message missing file")?;
    let file_id = file
        .get("file_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let mut info = info.clone();
    if let Some(id) = file_id {
        info["file_id"] = json!(id);
    }
    let valid = chunks
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.trim().is_empty())
        .collect::<Vec<_>>();
    if valid.is_empty() {
        let source = crate::memos_file_source::create_source(
            message,
            None,
            Some(chunks.len() as i64),
            None,
            !file.is_empty(),
        )?;
        return Ok(vec![make(
            if parsed_text.is_empty() {
                "[File: empty content]"
            } else {
                parsed_text
            },
            &info,
            context,
            json!({"tags":["mode:fine","multimodal:file"],"sources":[source],"file_ids":file_id.into_iter().collect::<Vec<_>>()}),
            embed,
        )?]);
    }
    let total = if model.is_none() {
        chunks.len()
    } else {
        valid.len()
    };
    let create = |value: &str,
                  kind: &str,
                  tags: Value,
                  key: Option<Value>,
                  index: usize,
                  content: &str|
     -> Result<TextualMemoryItem, String> {
        let source = crate::memos_file_source::create_source(
            message,
            Some(index as i64),
            Some(total as i64),
            Some(content),
            !file.is_empty(),
        )?;
        let mut fields = json!({"sources":[source],"memory_type":kind,"tags":tags,"file_ids":file_id.into_iter().collect::<Vec<_>>()});
        if let Some(key) = key {
            fields["key"] = key;
        }
        make(value, &info, context, fields, embed)
    };
    let fallback = |index: usize, text: &str, reason: &str| -> Result<TextualMemoryItem, String> {
        let mut item = create(
            text,
            "LongTermMemory",
            json!([
                "mode:fine",
                "multimodal:file",
                format!("fallback:{reason}"),
                format!("chunk:{}/{}", index + 1, total)
            ]),
            None,
            index,
            text,
        )?;
        let mut tokens =
            crate::memos_fast_tokenizer::FastTokenizer::default().tokenize(&derive_key(text));
        tokens.retain(|s| s.chars().count() > 1);
        tokens.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
        item.metadata["tags"]
            .as_array_mut()
            .unwrap()
            .extend(tokens.into_iter().take(5).map(Value::String));
        Ok(item)
    };
    if model.is_none() {
        return valid
            .into_iter()
            .map(|(i, t)| fallback(i, t, "no_llm"))
            .collect();
    }
    let prompts: Value = serde_json::from_str(include_str!(
        "../third_party/memos/multimodal-reader-prompts.json"
    ))
    .unwrap();
    let mut memories = Vec::new();
    let mut rawfiles = Vec::new();
    for (index, text) in valid {
        let run = || -> Result<Vec<TextualMemoryItem>, String> {
            let suffix = if crate::memos_scene::detect_lang(text) == "zh" {
                "_ZH"
            } else {
                ""
            };
            let custom = if tags.is_empty() {
                String::new()
            } else {
                prompts[format!("CUSTOM_TAGS_INSTRUCTION{suffix}")]
                    .as_str()
                    .unwrap()
                    .replace(
                        "{custom_tags}",
                        &crate::memos_text_content::python_text(&json!(tags), false),
                    )
            };
            let prompt = prompts[format!("SIMPLE_STRUCT_DOC_READER_PROMPT{suffix}")]
                .as_str()
                .unwrap()
                .replace("{chunk_text}", text)
                .replace("{custom_tags_prompt}", &custom)
                .replace("{context}", message_context.unwrap_or("").trim());
            let response = model.unwrap()(&json!([{"role":"user","content":prompt}]))?;
            let response = crate::memos_scene::try_parse_json_result(&response)
                .ok_or("invalid document JSON")?;
            let mut items = Vec::new();
            for record in response["memory list"].as_array().into_iter().flatten() {
                if !record.is_object() {
                    continue;
                }
                let value = record
                    .get("value")
                    .unwrap_or(&json!(""))
                    .as_str()
                    .ok_or("invalid document value")?
                    .trim()
                    .to_string();
                if value.is_empty() {
                    continue;
                }
                let mut tags = record["tags"].as_array().cloned().unwrap_or_default();
                tags.extend([json!("mode:fine"), json!("multimodal:file")]);
                let kind = record["memory_type"]
                    .as_str()
                    .filter(|s| matches!(*s, "LongTermMemory" | "UserMemory"))
                    .unwrap_or("LongTermMemory");
                items.push(create(
                    &value,
                    kind,
                    json!(tags),
                    Some(record.get("key").cloned().unwrap_or(json!(""))),
                    index,
                    text,
                )?);
            }
            if items.is_empty() {
                return Err("no extracted document memories".into());
            }
            Ok(items)
        };
        match run() {
            Ok(items) => {
                let ids = items.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
                let source_content = items[0].metadata["sources"][0]["content"]
                    .as_str()
                    .unwrap_or(text);
                // The source uses an empty chunk_content here, restoring original file_data.
                let mut raw = create(
                    source_content,
                    "RawFileMemory",
                    json!([
                        "mode:fine",
                        "multimodal:file",
                        format!("chunk:{}/{}", index + 1, total)
                    ]),
                    None,
                    index,
                    "",
                )?;
                raw.metadata["summary_ids"] = json!(ids);
                memories.extend(items);
                rawfiles.push(raw);
            }
            Err(_) => memories.push(fallback(index, text, "raw")?),
        }
    }
    // Upstream _relate_chunks returns [] for a single raw record. Keep this observable behavior.
    if rawfiles.len() > 1 {
        // Upstream sorts on file_info.chunk_index; create_source writes the top-level field,
        // so stable processing order is retained when that nested index is absent.
        rawfiles.sort_by_key(|i| {
            i.metadata["sources"][0]["file_info"]["chunk_index"]
                .as_i64()
                .unwrap_or(i64::MAX)
        });
        for i in 0..rawfiles.len() - 1 {
            let previous = rawfiles[i].id.clone();
            let next = rawfiles[i + 1].id.clone();
            rawfiles[i].metadata["following_id"] = json!(next);
            rawfiles[i + 1].metadata["preceding_id"] = json!(previous);
        }
        memories.extend(rawfiles);
    }
    Ok(memories)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_python_media_methods_reference() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/media_fine_reference.json"))
                .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let calls = std::cell::RefCell::new(Vec::new());
            let embeddings = std::cell::RefCell::new(Vec::new());
            let model = |messages: &Value| {
                calls.borrow_mut().push(messages.clone());
                case["response"]
                    .as_str()
                    .map(String::from)
                    .ok_or("controlled model failure".into())
            };
            let embed = |text: &str| {
                embeddings.borrow_mut().push(text.to_owned());
                if case["embed_fail"] == text {
                    return Err(SideQueryError::RequestFailed {
                        reason: "controlled embed failure".into(),
                    });
                }
                Ok((vec![text.chars().count() as f64, 1.], None))
            };
            let context: UserContext =
                serde_json::from_value(json!({"manager_user_id":"manager","project_id":"project"}))
                    .unwrap();
            let contexts = case["contexts"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            let items = if case["kind"] == "image" {
                image_fine(
                    &case["message"],
                    &contexts,
                    case["language"].as_str(),
                    &case["info"],
                    Some(&context),
                    Some(&model),
                    &embed,
                )
                .unwrap()
            } else {
                let chunks = case["chunks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>();
                file_fine(
                    &case["message"],
                    &chunks,
                    &case["info"],
                    Some(&context),
                    &[],
                    None,
                    if case["no_llm"] == true {
                        None
                    } else {
                        Some(&model)
                    },
                    &embed,
                )
                .unwrap()
            };
            let actual=items.iter().map(|item|{
                let mut v=json!({"memory":item.memory,"source_type":item.metadata["sources"][0]["type"],"source_content":item.metadata["sources"][0]["content"]});
                for key in ["memory_type","tags","key","background","info"]{v[key]=item.metadata[key].clone();}
                if let Some(lang)=item.metadata["sources"][0].get("lang").filter(|v|!v.is_null()){v["source_lang"]=lang.clone();}v
            }).collect::<Vec<_>>();
            assert_eq!(json!(actual), case["expected"], "{}", case["name"]);
            assert_eq!(json!(*calls.borrow()), case["calls"], "{}", case["name"]);
            assert_eq!(
                json!(*embeddings.borrow()),
                case["embeddings"],
                "{}",
                case["name"]
            );
        }
    }
}
