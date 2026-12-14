//! Original MemoryReasoner candidate selection; model failures remain observable.
use crate::memos::TextualMemoryItem;
use serde_json::Value;

pub fn selected_ids(response: &str) -> Result<Vec<String>, String> {
    if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(response) {
        if let Some(selected) = object.get("selected_ids") {
            return serde_json::from_value(selected.clone())
                .map_err(|_| "reasoner selected_ids must be a text list".into());
        }
    }
    let pattern = regex::Regex::new(r"[a-f0-9\-]{36}").unwrap();
    Ok(pattern
        .find_iter(response)
        .map(|m| m.as_str().to_owned())
        .collect())
}
pub fn reason(
    query: &str,
    memories: &[TextualMemoryItem],
    generate: impl FnOnce(&str) -> Result<String, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    let details = memories
        .iter()
        .map(|m| {
            let key = m
                .metadata
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("None");
            format!("[{}] {key}: {}", m.id, m.memory)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let template = include_str!("data/memos-reason-prompt.txt").replace("\r\n", "\n");
    let pattern = regex::Regex::new(r"\$\{(task|detailed_memory_list)\}").unwrap();
    let prompt = pattern.replace_all(&template, |capture: &regex::Captures<'_>| {
        if &capture[1] == "task" {
            query
        } else {
            &details
        }
    });
    let response = generate(&prompt)?;
    let selected = selected_ids(&response)?
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    // Preserve original ranked order, not the model's selected ID order.
    Ok(memories
        .iter()
        .filter(|m| selected.contains(&m.id))
        .cloned()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_reasoner_prompt_and_selection() {
        let reference: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-reasoner-reference.json"
        ))
        .unwrap();
        let nodes: Vec<TextualMemoryItem> =
            serde_json::from_value(reference["nodes"].clone()).unwrap();
        for case in reference["cases"].as_array().unwrap() {
            let selected = reason("query $task", &nodes, |prompt| {
                assert_eq!(prompt, case["prompt"].as_str().unwrap());
                Ok(case["response"].as_str().unwrap().into())
            })
            .unwrap();
            assert_eq!(
                serde_json::to_value(selected.iter().map(|m| &m.id).collect::<Vec<_>>()).unwrap(),
                case["expected"]
            );
        }
        assert!(reason("query", &nodes, |_| Err("model failed".into())).is_err());
        assert!(selected_ids(r#"{"selected_ids":[{}]}"#).is_err());
    }
}
