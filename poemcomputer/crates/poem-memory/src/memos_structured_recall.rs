//! Structured key/tag graph recall from MemOS GraphMemoryRetriever.
use crate::memos::TextualMemoryItem;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ParsedTaskGoal {
    pub memories: Vec<String>,
    pub keys: Vec<String>,
    pub tags: Vec<String>,
    pub rephrased_query: Option<String>,
    pub internet_search: bool,
    pub goal_type: Option<String>,
    pub context: String,
}
/// TaskGoalParser._parse_fast: fast_graph controls key/tag token extraction.
pub fn parse_fast_task(query: &str, context: &str, use_fast_graph: bool) -> ParsedTaskGoal {
    let tokens = if use_fast_graph {
        crate::memos_fast_tokenizer::FastTokenizer::default().tokenize(query)
    } else {
        vec![]
    };
    ParsedTaskGoal {
        memories: vec![query.into()],
        keys: tokens.clone(),
        tags: tokens,
        rephrased_query: Some(query.into()),
        internet_search: false,
        goal_type: Some("default".into()),
        context: context.into(),
    }
}
/// Searcher._parse_task preserves first occurrence across rewritten query/memories.
pub fn task_embedding_texts(query: &mut String, goal: &ParsedTaskGoal) -> Vec<String> {
    if let Some(rephrased) = goal
        .rephrased_query
        .as_ref()
        .filter(|text| !text.is_empty())
    {
        *query = rephrased.clone();
    }
    if goal.memories.is_empty() {
        return vec![];
    }
    let mut seen = std::collections::HashSet::new();
    std::iter::once(&*query)
        .chain(goal.memories.iter())
        .filter(|text| seen.insert((*text).clone()))
        .cloned()
        .collect()
}
pub fn parse_fine_task(
    query: &str,
    context: &str,
    conversation: &[(String, String)],
    generate: impl FnOnce(&str) -> Result<String, String>,
) -> ParsedTaskGoal {
    let conversation = conversation
        .iter()
        .map(|(role, content)| format!("{role}: {content}"))
        .collect::<Vec<_>>()
        .join("\n");
    let pattern = regex::Regex::new(r"\$(task|context|conversation)").unwrap();
    // Substitute only template tokens, never recursively substitute user text.
    let template = include_str!("data/memos-task-parse-prompt.txt").replace("\r\n", "\n");
    let prompt = pattern.replace_all(
        &template,
        |captures: &regex::Captures<'_>| match &captures[1] {
            "task" => query.trim(),
            "context" => context,
            _ => &conversation,
        },
    );
    generate(&prompt)
        .and_then(|response| parse_task_response(&response, context))
        .unwrap_or_else(|_| parse_fast_task(query, context, false))
}
pub fn parse_task_response(response: &str, context: &str) -> Result<ParsedTaskGoal, String> {
    let start = response
        .find('{')
        .ok_or("task response has no JSON object")?;
    let mut text = response[start..].replace("```", "").trim().to_owned();
    if !text.ends_with('}') {
        text.push('}');
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| "invalid task response JSON")?;
    let object = value
        .as_object()
        .filter(|o| !o.is_empty())
        .ok_or("empty task response")?;
    let mut mapped = serde_json::Map::new();
    for field in ["memories", "keys", "tags"] {
        mapped.insert(
            field.into(),
            object.get(field).cloned().unwrap_or(json!([])),
        );
    }
    mapped.insert(
        "rephrased_query".into(),
        object
            .get("rephrased_instruction")
            .cloned()
            .unwrap_or(Value::Null),
    );
    mapped.insert(
        "internet_search".into(),
        object
            .get("internet_search")
            .cloned()
            .unwrap_or(json!(false)),
    );
    mapped.insert(
        "goal_type".into(),
        object.get("goal_type").cloned().unwrap_or(json!("default")),
    );
    mapped.insert("context".into(), json!(context));
    serde_json::from_value(Value::Object(mapped)).map_err(|_| "invalid task response fields".into())
}
pub trait StructuredGraphStore {
    fn ids_by_metadata(
        &self,
        filters: &Value,
        user_name: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<String>, String>;
    fn get_nodes(
        &self,
        ids: &[String],
        include_embedding: bool,
        user_name: Option<&str>,
    ) -> Result<Vec<Value>, String>;
}
pub fn retrieve(
    store: &dyn StructuredGraphStore,
    goal: &ParsedTaskGoal,
    memory_scope: &str,
    user_name: Option<&str>,
    include_embedding: bool,
    fast: bool,
) -> Result<Vec<TextualMemoryItem>, String> {
    let mut ids = std::collections::BTreeSet::new();
    let status = fast.then_some("activated");
    if !goal.keys.is_empty() {
        ids.extend(store.ids_by_metadata(&json!([{"field":"key","op":"in","value":goal.keys},{"field":"memory_type","op":"=","value":memory_scope}]),user_name,status)?);
    }
    if !goal.tags.is_empty() {
        ids.extend(store.ids_by_metadata(&json!([{"field":"tags","op":"contains","value":goal.tags},{"field":"memory_type","op":"=","value":memory_scope}]),user_name,status)?);
    }
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let nodes = store.get_nodes(
        &ids.into_iter().collect::<Vec<_>>(),
        include_embedding,
        user_name,
    )?;
    let mut output = Vec::new();
    for node in nodes {
        let key = node["metadata"]["key"].as_str();
        let key_match = key.is_some_and(|key| goal.keys.iter().any(|wanted| wanted == key));
        let tags = node["metadata"]["tags"]
            .as_array()
            .map(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .map(|tag| {
                        if fast {
                            tag.to_lowercase()
                        } else {
                            tag.to_owned()
                        }
                    })
                    .collect::<std::collections::HashSet<_>>()
            })
            .unwrap_or_default();
        let wanted = goal.tags.iter().collect::<std::collections::HashSet<_>>();
        let overlap = tags.iter().filter(|tag| wanted.contains(tag)).count();
        if key_match || overlap >= 2 {
            output.push(serde_json::from_value(node).map_err(|e| e.to_string())?);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fine_task_parser_matches_upstream_prompt_response_and_fallback() {
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-task-parser-reference.json"
        ))
        .unwrap();
        for case in reference["cases"].as_array().unwrap() {
            let goal = parse_fine_task(
                "  user $context question  ",
                "context $task",
                &[("user".into(), "hello".into())],
                |prompt| {
                    assert_eq!(prompt, case["prompt"].as_str().unwrap());
                    Ok(case["response"].as_str().unwrap().into())
                },
            );
            assert_eq!(serde_json::to_value(goal).unwrap(), case["expected"]);
        }
        let fallback = parse_fine_task("original", "ctx", &[], |_| Err("provider failed".into()));
        assert_eq!(fallback.memories, vec!["original"]);
        assert!(fallback.keys.is_empty());
        assert!(parse_task_response(r#"{"keys":42}"#, "ctx").is_err());
    }
    #[test]
    fn task_embedding_texts_preserve_upstream_rewrite_and_dedup_order() {
        let mut query = "original".to_owned();
        let mut goal = ParsedTaskGoal {
            rephrased_query: Some("rewritten".into()),
            memories: vec![
                "extra".into(),
                "rewritten".into(),
                "extra".into(),
                "".into(),
            ],
            ..Default::default()
        };
        assert_eq!(
            task_embedding_texts(&mut query, &goal),
            vec!["rewritten", "extra", ""]
        );
        assert_eq!(query, "rewritten");
        goal.memories.clear();
        goal.rephrased_query = Some("new".into());
        assert!(task_embedding_texts(&mut query, &goal).is_empty());
        assert_eq!(query, "new");
        goal.rephrased_query = Some(String::new());
        goal.memories = vec!["new".into()];
        assert_eq!(task_embedding_texts(&mut query, &goal), vec!["new"]);
    }
    #[test]
    fn fast_task_parser_reuses_upstream_tokenizer_reference() {
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-tokenizer-reference.json"
        ))
        .unwrap();
        for case in reference["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|case| case["use_jieba"] == true && case["use_stopwords"] == true)
        {
            let query = case["text"].as_str().unwrap();
            let parsed = parse_fast_task(query, "conversation context", true);
            assert_eq!(
                serde_json::to_value(&parsed.keys).unwrap(),
                case["expected"]
            );
            assert_eq!(parsed.tags, parsed.keys);
            assert_eq!(parsed.memories, vec![query]);
            assert_eq!(parsed.rephrased_query.as_deref(), Some(query));
            assert_eq!(parsed.goal_type.as_deref(), Some("default"));
            assert_eq!(parsed.context, "conversation context");
            assert!(!parsed.internet_search);
            let plain = parse_fast_task(query, "", false);
            assert!(plain.keys.is_empty() && plain.tags.is_empty());
            assert_eq!(plain.memories, parsed.memories);
        }
    }
    #[test]
    fn upstream_python_structured_reference() {
        struct Fixture {
            case: Value,
            calls: std::sync::Mutex<Vec<Value>>,
        }
        impl StructuredGraphStore for Fixture {
            fn ids_by_metadata(
                &self,
                filters: &Value,
                _: Option<&str>,
                status: Option<&str>,
            ) -> Result<Vec<String>, String> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(json!({"filters":filters,"status":status}));
                Ok(self.case["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|node| node["id"].as_str().unwrap().into())
                    .collect())
            }
            fn get_nodes(
                &self,
                ids: &[String],
                _: bool,
                _: Option<&str>,
            ) -> Result<Vec<Value>, String> {
                Ok(self.case["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|node| ids.iter().any(|id| node["id"] == *id))
                    .cloned()
                    .collect())
            }
        }
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-structured-recall-reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let store = Fixture {
                case: case.clone(),
                calls: std::sync::Mutex::new(vec![]),
            };
            let goal: ParsedTaskGoal = serde_json::from_value(case["goal"].clone()).unwrap();
            let result = retrieve(
                &store,
                &goal,
                "LongTermMemory",
                Some("cube"),
                false,
                case["fast"].as_bool().unwrap(),
            )
            .unwrap()
            .iter()
            .map(|item| json!({"id":item.id,"memory":item.memory}))
            .collect::<Vec<_>>();
            assert_eq!(serde_json::to_value(result).unwrap(), case["expected"]);
            assert_eq!(
                serde_json::to_value(&*store.calls.lock().unwrap()).unwrap(),
                case["calls"]
            );
        }
    }
    struct Store;
    impl StructuredGraphStore for Store {
        fn ids_by_metadata(
            &self,
            filters: &Value,
            _: Option<&str>,
            status: Option<&str>,
        ) -> Result<Vec<String>, String> {
            assert_eq!(filters[1]["value"], "LongTermMemory");
            assert_eq!(status, Some("activated"));
            Ok(vec!["00000000-0000-0000-0000-000000000001".into()])
        }
        fn get_nodes(&self, _: &[String], _: bool, _: Option<&str>) -> Result<Vec<Value>, String> {
            Ok(vec![
                json!({"id":"00000000-0000-0000-0000-000000000001","memory":"matched","metadata":{"key":"other","tags":["FLOWER","Garden","Garden"]}}),
            ])
        }
    }
    #[test]
    fn fast_graph_lowercases_node_tags_and_counts_distinct_overlap() {
        let goal = ParsedTaskGoal {
            tags: vec!["flower".into(), "garden".into()],
            ..Default::default()
        };
        assert_eq!(
            retrieve(&Store, &goal, "LongTermMemory", None, false, true)
                .unwrap()
                .len(),
            1
        );
        let goal = ParsedTaskGoal {
            tags: vec!["garden".into(), "garden".into()],
            ..Default::default()
        };
        assert!(
            retrieve(&Store, &goal, "LongTermMemory", None, false, true)
                .unwrap()
                .is_empty()
        );
    }
}
