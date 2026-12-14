//! Native multimodal TextContentParser; fine extraction belongs to parent role parser.
use crate::{memos::TextualMemoryItem, memos_scheduler::UserContext};
use serde_json::{Value, json};
pub fn source(message: &Value) -> Result<Value, String> {
    let text = message.get("text").cloned().unwrap_or_else(|| json!(""));
    crate::memos_item_metadata::source_message(
        json!({"type":"text","content":text,"lang":crate::memos_scene::detect_lang_value(&text)})
            .as_object()
            .expect("text source object"),
    )
}
pub(crate) fn python_text(value: &Value, nested: bool) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) => number.to_string(),
        Value::String(text) if !nested => text.clone(),
        Value::String(text) => {
            let quote = if text.contains('\'') && !text.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut output = quote.to_string();
            for character in text.chars() {
                match character {
                    '\\' => output.push_str("\\\\"),
                    '\n' => output.push_str("\\n"),
                    '\r' => output.push_str("\\r"),
                    '\t' => output.push_str("\\t"),
                    character if character == quote => {
                        output.push('\\');
                        output.push(character);
                    }
                    character if character.is_control() => {
                        output.push_str(&format!("\\x{:02x}", character as u32))
                    }
                    character => output.push(character),
                }
            }
            output.push(quote);
            output
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|value| python_text(value, true))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(values) => format!(
            "{{{}}}",
            values
                .iter()
                .map(|(key, value)| format!(
                    "{}: {}",
                    python_text(&json!(key), true),
                    python_text(value, true)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
pub fn parse_fast(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    parse_fast_with_embedding(message, info, context, true, embed)
}
pub fn parse_fast_with_embedding(
    message: &Value,
    info: &Value,
    context: Option<&UserContext>,
    need_embedding: bool,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<TextualMemoryItem>, String> {
    if !message.is_object() {
        return Ok(Vec::new());
    }
    let text = match message.get("text") {
        None | Some(Value::Null) => String::new(),
        Some(value) => python_text(value, false),
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let source = source(message)?;
    let mut information = info
        .as_object()
        .cloned()
        .ok_or("text parser info must be an object")?;
    let user = information.remove("user_id").unwrap_or_else(|| json!(""));
    let session = information
        .remove("session_id")
        .unwrap_or_else(|| json!(""));
    let vector = if need_embedding {
        let vectors = embed(&[text.to_owned()])?;
        if vectors.len() != 1
            || vectors[0].is_empty()
            || vectors[0].iter().any(|value| !value.is_finite())
        {
            return Err("text parser embedding must be one nonempty finite vector".into());
        }
        json!(vectors[0])
    } else {
        Value::Null
    };
    let key = text
        .split(['。', '！', '？', '!', '?', '\n'])
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_owned();
    let mut item = TextualMemoryItem::new(text);
    item.metadata = crate::memos_item_metadata::tree_metadata(json!({"user_id":user,"session_id":session,"memory_type":"LongTermMemory","status":"activated","tags":["mode:fast"],"key":key,"embedding":vector,"usage":[],"sources":[source],"background":"","confidence":0.99,"type":"fact","info":information,"manager_user_id":context.and_then(|context|context.manager_user_id.as_ref()),"project_id":context.and_then(|context|context.project_id.as_ref())}).as_object().expect("parser metadata object"))?;
    Ok(vec![item])
}
pub fn parse_fine() -> Vec<TextualMemoryItem> {
    Vec::new()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_embedding_input_and_metadata_preserve_scope_and_source() {
        let message = json!({"type":"text","text":"  用户喜欢茶。第二句  "});
        let info = json!({"user_id":"alice","session_id":"session","custom":"kept"});
        let result = parse_fast(&message, &info, None, &|texts| {
            assert_eq!(texts, &["用户喜欢茶。第二句".to_owned()]);
            Ok(vec![vec![1.0, 0.0]])
        })
        .unwrap();
        assert_eq!(result[0].memory, "用户喜欢茶。第二句");
        assert_eq!(result[0].metadata["key"], "用户喜欢茶");
        assert_eq!(result[0].metadata["user_id"], "alice");
        assert_eq!(result[0].metadata["sources"][0]["content"], message["text"]);
        assert_eq!(result[0].metadata["info"], json!({"custom":"kept"}));
        assert_eq!(info["user_id"], "alice");
        assert!(parse_fine().is_empty());
    }
    #[test]
    fn blank_and_embedding_failure_do_not_fabricate_items() {
        assert!(
            parse_fast(&json!({"text":" "}), &json!({}), None, &|_| panic!())
                .unwrap()
                .is_empty()
        );
        for vectors in [
            vec![],
            vec![vec![]],
            vec![vec![f64::NAN]],
            vec![vec![1.], vec![2.]],
        ] {
            assert!(
                parse_fast(&json!({"text":"hello"}), &json!({}), None, &|_| Ok(
                    vectors.clone()
                ))
                .is_err()
            );
        }
    }
}
#[cfg(test)]
mod coercion_tests {
    use super::*;
    #[test]
    fn python_scalar_and_container_text_matches_reference() {
        for (value, expected) in [
            (json!(7), "7"),
            (json!(true), "True"),
            (json!(["tea", null, false]), "['tea', None, False]"),
            (json!({"a":"tea","b":true}), "{'a': 'tea', 'b': True}"),
        ] {
            assert_eq!(python_text(&value, false), expected);
            assert!(
                parse_fast(&json!({"text":value}), &json!({}), None, &|_| panic!(
                    "invalid source must precede embedding"
                ))
                .is_err()
            );
        }
        for message in [json!({}), json!({"text":null}), json!("ignored")] {
            assert!(
                parse_fast(&message, &json!({}), None, &|_| panic!())
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(
            python_text(&json!(["can't", "a\nb"]), false),
            "[\"can't\", 'a\\nb']"
        );
    }
}

#[cfg(test)]
mod metadata_contract_tests {
    use super::*;
    #[test]
    fn text_and_string_parsers_keep_inherited_defaults() {
        let splitters =
            crate::memos_chunker::DocumentTextSplitters::from_environment(&Default::default())
                .unwrap();
        let embed = |texts: &[String]| Ok(texts.iter().map(|_| vec![1.]).collect());
        let mut items = parse_fast(&json!({"text":"tea"}), &json!({}), None, &embed).unwrap();
        items.extend(
            crate::memos_string_parser::parse_fast(
                &json!("coffee"),
                &json!({}),
                None,
                &splitters,
                &embed,
            )
            .unwrap(),
        );
        assert_eq!(items.len(), 2);
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-tree-metadata-defaults.json"
        ))
        .unwrap();
        for item in items {
            for key in fixture["defaults"].as_object().unwrap().keys() {
                assert!(item.metadata.get(key).is_some(), "missing {key}");
            }
            assert!(item.metadata["created_at"].is_string());
            assert_eq!(item.metadata["history"], json!([]));
            assert_eq!(item.metadata["tags"], json!(["mode:fast"]));
        }
    }
}
