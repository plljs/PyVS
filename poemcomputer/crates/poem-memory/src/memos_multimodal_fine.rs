//! MultiModalStruct string fine extraction. Unlike SimpleStruct, it chooses
//! language from sources, uses general-string/document prompts, keeps file IDs,
//! and treats per-record failures independently.
use crate::{
    SideQueryError, SideQueryProvider, memos::TextualMemoryItem, memos_scheduler::UserContext,
};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

static PROMPTS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../third_party/memos/multimodal-reader-prompts.json"
    ))
    .expect("bundled upstream prompts")
});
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
fn sources(item: &TextualMemoryItem) -> Vec<Value> {
    match item.metadata.get("sources") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(values)) => values.clone(),
        Some(value) => vec![value.clone()],
    }
}
pub fn prompt_type(sources: &[Value]) -> &'static str {
    if sources.is_empty() {
        return "chat";
    }
    let mut kind = "general_string";
    for source in sources {
        if matches!(
            source["role"].as_str(),
            Some("user" | "assistant" | "system" | "tool")
        ) {
            kind = if source["type"] == "file" {
                "doc"
            } else {
                "chat"
            };
        }
    }
    kind
}
pub fn prompt(
    text: &str,
    sources: &[Value],
    custom_tags: &[String],
    remove_example: bool,
) -> Result<String, String> {
    let lang = sources
        .iter()
        .find_map(|source| source.get("lang").filter(|value| truthy(value)))
        .map(|value| value.as_str().ok_or("source language must be text"))
        .transpose()?
        .unwrap_or_else(|| crate::memos_scene::detect_lang(text));
    let suffix = match lang {
        "en" => "",
        "zh" => "_ZH",
        _ => return Err("unsupported source language".into()),
    };
    let kind = prompt_type(sources);
    let name = match kind {
        "chat" => "SIMPLE_STRUCT_MEM_READER_PROMPT",
        "doc" => "SIMPLE_STRUCT_DOC_READER_PROMPT",
        _ => "GENERAL_STRUCT_STRING_READER_PROMPT",
    };
    let mut prompt = PROMPTS[format!("{name}{suffix}")]
        .as_str()
        .ok_or("prompt unavailable")?
        .replace(
            if kind == "chat" {
                "${conversation}"
            } else {
                "{chunk_text}"
            },
            text,
        );
    let tags = if custom_tags.is_empty() {
        String::new()
    } else {
        PROMPTS[format!("CUSTOM_TAGS_INSTRUCTION{suffix}")]
            .as_str()
            .unwrap()
            .replace(
                "{custom_tags}",
                &crate::memos_text_content::python_text(&json!(custom_tags), false),
            )
    };
    prompt = prompt.replace(
        if kind == "chat" {
            "${custom_tags_prompt}"
        } else {
            "{custom_tags_prompt}"
        },
        &tags,
    );
    if kind == "chat" && remove_example {
        prompt = prompt.replace(
            PROMPTS[format!("SIMPLE_STRUCT_MEM_READER_EXAMPLE{suffix}")]
                .as_str()
                .unwrap(),
            "",
        );
    }
    Ok(prompt)
}

pub trait Hooks {
    /// None means the upstream version hook is unavailable/not selected.
    fn version_updates(
        &self,
        _raw: &TextualMemoryItem,
        _tags: &[String],
    ) -> Result<Option<Vec<TextualMemoryItem>>, String> {
        Ok(None)
    }
    fn after_extract(
        &self,
        items: Vec<TextualMemoryItem>,
        _context: Option<&UserContext>,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        Ok(items)
    }
}
pub struct NoHooks;
impl Hooks for NoHooks {}
pub struct Options<'a> {
    pub custom_tags: &'a [String],
    pub remove_example: bool,
    pub save_rawfile: bool,
    pub version_enabled: bool,
    pub user_context: Option<&'a UserContext>,
}
fn response(
    raw: &TextualMemoryItem,
    source: &[Value],
    options: &Options<'_>,
    model: &dyn SideQueryProvider,
) -> Result<Value, String> {
    let prompt = prompt(
        &raw.memory,
        source,
        options.custom_tags,
        options.remove_example,
    )?;
    match model.query("", &prompt) {
        Ok(text) => Ok(crate::memos_scene::try_parse_json_result(&text).unwrap_or(json!({}))),
        Err(_) => Ok(
            json!({"memory list":[{"key":raw.memory.chars().take(10).collect::<String>(),"memory_type":"UserMemory","value":raw.memory,"tags":[]}],"summary":raw.memory}),
        ),
    }
}
fn make(
    text: &str,
    info: &Map<String, Value>,
    fields: Map<String, Value>,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
) -> Result<TextualMemoryItem, String> {
    let (vector, identity) = embed(text).map_err(|error| error.to_string())?;
    if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
        return Err("invalid fine embedding".into());
    }
    let mut info = info.clone();
    let user = info.remove("user_id").unwrap_or(json!(""));
    let session = info.remove("session_id").unwrap_or(json!(""));
    let key = text
        .trim()
        .split(['。', '！', '？', '!', '?', '\n'])
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_owned();
    let mut metadata = json!({"user_id":user,"session_id":session,"memory_type":"LongTermMemory","status":"activated","tags":[],"key":key,"embedding":vector,"usage":[],"sources":[],"background":"","confidence":0.99,"type":"fact","info":info});
    metadata.as_object_mut().unwrap().extend(fields);
    if let Some(identity) = identity {
        if identity["model"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
            || identity["version"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err("fine embedding identity missing model/version".into());
        }
        metadata["embedding_identity"] = identity;
    }
    let mut item = TextualMemoryItem::new(text);
    item.metadata = crate::memos_item_metadata::tree_metadata(metadata.as_object().unwrap())?;
    item.metadata_model = crate::memos::ItemMetadataModel::Tree;
    Ok(item)
}
fn process_one(
    raw: &TextualMemoryItem,
    index: usize,
    total: usize,
    info: &Map<String, Value>,
    options: &Options<'_>,
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
    hooks: &dyn Hooks,
) -> Result<Vec<TextualMemoryItem>, String> {
    if raw.memory.trim().is_empty() {
        return Ok(Vec::new());
    }
    if options.version_enabled {
        if let Ok(Some(items)) = hooks.version_updates(raw, options.custom_tags) {
            return Ok(items);
        }
    }
    let source = sources(raw);
    let files = raw.metadata["file_ids"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter(|value| truthy(value))
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut info = info.clone();
    if !files.is_empty() {
        info.entry("file_id").or_insert_with(|| files[0].clone());
    }
    let response = response(raw, &source, options, model)?;
    let mut records = Vec::new();
    let list = response.get("memory list").filter(|value| truthy(value));
    if let Some(list) = list {
        if let Some(list) = list.as_array() {
            records.extend(list.iter().map(|record| (record, false)));
        }
    } else if truthy(&response["value"]) && truthy(&response["key"]) {
        records.push((&response, true));
    }
    let mut result = Vec::new();
    for (record, single) in records {
        let build = || -> Result<TextualMemoryItem, String> {
            let value = record.get("value").unwrap_or(&Value::Null);
            let text = if value.is_null() && record.get("value").is_none() {
                ""
            } else {
                value.as_str().ok_or("fine memory value must be text")?
            };
            let text = if single { text.trim() } else { text };
            let kind = if single {
                "LongTermMemory".into()
            } else {
                record
                    .get("memory_type")
                    .map(|v| v.as_str().ok_or("invalid memory type"))
                    .transpose()?
                    .unwrap_or("LongTermMemory")
                    .replace("长期记忆", "LongTermMemory")
                    .replace("用户记忆", "UserMemory")
                    .replace("pref", "UserMemory")
            };
            let mut fields = json!({"sources":source,"memory_type":kind,"background":response.get("summary").unwrap_or(&json!("")),"tags":record.get("tags").filter(|value|truthy(value)).unwrap_or(&json!([]))}).as_object().unwrap().clone();
            if let Some(key) = record
                .get("key")
                .filter(|value| !single || !value.is_null())
            {
                fields.insert("key".into(), key.clone());
            } else if !single {
                fields.insert("key".into(), json!(""));
            }
            if !files.is_empty() {
                fields.insert("file_ids".into(), json!(files));
            }
            if let Some(context) = options.user_context {
                fields.insert("manager_user_id".into(), json!(context.manager_user_id));
                fields.insert("project_id".into(), json!(context.project_id));
            }
            let mut item = make(text, &info, fields, embed)?;
            if !options.version_enabled {
                if let Some(merged) = record.get("merged_from") {
                    item.metadata["info"]["merged_from"] = merged.clone();
                }
            }
            Ok(item)
        };
        if let Ok(item) = build() {
            result.push(item);
        }
    }
    if options.save_rawfile && prompt_type(&source) == "doc" && !result.is_empty() {
        let file_info = result[0].metadata["sources"][0]
            .get("file_info")
            .ok_or("rawfile source lacks file_info")?;
        let file_source = crate::memos_file_source::create_source(
            &json!({"file":file_info}),
            Some(index as i64),
            Some(total as i64),
            Some(""),
            false,
        )?;
        let fields = json!({"memory_type":"RawFileMemory","sources":[file_source],"tags":["mode:fine","multimodal:file",format!("chunk:{}/{}",index+1,total)]}).as_object().unwrap().clone();
        let mut rawfile = make(&raw.memory, &info, fields, embed)?;
        rawfile.metadata["summary_ids"] =
            json!(result.iter().map(|item| &item.id).collect::<Vec<_>>());
        result.push(rawfile);
    }
    hooks.after_extract(result, options.user_context)
}
pub fn relate_rawfiles(items: &mut [TextualMemoryItem]) {
    let mut positions = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            (item.metadata["memory_type"] == "RawFileMemory").then_some(index)
        })
        .collect::<Vec<_>>();
    positions.sort_by(|a, b| {
        let chunk = |index: usize| {
            items[index].metadata["sources"][0]["file_info"]["chunk_index"]
                .as_f64()
                .unwrap_or(f64::INFINITY)
        };
        chunk(*a).total_cmp(&chunk(*b))
    });
    for pair in positions.windows(2) {
        items[pair[0]].metadata["following_id"] = json!(items[pair[1]].id);
        items[pair[1]].metadata["preceding_id"] = json!(items[pair[0]].id);
    }
}
/// Errors in one item or one returned record do not discard other sources.
pub fn process(
    items: &[TextualMemoryItem],
    info: &Map<String, Value>,
    options: &Options<'_>,
    model: &dyn SideQueryProvider,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>,
    hooks: &dyn Hooks,
) -> Vec<TextualMemoryItem> {
    let mut result = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if let Ok(items) = process_one(item, index, items.len(), info, options, model, embed, hooks)
        {
            result.extend(items);
        }
    }
    relate_rawfiles(&mut result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    fn normalize(
        item: &TextualMemoryItem,
        ids: &std::collections::BTreeMap<&str, String>,
    ) -> Value {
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
            "summary_ids",
            "preceding_id",
            "following_id",
        ] {
            let mut value = item.metadata[field].clone();
            if field == "file_ids" && value == json!([]) {
                value = Value::Null;
            }
            if field == "sources" {
                if let Some(sources) = value.as_array_mut() {
                    for source in sources {
                        if let Some(source) = source.as_object_mut() {
                            source.retain(|_, value| !value.is_null());
                        }
                    }
                }
            }
            if ["preceding_id", "following_id"].contains(&field) {
                if let Some(id) = value.as_str().and_then(|id| ids.get(id)) {
                    value = json!(id);
                }
            }
            if field == "summary_ids" {
                if let Some(values) = value.as_array_mut() {
                    for value in values {
                        if let Some(id) = value.as_str().and_then(|id| ids.get(id)) {
                            *value = json!(id);
                        }
                    }
                }
            }
            metadata.insert(field.into(), value);
        }
        json!({"memory":item.memory,"metadata":metadata})
    }
    #[test]
    fn unchanged_upstream_fine_methods_match_prompts_records_and_embedding_calls() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/multimodal_fine_reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let prompts = std::sync::Mutex::new(Vec::new());
            struct Model<'a> {
                case: &'a Value,
                prompts: &'a std::sync::Mutex<Vec<String>>,
            }
            impl SideQueryProvider for Model<'_> {
                fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
                    self.prompts.lock().unwrap().push(prompt.into());
                    self.case["response"]
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| SideQueryError::RequestFailed {
                            reason: "fixture failure".into(),
                        })
                }
            }
            let model = Model {
                case,
                prompts: &prompts,
            };
            let calls = RefCell::new(Vec::new());
            let embed = |text: &str| {
                calls.borrow_mut().push(text.to_owned());
                if case["embed_failure"].as_str() == Some(text) {
                    return Err(SideQueryError::RequestFailed {
                        reason: "fixture failure".into(),
                    });
                }
                Ok((vec![text.chars().count() as f64, 1.], None))
            };
            let mut raw = TextualMemoryItem::new(case["raw"]["memory"].as_str().unwrap());
            raw.metadata = case["raw"]["metadata"].clone();
            let tags: Vec<String> =
                serde_json::from_value(case.get("tags").cloned().unwrap_or(json!([]))).unwrap();
            let context = case
                .get("context")
                .map(|value| serde_json::from_value::<UserContext>(value.clone()).unwrap());
            let options = Options {
                custom_tags: &tags,
                remove_example: case["remove_example"] == true,
                save_rawfile: case["save_rawfile"] == true,
                version_enabled: case["version_enabled"] == true,
                user_context: context.as_ref(),
            };
            let info = json!({"user_id":"u","session_id":"s","origin":"fixture"});
            let actual = process(
                &[raw],
                info.as_object().unwrap(),
                &options,
                &model,
                &embed,
                &NoHooks,
            );
            let ids = actual
                .iter()
                .enumerate()
                .map(|(index, item)| (item.id.as_str(), format!("item:{index}")))
                .collect();
            let expected = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    let mut item = TextualMemoryItem::new(entry["memory"].as_str().unwrap());
                    item.metadata = entry["metadata"].clone();
                    normalize(&item, &Default::default())
                })
                .collect::<Vec<_>>();
            assert_eq!(
                actual
                    .iter()
                    .map(|item| normalize(item, &ids))
                    .collect::<Vec<_>>(),
                expected,
                "{}",
                case["name"]
            );
            assert_eq!(
                json!(*prompts.lock().unwrap()),
                case["prompts"],
                "{}",
                case["name"]
            );
            assert_eq!(
                json!(*calls.borrow()),
                case["embeddings"],
                "{}",
                case["name"]
            );
        }
    }
}
