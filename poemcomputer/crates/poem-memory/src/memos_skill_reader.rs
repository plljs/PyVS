//! Native task preparation and item construction from read_skill_memory.
use crate::{
    SideQueryError, SideQueryProvider, memos::TextualMemoryItem, memos_scheduler::UserContext,
};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

static PROMPTS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../third_party/memos/skill-prompts.json"))
        .expect("bundled upstream skill prompts")
});

pub fn split_tasks(
    model: &dyn SideQueryProvider,
    messages: &[Value],
) -> Result<Vec<(String, Vec<Value>)>, String> {
    let text = messages
        .iter()
        .enumerate()
        .map(|(index, message)| {
            let role = message["role"]
                .as_str()
                .ok_or("skill message role must be text")?;
            let content = message["content"]
                .as_str()
                .ok_or("skill message content must be text")?;
            let index = message
                .get("idx")
                .map(|value| crate::memos_text_content::python_text(value, false))
                .unwrap_or_else(|| index.to_string());
            Ok(format!("{index}: {role}: {content}"))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join("\n");
    let name = if crate::memos_scene::detect_lang(&text) == "zh" {
        "TASK_CHUNKING_PROMPT_ZH"
    } else {
        "TASK_CHUNKING_PROMPT"
    };
    let prompt = PROMPTS[name]
        .as_str()
        .ok_or("skill chunking prompt missing")?
        .replace("{{messages}}", &text);
    let response = request_json(model, &prompt).unwrap_or(json!([]));
    task_chunks(messages, &response)
}

pub fn reconstruct(items: &[TextualMemoryItem]) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut messages = Vec::new();
    for item in items {
        if let Some(sources) = item.metadata["sources"].as_array() {
            for source in sources {
                if let (Some(role), Some(content)) =
                    (source["role"].as_str(), source["content"].as_str())
                {
                    if seen.insert((role.to_owned(), content.to_owned())) {
                        messages.push(json!({"role":role,"content":content}));
                    }
                }
            }
        }
    }
    messages
}

/// Python slices clamp bounds and interpret negative indices relative to length.
fn slice_bound(index: i64, length: usize) -> usize {
    let length = length as i128;
    let index = index as i128;
    (if index < 0 { length + index } else { index }).clamp(0, length) as usize
}
/// Keeps repeated ranges and appends ranges for repeated task names, as upstream.
pub fn task_chunks(
    messages: &[Value],
    response: &Value,
) -> Result<Vec<(String, Vec<Value>)>, String> {
    let mut tasks: Vec<(String, Vec<Value>)> = Vec::new();
    for task in response
        .as_array()
        .ok_or("skill task response must be a list")?
    {
        let name = task["task_name"]
            .as_str()
            .ok_or("skill task name must be text")?;
        for indices in task["message_indices"]
            .as_array()
            .ok_or("skill message_indices must be a list")?
        {
            let range = if let Some(index) = indices.as_i64() {
                Some((index, index.saturating_add(1)))
            } else if let Some(indices) = indices.as_array() {
                match indices.as_slice() {
                    [index] => index.as_i64().map(|index| (index, index.saturating_add(1))),
                    [start, end] => start
                        .as_i64()
                        .zip(end.as_i64())
                        .map(|(start, end)| (start, end.saturating_add(1))),
                    _ => None,
                }
            } else {
                None
            };
            if let Some((start, end)) = range {
                let position = tasks
                    .iter()
                    .position(|(task, _)| task == name)
                    .unwrap_or_else(|| {
                        tasks.push((name.to_owned(), Vec::new()));
                        tasks.len() - 1
                    });
                let (start, end) = (
                    slice_bound(start, messages.len()),
                    slice_bound(end, messages.len()),
                );
                if start < end {
                    tasks[position].1.extend_from_slice(&messages[start..end]);
                }
            }
        }
    }
    Ok(tasks)
}

/// Strict fenced JSON and three attempts match skill extraction, which does not
/// use the more permissive outermost-JSON parser from ordinary text readers.
pub fn request_json(model: &dyn SideQueryProvider, prompt: &str) -> Option<Value> {
    for _ in 0..3 {
        if let Ok(response) = model.query("", prompt) {
            if response.is_empty() {
                continue;
            }
            if let Ok(value) =
                serde_json::from_str(&response.replace("```json", "").replace("```", "").trim())
            {
                return Some(value);
            }
        }
    }
    None
}

pub fn create_item(
    skill: &Value,
    info: &Map<String, Value>,
    sources: &[Value],
    context: Option<&UserContext>,
    embed: Option<&dyn Fn(&str) -> Result<(Vec<f64>, Option<Value>), SideQueryError>>,
) -> Result<TextualMemoryItem, String> {
    let skill = skill.as_object().ok_or("skill must be an object")?;
    let mut info = info.clone();
    let user = info.remove("user_id").unwrap_or(json!(""));
    let session = info.remove("session_id").unwrap_or(json!(""));
    let get = |key: &str, default: Value| skill.get(key).cloned().unwrap_or(default);
    let description = get("description", json!(""));
    let text = description
        .as_str()
        .ok_or("skill description must be text")?;
    let tags = skill
        .get("tags")
        .filter(|value| crate::memos_source_filter::truthy(value))
        .cloned()
        .unwrap_or_else(|| get("trigger", json!([])));
    let mut metadata = json!({"user_id":user,"session_id":session,"memory_type":"SkillMemory","status":"activated","tags":tags,"key":get("name",json!("")),"sources":sources,"usage":[],"background":"","confidence":0.99,"type":"skills","info":info,"embedding":null,
        "name":get("name",json!("")),"description":description,"procedure":get("procedure",json!("")),"experience":get("experience",json!([])),"preference":get("preference",json!([])),"examples":get("examples",json!([])),"scripts":get("scripts",Value::Null),"others":get("others",Value::Null),"url":get("url",json!("")),"skill_source":get("skill_source",Value::Null),"manager_user_id":context.and_then(|context|context.manager_user_id.as_ref()),"project_id":context.and_then(|context|context.project_id.as_ref())});
    if let Some(embed) = embed {
        let (vector, identity) = embed(text).map_err(|error| error.to_string())?;
        if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
            return Err("skill embedding must be finite and nonempty".into());
        }
        metadata["embedding"] = json!(vector);
        if let Some(identity) = identity {
            if identity["model"]
                .as_str()
                .is_none_or(|value| value.trim().is_empty())
                || identity["version"]
                    .as_str()
                    .is_none_or(|value| value.trim().is_empty())
            {
                return Err("skill embedding identity requires model/version".into());
            }
            metadata["embedding_identity"] = identity;
        }
    }
    let mut item = TextualMemoryItem::new(text);
    if skill
        .get("update")
        .is_some_and(crate::memos_source_filter::truthy)
    {
        if let Some(id) = skill
            .get("old_memory_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            item.id = id.into();
        }
    }
    item.metadata = crate::memos_item_metadata::tree_metadata(metadata.as_object().unwrap())?;
    item.metadata_model = crate::memos::ItemMetadataModel::Tree;
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_upstream_chunks_and_item_fields() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/skill_reader_reference.json"
        ))
        .unwrap();
        for case in fixture["chunks"].as_array().unwrap() {
            assert_eq!(
                json!(
                    task_chunks(case["messages"].as_array().unwrap(), &case["response"]).unwrap()
                ),
                case["expected"],
                "{}",
                case["name"]
            );
            struct Model<'a>(&'a Value);
            impl SideQueryProvider for Model<'_> {
                fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
                    assert_eq!(prompt, self.0["prompts"][0]);
                    Ok(self.0["response"].to_string())
                }
            }
            assert_eq!(
                json!(split_tasks(&Model(case), case["messages"].as_array().unwrap()).unwrap()),
                case["expected"]
            );
        }
        let context: UserContext =
            serde_json::from_value(json!({"manager_user_id":"manager","project_id":"project"}))
                .unwrap();
        for case in fixture["items"].as_array().unwrap() {
            let item = create_item(
                &case["skill"],
                case["info"].as_object().unwrap(),
                &[],
                Some(&context),
                Some(&|text| Ok((vec![text.chars().count() as f64, 1.], None))),
            )
            .unwrap();
            assert_eq!(item.memory, case["expected"]["memory"]);
            for (key, expected) in case["expected"]["metadata"].as_object().unwrap() {
                assert_eq!(
                    &item.metadata[key], expected,
                    "skill {:?} field {key}",
                    case["skill"]
                );
            }
            if let Some(id) = case["id"].as_str() {
                assert_eq!(item.id, id);
            }
        }
    }
    #[test]
    fn reconstruction_keeps_first_source_and_json_retry_is_strict() {
        let mut first = TextualMemoryItem::new("ignored raw");
        first.metadata = json!({"sources":[{"role":"user","content":"a"},{"role":"tool","content":"a"},{"role":"user","content":"a"}]});
        assert_eq!(
            reconstruct(&[first]),
            json!([{"role":"user","content":"a"},{"role":"tool","content":"a"}])
                .as_array()
                .unwrap()
                .clone()
        );
        struct Model(std::sync::atomic::AtomicUsize);
        impl SideQueryProvider for Model {
            fn query(&self, _: &str, _: &str) -> Result<String, SideQueryError> {
                Ok(
                    match self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                        0 => "prefix {}",
                        1 => "invalid",
                        _ => "```json\nnull\n```",
                    }
                    .into(),
                )
            }
        }
        let model = Model(std::sync::atomic::AtomicUsize::new(0));
        assert_eq!(request_json(&model, "prompt"), Some(Value::Null));
        assert_eq!(model.0.load(std::sync::atomic::Ordering::SeqCst), 3);
    }
}
