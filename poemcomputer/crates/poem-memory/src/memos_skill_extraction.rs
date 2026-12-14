//! Skill task recall, schema extraction and detail generation from MemOS 2.0.33.
use crate::{SideQueryProvider, memos::TextualMemoryItem};
use serde_json::{Value, json};
use std::collections::HashSet;
static PROMPTS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../third_party/memos/skill-prompts.json"))
        .expect("skill prompts")
});
fn parallel<T: Sync, R: Send>(
    items: &[T],
    limit: usize,
    function: &(impl Fn(&T) -> R + Sync),
) -> Vec<(usize, Result<R, ()>)> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let result = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..limit.min(items.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    let value =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| function(item)))
                            .map_err(|_| ());
                    result.lock().unwrap().push((index, value));
                }
            });
        }
    });
    result.into_inner().unwrap()
}
fn text(messages: &[Value]) -> Result<String, String> {
    messages
        .iter()
        .map(|message| {
            Ok(format!(
                "{}: {}",
                message["role"]
                    .as_str()
                    .ok_or("skill message role missing")?,
                message["content"]
                    .as_str()
                    .ok_or("skill message content missing")?
            ))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(|lines| lines.join("\n"))
}
fn prompt(name: &str, values: &[(&str, String)]) -> Result<String, String> {
    let mut result = PROMPTS[name]
        .as_str()
        .ok_or("skill prompt missing")?
        .to_owned();
    for (key, value) in values {
        result = result.replace(&format!("{{{key}}}"), value);
    }
    Ok(result)
}
fn py(value: &Value) -> String {
    crate::memos_text_content::python_text(value, false)
}
fn truthy(value: &Value) -> bool {
    crate::memos_source_filter::truthy(value)
}
fn format_fields(template: &str, fields: &[(&str, String)]) -> Result<String, String> {
    let mut output = String::new();
    let mut chars = template.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                output.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                output.push('}');
            }
            '{' => {
                let mut key = String::new();
                let mut closed = false;
                for character in chars.by_ref() {
                    if character == '}' {
                        closed = true;
                        break;
                    }
                    key.push(character);
                }
                if !closed {
                    return Err("unclosed skill template field".into());
                }
                output.push_str(
                    &fields
                        .iter()
                        .find(|(name, _)| *name == key)
                        .ok_or("unknown skill template field")?
                        .1,
                );
            }
            '}' => return Err("unmatched skill template brace".into()),
            character => output.push(character),
        }
    }
    Ok(output)
}
fn localized(base: &str, text: &str) -> String {
    format!(
        "{base}{}",
        if crate::memos_scene::detect_lang(text) == "zh" {
            "_ZH"
        } else {
            ""
        }
    )
}
pub fn rewrite_query(
    task: &str,
    messages: &[Value],
    model: &dyn SideQueryProvider,
    rewrite: bool,
) -> Result<String, String> {
    let fallback = messages
        .first()
        .and_then(|message| message["content"].as_str())
        .unwrap_or("");
    if !rewrite {
        return Ok(fallback.into());
    }
    let context = text(messages)?;
    let prompt = prompt(
        &localized("TASK_QUERY_REWRITE_PROMPT", &context),
        &[("task_type", task.into()), ("messages", context)],
    )?;
    Ok(model
        .query("", &prompt)
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|| fallback.into()))
}
/// The markdown path preserves upstream conditional-expression precedence:
/// Chinese context prefixes omit serialized old memories in that version.
pub fn extract_schema(
    messages: &[Value],
    old: &[TextualMemoryItem],
    history: &[Value],
    model: &dyn SideQueryProvider,
    markdown: bool,
    history_limit: usize,
) -> Result<Option<Value>, String> {
    let current = text(messages)?;
    let history = text(history)?;
    let history = history
        .chars()
        .skip(history.chars().count().saturating_sub(history_limit))
        .collect::<String>();
    let zh = crate::memos_scene::detect_lang(&current) == "zh";
    let mut references = Vec::new();
    let mut contexts: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen = HashSet::new();
    for item in old {
        if !markdown || item.metadata["memory_type"] == "SkillMemory" {
            let mut reference = serde_json::Map::new();
            reference.insert("id".into(), json!(item.id));
            let fields = if markdown {
                &[
                    "name",
                    "description",
                    "procedure",
                    "experience",
                    "preference",
                    "examples",
                    "others",
                ][..]
            } else {
                &[
                    "name",
                    "description",
                    "procedure",
                    "experience",
                    "preference",
                    "examples",
                    "tags",
                    "scripts",
                    "others",
                ][..]
            };
            for field in fields {
                reference.insert((*field).into(), item.metadata[*field].clone());
            }
            references.push(Value::Object(reference));
        } else {
            let kind = item.metadata["memory_type"]
                .as_str()
                .ok_or("related memory type missing")?;
            let mut values = Vec::new();
            for source in item.metadata["sources"]
                .as_array()
                .ok_or("related sources must be a list")?
            {
                let value = text(std::slice::from_ref(source))?;
                if seen.insert(value.clone()) {
                    values.push(value);
                }
            }
            if !values.is_empty() {
                let index = contexts
                    .iter()
                    .position(|(key, _)| key == kind)
                    .unwrap_or_else(|| {
                        contexts.push((kind.into(), Vec::new()));
                        contexts.len() - 1
                    });
                contexts[index].1.extend(values);
            }
        }
    }
    let references_json = serde_json::to_string_pretty(&references).map_err(|e| e.to_string())?;
    let has_old = if markdown {
        zh || !references.is_empty()
    } else {
        !references.is_empty()
    };
    let old_context = if markdown {
        let skills = if zh {
            "已有技能列表: \n".to_owned()
        } else if references.is_empty() {
            String::new()
        } else {
            format!("Exist Skill Schemas: \n{references_json}")
        };
        let context = if zh {
            "相关历史对话:\n".into()
        } else {
            format!(
                "Relevant Context:\n{}",
                contexts
                    .iter()
                    .map(|(kind, values)| format!("{kind}:\n{}", py(&json!(values))))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        context + &skills
    } else {
        references_json
    };
    let name = localized(
        if markdown {
            "SKILL_MEMORY_EXTRACTION_PROMPT_MD"
        } else {
            "SKILL_MEMORY_EXTRACTION_PROMPT"
        },
        &current,
    );
    let prompt = prompt(
        &name,
        &[
            ("old_memories", old_context),
            ("messages", current),
            ("chat_history", history),
        ],
    )?;
    for _ in 0..3 {
        let Ok(response) = model.query("", &prompt) else {
            continue;
        };
        if response.is_empty() {
            continue;
        }
        let Ok(mut value) = serde_json::from_str::<Value>(
            response.replace("```json", "").replace("```", "").trim(),
        ) else {
            continue;
        };
        if value.is_null() {
            return Ok(None);
        }
        if markdown && !has_old {
            let Some(fields) = value.as_object_mut() else {
                continue;
            };
            fields.insert("old_memory_id".into(), json!(""));
            fields.insert("update".into(), json!(false));
        }
        return Ok(Some(value));
    }
    Ok(None)
}

/// Unlike schema extraction this helper makes one request and chooses strict
/// JSON versus stripped text by the original template's case-insensitive text.
fn generate(model: &dyn SideQueryProvider, name: &str, fields: &[(&str, String)]) -> Value {
    let Ok(prompt) = PROMPTS[name]
        .as_str()
        .ok_or("missing template")
        .and_then(|template| format_fields(template, fields).map_err(|_| "invalid template"))
    else {
        return Value::Null;
    };
    let is_json = PROMPTS[name]
        .as_str()
        .is_some_and(|value| value.to_lowercase().contains("json"));
    let fallback = if is_json { json!({}) } else { json!("") };
    let Ok(response) = model.query("", &prompt) else {
        return fallback;
    };
    if response.is_empty() {
        return fallback;
    }
    if is_json {
        serde_json::from_str(response.replace("```json", "").replace("```", "").trim())
            .unwrap_or(fallback)
    } else {
        json!(response.trim())
    }
}

#[derive(Clone, Debug)]
pub struct ExtractedSkill {
    pub skill: Value,
    pub task_type: String,
    pub messages: Vec<Value>,
    pub sources: Vec<Value>,
    pub related: Vec<TextualMemoryItem>,
}
struct Detail {
    item: usize,
    field: &'static str,
    name: String,
    values: Vec<(&'static str, String)>,
    key: Option<String>,
    summary: Option<String>,
}
pub fn generate_details(
    items: &mut [ExtractedSkill],
    model: &dyn SideQueryProvider,
) -> Result<(), String> {
    let mut tasks = Vec::new();
    // Upstream applies the last loop's script_req to every generated scripts
    // result (a late-bound variable). Preserve its observable behavior.
    let mut script_req = Value::Null;
    for (index, item) in items.iter_mut().enumerate() {
        let context = text(&item.messages)?;
        script_req = item.skill["scripts"].clone();
        if truthy(&script_req) {
            tasks.push(Detail {
                item: index,
                field: "scripts",
                name: "SCRIPT_GENERATION_PROMPT".into(),
                values: vec![
                    ("requirements", py(&script_req)),
                    ("context", context.clone()),
                ],
                key: None,
                summary: None,
            });
        } else {
            item.skill["scripts"] = json!({});
        }
        if truthy(&item.skill["tool"]) {
            let schemas = item
                .related
                .iter()
                .filter(|item| item.metadata["memory_type"] == "ToolSchemaMemory")
                .enumerate()
                .map(|(index, item)| format!("Tool Schema {}:\n{}", index + 1, item.memory))
                .collect::<Vec<_>>();
            tasks.push(Detail {
                item: index,
                field: "tool",
                name: "TOOL_GENERATION_PROMPT".into(),
                values: vec![
                    ("requirements", py(&item.skill["tool"])),
                    ("context", context.clone()),
                    (
                        "tool_schemas",
                        if schemas.is_empty() {
                            "No specific tool schemas available.".into()
                        } else {
                            schemas.join("\n\n")
                        },
                    ),
                ],
                key: None,
                summary: None,
            });
        } else {
            item.skill["tool"] = json!({});
        }
        if let Some(others) = item.skill["others"]
            .as_object()
            .filter(|values| !values.is_empty())
        {
            for (filename, summary) in others {
                tasks.push(Detail {
                    item: index,
                    field: "others",
                    name: localized("OTHERS_GENERATION_PROMPT", &context),
                    values: vec![
                        ("filename", filename.clone()),
                        ("summary", py(summary)),
                        ("context", context.clone()),
                    ],
                    key: Some(filename.clone()),
                    summary: Some(py(summary)),
                });
            }
        } else {
            item.skill["others"] = json!({});
        }
    }
    let generated = parallel(&tasks, 5, &|task| generate(model, &task.name, &task.values));
    let mut tasks = tasks.into_iter().map(Some).collect::<Vec<_>>();
    for (index, result) in generated {
        let task = tasks[index].take().unwrap();
        let Ok(result) = result else { continue };
        if !truthy(&result) {
            continue;
        }
        let skill = &mut items[task.item].skill;
        match task.field {
            "scripts" => {
                if let Some(result) = result.as_object() {
                    let requirements: Vec<Value> = match &script_req {
                        Value::Array(values) => values.clone(),
                        Value::Object(values) => values.keys().map(|key| json!(key)).collect(),
                        Value::String(value) => value
                            .chars()
                            .map(|value| json!(value.to_string()))
                            .collect(),
                        _ => continue,
                    };
                    let mut scripts = serde_json::Map::new();
                    for (abstract_, (filename, code)) in requirements.iter().zip(result) {
                        scripts.insert(
                            filename.clone(),
                            json!(format!("# {}:\n{}", py(abstract_), py(code))),
                        );
                    }
                    skill["scripts"] = Value::Object(scripts);
                }
            }
            "tool" => skill["tool"] = result,
            "others" => {
                if !skill["others"].is_object() {
                    skill["others"] = json!({});
                }
                skill["others"][task.key.as_ref().unwrap()] =
                    json!(format!("# {}\n{}", task.summary.unwrap(), py(&result)));
            }
            _ => unreachable!(),
        }
    }
    Ok(())
}

pub struct Options<'a> {
    pub history: &'a [Value],
    pub complete_skill_memory: bool,
    pub rewrite_query: bool,
    pub cube_id: &'a str,
}
pub fn extract(
    items: &[TextualMemoryItem],
    info: &Value,
    options: &Options<'_>,
    model: &dyn SideQueryProvider,
    recall: &(dyn Fn(&str, &Value, &str) -> Result<Vec<TextualMemoryItem>, String> + Sync),
) -> Result<Vec<ExtractedSkill>, String> {
    extract_with_schema_model(items, info, options, model, model, recall)
}
pub fn extract_with_schema_model(
    items: &[TextualMemoryItem],
    info: &Value,
    options: &Options<'_>,
    model: &dyn SideQueryProvider,
    schema_model: &dyn SideQueryProvider,
    recall: &(dyn Fn(&str, &Value, &str) -> Result<Vec<TextualMemoryItem>, String> + Sync),
) -> Result<Vec<ExtractedSkill>, String> {
    let mut messages = crate::memos_skill_reader::reconstruct(items);
    if messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .count()
        < 5
    {
        return Ok(Vec::new());
    }
    for (index, message) in messages.iter_mut().enumerate() {
        message["idx"] = json!(index);
    }
    let mut history = options.history[options.history.len().saturating_sub(20)..].to_vec();
    for (index, message) in history.iter_mut().enumerate() {
        message["idx"] = json!(index);
    }
    let tasks = crate::memos_skill_reader::split_tasks(schema_model, &messages)?;
    let recalled = parallel(&tasks, 5, &|(task, messages)| {
        let query = rewrite_query(task, messages, model, options.rewrite_query)?;
        recall(&query, info, options.cube_id)
    });
    let mut related_by_index = std::collections::HashMap::new();
    for (index, result) in recalled {
        related_by_index.insert(index, result.ok().and_then(Result::ok).unwrap_or_default());
    }
    let tasks = tasks
        .into_iter()
        .enumerate()
        .map(|(index, (task, messages))| {
            (
                task,
                messages,
                related_by_index.remove(&index).unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    let extracted = parallel(&tasks, 5, &|(task, messages, related)| {
        let old = related
            .iter()
            .filter(|item| {
                options.complete_skill_memory || item.metadata["memory_type"] == "SkillMemory"
            })
            .cloned()
            .collect::<Vec<_>>();
        if let Ok(Some(mut skill)) = extract_schema(
            &messages,
            &old,
            &history,
            schema_model,
            options.complete_skill_memory,
            5000,
        ) {
            if !truthy(&skill) || !skill.is_object() {
                return None;
            }
            skill["_task_type"] = json!(task);
            let mut seen = HashSet::new();
            let sources = messages
                .iter()
                .filter_map(|message| {
                    let key = (message["role"].as_str()?, message["content"].as_str()?);
                    if !seen.insert(key) {
                        return None;
                    }
                    items
                        .iter()
                        .flat_map(|item| item.metadata["sources"].as_array().into_iter().flatten())
                        .find(|source| source["role"] == key.0 && source["content"] == key.1)
                        .cloned()
                })
                .collect();
            return Some(ExtractedSkill {
                skill,
                task_type: task.clone(),
                messages: messages.clone(),
                sources,
                related: related.clone(),
            });
        }
        None
    });
    let mut result = extracted
        .into_iter()
        .filter_map(|(_, result)| result.ok().flatten())
        .collect::<Vec<_>>();
    if options.complete_skill_memory {
        generate_details(&mut result, model)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SideQueryError;
    struct Model {
        responses: std::sync::Mutex<std::collections::VecDeque<Value>>,
        prompts: std::sync::Mutex<Vec<String>>,
        by_prompt: Option<std::collections::HashMap<String, Value>>,
    }
    impl Model {
        fn new(responses: &Value) -> Self {
            Self {
                responses: std::sync::Mutex::new(
                    responses.as_array().unwrap().iter().cloned().collect(),
                ),
                prompts: std::sync::Mutex::new(Vec::new()),
                by_prompt: None,
            }
        }
        fn details(case: &Value) -> Self {
            let mut model = Self::new(&case["responses"]);
            model.by_prompt = Some(
                case["prompts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(case["responses"].as_array().unwrap())
                    .map(|(prompt, response)| {
                        (prompt.as_str().unwrap().to_owned(), response.clone())
                    })
                    .collect(),
            );
            model
        }
        fn check_unordered(&self, case: &Value) {
            let mut actual = self.prompts.lock().unwrap().clone();
            actual.sort();
            let mut expected = case["prompts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            expected.sort();
            assert_eq!(actual, expected, "parallel detail prompt set");
        }
        fn check(&self, case: &Value) {
            let actual = self.prompts.lock().unwrap();
            let expected = case["prompts"].as_array().unwrap();
            assert_eq!(actual.len(), expected.len(), "prompt count");
            for (actual, expected) in actual.iter().zip(expected) {
                let expected = expected.as_str().unwrap();
                let left = actual.chars().collect::<Vec<_>>();
                let right = expected.chars().collect::<Vec<_>>();
                if left != right {
                    let position = left
                        .iter()
                        .zip(&right)
                        .position(|(a, b)| a != b)
                        .unwrap_or(left.len().min(right.len()));
                    panic!(
                        "prompt differs at char {position}: actual {:?}, upstream {:?}",
                        left[position.saturating_sub(50)..left.len().min(position + 150)]
                            .iter()
                            .collect::<String>(),
                        right[position.saturating_sub(50)..right.len().min(position + 150)]
                            .iter()
                            .collect::<String>()
                    );
                }
            }
        }
    }
    impl SideQueryProvider for Model {
        fn query(&self, _: &str, prompt: &str) -> Result<String, SideQueryError> {
            self.prompts.lock().unwrap().push(prompt.into());
            if let Some(responses) = &self.by_prompt {
                return responses
                    .get(prompt)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| SideQueryError::RequestFailed {
                        reason: "controlled prompt fixture failure".into(),
                    });
            }
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .and_then(|value| value.as_str().map(str::to_owned))
                .ok_or_else(|| SideQueryError::RequestFailed {
                    reason: "controlled fixture failure".into(),
                })
        }
    }
    fn items(values: &Value) -> Vec<TextualMemoryItem> {
        values
            .as_array()
            .unwrap()
            .iter()
            .map(|value| {
                let mut item = TextualMemoryItem::new(value["memory"].as_str().unwrap());
                item.id = value["id"].as_str().unwrap().into();
                item.metadata = value["metadata"].clone();
                item
            })
            .collect()
    }
    #[test]
    fn original_skill_llm_methods_match_all_prompts_retries_and_fields() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/skill_extraction_reference.json"
        ))
        .unwrap();
        for case in fixture["schema"].as_array().unwrap() {
            let model = Model::new(&case["responses"]);
            let actual = extract_schema(
                case["messages"].as_array().unwrap(),
                &items(&case["old"]),
                case["history"].as_array().unwrap(),
                &model,
                case["markdown"] == true,
                case["history_limit"].as_u64().unwrap() as usize,
            )
            .unwrap();
            assert_eq!(actual.unwrap_or(Value::Null), case["expected"]);
            model.check(case);
        }
        for case in fixture["rewrite"].as_array().unwrap() {
            let model = Model::new(&json!([case["response"]]));
            assert_eq!(
                rewrite_query(
                    "report",
                    case["messages"].as_array().unwrap(),
                    &model,
                    case["enabled"] == true
                )
                .unwrap(),
                case["expected"]
            );
            model.check(case);
        }
        for case in fixture["details"].as_array().unwrap() {
            let model = Model::details(case);
            let mut extracted = case["skills"]
                .as_array()
                .unwrap()
                .iter()
                .map(|skill| ExtractedSkill {
                    skill: skill.clone(),
                    task_type: "task".into(),
                    messages: case["messages"].as_array().unwrap().clone(),
                    sources: Vec::new(),
                    related: items(&case["related"]),
                })
                .collect::<Vec<_>>();
            generate_details(&mut extracted, &model).unwrap();
            assert_eq!(
                json!(extracted.iter().map(|item| &item.skill).collect::<Vec<_>>()),
                case["expected"]
            );
            model.check_unordered(case);
        }
    }
    #[test]
    fn five_distinct_tool_sources_are_required_before_any_model_or_recall() {
        let model = Model::new(&json!([]));
        let mut item = TextualMemoryItem::new("raw");
        item.metadata = json!({"sources":[{"role":"tool","content":"duplicate"},{"role":"tool","content":"duplicate"}]});
        let result = extract(
            &[item],
            &json!({}),
            &Options {
                history: &[],
                complete_skill_memory: true,
                rewrite_query: true,
                cube_id: "cube",
            },
            &model,
            &|_, _, _| panic!("must not recall"),
        )
        .unwrap();
        assert!(result.is_empty());
        assert!(model.prompts.lock().unwrap().is_empty());
    }
}
