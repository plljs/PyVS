//! MemOS naive textual extraction adapted from MemOS 2.0.33 (Apache-2.0).
use crate::memos::TextualMemoryItem;
use crate::{SideQueryError, SideQueryProvider};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceMessage {
    pub role: String,
    pub content: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// NaiveTextMemory.extract's single user prompt, including its upstream
/// examples and Python json.dumps ASCII escaping/spacing.
pub fn naive_extraction_prompt(messages: &[Value], current_time: &str) -> String {
    const INTRO: &str = r#"You are a memory extractor. Your task is to extract memories from the given messages.
* You will receive a list of messages, each with a role (user or assistant) and content.
* Your job is to extract the memories from these messages.
* Each memory should be a dictionary with the following keys:
    - "memory": The content of the memory (string). Rephrase the content if necessary.
    - "type": The type of memory (string), e.g., "procedure", "fact", "event", "opinion", etc.
* Current date and time is {current_time}.
* Only return the list of memories in JSON format.
* Do not include any other text or explanation.

## Example

### Input

[
    {"role": "user", "content": "I plan to visit Paris next week."},
    {"role": "assistant", "content": "Paris is a beautiful city with many attractions."},
    {"role": "user", "content": "I love the Eiffel Tower."},
    {"role": "assistant", "content": "The Eiffel Tower is a must-see landmark in Paris."}
]

### Output

[
    {"memory": "User plans to visit Paris next week.", "metadata": {"type": "event"}},
    {"memory": "User loves the Eiffel Tower.", "metadata": {"type": "opinion"}},
]
"#;
    format!(
        "{}\n## Query\n\n### Input\n\n{}\n\n### Output\n\n",
        INTRO.replace("{current_time}", current_time),
        python_json(&Value::Array(messages.to_vec()))
    )
}
fn python_json(value: &Value) -> String {
    match value {
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(python_json)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!(
                    "{}: {}",
                    python_json(&Value::String(key.clone())),
                    python_json(value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::String(value) => {
            let json = serde_json::to_string(value).unwrap();
            let mut ascii = String::new();
            for character in json.chars() {
                if character.is_ascii() && character != '\u{7f}' {
                    ascii.push(character);
                } else {
                    let mut buffer = [0; 2];
                    for unit in character.encode_utf16(&mut buffer) {
                        use std::fmt::Write;
                        write!(ascii, "\\u{:04x}", *unit).unwrap();
                    }
                }
            }
            ascii
        }
        _ => value.to_string(),
    }
}

/// Model errors and invalid JSON are returned to the caller, never treated as successful ingestion.
pub fn extract(
    messages: &[SourceMessage],
    current_time: &str,
    provider: &dyn SideQueryProvider,
) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    let system = format!(
        "You are a memory extractor. Extract memories from user and assistant messages. Each memory must contain a string memory and an object metadata with type (procedure, fact, event, opinion, etc.). Current date and time is {current_time}. Only return a JSON list; no explanation."
    );
    let user = serde_json::to_string(messages).map_err(parse_error)?;
    let response = provider.query(&system, &user)?;
    parse_extraction(&response)
}

fn parse_error(error: impl std::fmt::Display) -> SideQueryError {
    SideQueryError::ParseFailed {
        reason: error.to_string(),
    }
}

pub fn parse_extraction(response: &str) -> Result<Vec<TextualMemoryItem>, SideQueryError> {
    let values: Vec<Value> = serde_json::from_str(response).map_err(parse_error)?;
    values
        .into_iter()
        .map(|value| {
            let object = value
                .as_object()
                .ok_or_else(|| parse_error("memory must be an object"))?;
            let content = match object.get("memory") {
                None => "",
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| parse_error("memory must be a string"))?,
            };
            let mut item = TextualMemoryItem::new(content);
            if let Some(metadata) = object.get("metadata") {
                let metadata = metadata
                    .as_object()
                    .ok_or_else(|| parse_error("metadata must be an object"))?;
                for (key, value) in metadata {
                    item.metadata[key] = value.clone();
                }
            }
            Ok(item)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Model;
    impl SideQueryProvider for Model {
        fn query(&self, system: &str, user: &str) -> Result<String, SideQueryError> {
            assert!(system.contains("2026-10-11"));
            assert!(user.contains("上海"));
            Ok(r#"[{"memory":"User lives in 上海","metadata":{"type":"fact","sources":[{"role":"user"}]}}]"#.into())
        }
    }
    #[test]
    fn extraction_preserves_source_metadata_and_propagates_invalid_output() {
        let items = extract(
            &[SourceMessage {
                role: "user".into(),
                content: "我住在上海".into(),
                extra: Default::default(),
            }],
            "2026-10-11",
            &Model,
        )
        .unwrap();
        assert_eq!(items[0].metadata["sources"][0]["role"], "user");
        assert_eq!(items[0].metadata["version"], 1);
        assert!(parse_extraction("not json").is_err());
        assert!(parse_extraction(r#"[{"metadata":3}]"#).is_err());
        assert!(parse_extraction("[]").unwrap().is_empty());
        assert!(parse_extraction(r#"[{"memory":42}]"#).is_err());
        assert!(parse_extraction(r#"[{"memory":null}]"#).is_err());
    }
    #[test]
    fn naive_prompt_preserves_upstream_examples_and_ascii_json() {
        let prompt = naive_extraction_prompt(
            &[serde_json::json!({"role":"user","content":"上海 😀\nline"})],
            "2026-10-17T10:00:00",
        );
        assert!(prompt.contains("Current date and time is 2026-10-17T10:00:00."));
        assert!(prompt.contains("User loves the Eiffel Tower."));
        let input = prompt
            .split("## Query\n\n### Input\n\n")
            .nth(1)
            .unwrap()
            .split("\n\n### Output")
            .next()
            .unwrap();
        assert!(input.contains(r#"\u4e0a\u6d77 \ud83d\ude00\nline"#));
        assert!(input.contains(r#"": ""#));
        assert_eq!(
            serde_json::from_str::<Value>(input).unwrap(),
            serde_json::json!([{"role":"user","content":"上海 😀\nline"}])
        );
    }
}
