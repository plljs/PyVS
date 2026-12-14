//! MemOS multimodal scene normalization, with caller-controlled local file access.
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
static FILE_EXTENSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\.(pdf|docx?|pptx?|xlsx?|txt|md|html?|json|csv|png|jpe?g|webp|wav|mp3|m4a)$")
        .unwrap()
});
static JSON_FENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)```(?:json)?\s*([\s\S]*?)```").unwrap());

/// Parse the upstream multimodal JSON response forms without logging content.
/// None distinguishes an invalid response from a valid empty object.
pub fn try_parse_json_result(response: &str) -> Option<Value> {
    let trimmed = response.trim();
    let unfenced = JSON_FENCE
        .captures(trimmed)
        .map(|captures| captures[1].to_owned())
        .unwrap_or_else(|| trimmed.replace("```", ""));
    let text = unfenced.trim();
    let start = text.find('{')?;
    let text = text[start..].trim();
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    if let Some(end) = text.rfind(['}', ']']) {
        if let Ok(value) = serde_json::from_str(&text[..=end]) {
            return Some(value);
        }
    }
    // Retain upstream's conservative cheap-close order. Do not invent data or
    // execute text; malformed nesting remains a parse failure.
    let mut closed = text.to_owned();
    let missing_braces = text
        .matches('{')
        .count()
        .saturating_sub(text.matches('}').count());
    closed.push_str(&"}".repeat(missing_braces));
    let missing_brackets = closed
        .matches('[')
        .count()
        .saturating_sub(closed.matches(']').count());
    closed.push_str(&"]".repeat(missing_brackets));
    match serde_json::from_str(&closed) {
        Ok(value) => Some(value),
        Err(error) if error.to_string().contains("invalid escape") => {
            serde_json::from_str(&text.replace('\\', "\\\\")).ok()
        }
        Err(_) => None,
    }
}
/// Upstream-compatible empty-object fallback; ingestion should use the Option
/// API when a parse failure must not be interpreted as successful empty data.
pub fn parse_json_result(response: &str) -> Value {
    try_parse_json_result(response).unwrap_or_else(|| json!({}))
}
static LANGUAGE_FILTERS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (r"(?i)\b(user|assistant|query|answer)\s*:", ""),
        (
            r"(?i)\[\s*\d{1,2}:\d{2}\s*(?:AM|PM)\s+on\s+\d{2}\s+[A-Za-z]+\s*,\s*\d{4}\s*\]",
            "",
        ),
        (r"\[[\d\-:\s]+\]", ""),
        (r#"https?://[^\s<>"{}|\\^`\[\]]+"#, ""),
        (
            r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
            " ",
        ),
        (
            r#"(?i)\b[a-z_]*id\b\s*[:=]\s*(".*?"|'.*?'|[a-z0-9_\-]+)"#,
            " ",
        ),
        (
            r#"(?i)\b[a-z_]*_id\b\s*[:=]\s*(".*?"|'.*?'|[a-z0-9_\-]+)"#,
            " ",
        ),
        (
            r"(?i)\b(text|type|image_url|imageurl|url|file|file_id|image_id|file_data)\b",
            "",
        ),
    ]
    .into_iter()
    .map(|(pattern, replacement)| (Regex::new(pattern).unwrap(), replacement))
    .collect()
});
static DECIMAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Nd}$").unwrap());

/// MemOS's Chinese/English prompt selector, excluding transport/schema noise.
pub fn detect_lang(text: &str) -> &'static str {
    let mut cleaned = text.to_owned();
    for (pattern, replacement) in LANGUAGE_FILTERS.iter() {
        cleaned = pattern.replace_all(&cleaned, *replacement).into_owned();
    }
    let chinese = cleaned
        .chars()
        .filter(|c| {
            matches!(*c as u32,
        0x4e00..=0x9fff | 0x3400..=0x4dbf | 0x20000..=0x2a6df |
        0x2a700..=0x2b73f | 0x2b740..=0x2b81f | 0x2b820..=0x2ceaf | 0xf900..=0xfaff)
        })
        .count();
    // Python \w includes letters/numbers/underscore, but excludes combining
    // marks. Decimal digits are then removed separately by its \d filter.
    let denominator = cleaned
        .chars()
        .filter(|c| (*c == '_' || c.is_alphanumeric()) && !DECIMAL.is_match(&c.to_string()))
        .count();
    if denominator > 0 && chinese as f64 / denominator as f64 > 0.3 {
        "zh"
    } else {
        "en"
    }
}
pub fn detect_lang_value(text: &Value) -> &'static str {
    text.as_str().map(detect_lang).unwrap_or("en")
}

/// The application adapter must authorize access before checking or parsing a
/// local path. None means no local file; errors propagate instead of losing it.
pub trait SceneFileParser {
    fn parse_local_if_present(&self, path: &str) -> Result<Option<String>, String>;
}
pub fn is_message_list(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items.iter().all(|item| {
            item.as_object()
                .is_some_and(|object| object.contains_key("role") && object.contains_key("content"))
        })
    })
}
pub fn extract_role(message: &Value) -> Value {
    message.get("role").cloned().unwrap_or(json!(""))
}
fn nonempty(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64() != Some(0.0),
    }
}
fn filename(path: &str) -> String {
    let value = path.rsplit(['/', '\\']).next().unwrap_or("");
    if value.is_empty() {
        "document".into()
    } else {
        value.into()
    }
}
/// Normalize supported string/message/content-part arrays. The timestamp is
/// supplied explicitly so callers can use their session clock and tests replay.
pub fn coerce_scene_data(
    scene: &Value,
    scene_type: &str,
    chat_time: &str,
    parser: &dyn SceneFileParser,
) -> Result<Vec<Value>, String> {
    if scene.is_null() {
        return Ok(vec![]);
    }
    let items = scene.as_array().ok_or("scene data must be an array")?;
    if items.is_empty() {
        return Ok(vec![]);
    }
    if scene_type != "doc" {
        let mut output = Vec::new();
        for item in items {
            if !nonempty(item) {
                continue;
            }
            let mut item = item.clone();
            if is_message_list(&item) {
                let messages = item.as_array_mut().unwrap();
                let existing = messages
                    .iter()
                    .find_map(|m| m.as_object().unwrap().get("chat_time").cloned());
                let timestamp = existing
                    .filter(|value| !value.is_null())
                    .unwrap_or(json!(chat_time));
                for message in messages {
                    message
                        .as_object_mut()
                        .unwrap()
                        .entry("chat_time")
                        .or_insert(timestamp.clone());
                }
            } else if !item.is_string() && !item.is_array() {
                return Err("unsupported scene group; expected text or message array".into());
            }
            output.push(item);
        }
        return Ok(output);
    }
    let mut output = Vec::new();
    for item in items {
        // Already-normalized content parts are retained, repairing upstream's
        // fallback stringification despite its documented passthrough contract.
        if item.is_array() {
            output.push(item.clone());
            continue;
        }
        if item.is_null() {
            continue;
        }
        let text = item
            .as_str()
            .ok_or("document item must be text or content-part array")?
            .trim();
        if text.is_empty() {
            continue;
        }
        if let Some(content) = parser.parse_local_if_present(text)? {
            output.push(
                json!([{"type":"file","file":{"filename":filename(text),"file_data":content}}]),
            );
            continue;
        }
        let remote = text.split_once(':').filter(|(scheme, _)| {
            matches!(
                scheme.to_ascii_lowercase().as_str(),
                "http" | "https" | "oss" | "s3" | "gs" | "cos"
            )
        });
        if remote.is_some() || text.contains(['/', '\\']) || FILE_EXTENSION.is_match(text) {
            let path = if let Some((_, after_scheme)) = remote {
                let after_authority = after_scheme
                    .strip_prefix("//")
                    .and_then(|v| v.find('/').map(|i| &v[i..]))
                    .unwrap_or("");
                after_authority.split(['?', '#']).next().unwrap_or("")
            } else {
                text
            };
            output
                .push(json!([{"type":"file","file":{"filename":filename(path),"file_data":text}}]));
        } else {
            output.push(json!([{"type":"text","text":text}]));
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_model_json_upstream_reference() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-json-result-golden.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(
                parse_json_result(case["text"].as_str().unwrap()),
                case["result"],
                "case: {case}"
            );
        }
    }
    #[test]
    fn memos_model_json_response_formats_and_failure_visibility() {
        for text in [
            "{\"a\":1}",
            "```json\n{\"a\":1}\n```",
            "explanation {\"a\":1} trailing",
            "{\"a\":1",
        ] {
            assert_eq!(parse_json_result(text), json!({"a":1}));
        }
        assert_eq!(
            parse_json_result(r#"{"path":"C:\q"}"#),
            json!({"path":r"C:\q"})
        );
        assert_eq!(try_parse_json_result("{}"), Some(json!({})));
        assert_eq!(try_parse_json_result("no object here"), None);
        assert_eq!(parse_json_result("no object here"), json!({}));
        assert!(try_parse_json_result("{\"items\":[1,2").is_none());
        assert!(try_parse_json_result("{\"a\":NaN}").is_none());
    }
    #[test]
    fn memos_language_upstream_reference_cases() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/memos-language-golden.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            assert_eq!(
                detect_lang(case["text"].as_str().unwrap()),
                case["language"].as_str().unwrap(),
                "case: {case}"
            );
        }
    }
    #[test]
    fn memos_language_selection_removes_transport_noise() {
        assert_eq!(
            detect_lang(
                "user: [11:32 AM on 04 March, 2026] 中文 https://example.com/a/very/long/path"
            ),
            "zh"
        );
        assert_eq!(
            detect_lang("image_id='long_opaque_identifier' file_data 中文"),
            "zh"
        );
        assert_eq!(detect_lang("中文abcdefgh"), "en");
        assert_eq!(detect_lang("中文abcd"), "zh");
        assert_eq!(detect_lang("中文文abcdefg"), "en");
        assert_eq!(detect_lang("[2025-01-01 10:00] 12345"), "en");
        assert_eq!(detect_lang("𠀀𠀁"), "zh");
        assert_eq!(detect_lang_value(&json!({"text":"中文"})), "en");
    }
    struct Parser;
    impl SceneFileParser for Parser {
        fn parse_local_if_present(&self, path: &str) -> Result<Option<String>, String> {
            match path {
                "local.md" => Ok(Some("# Parsed".into())),
                "denied.txt" => Err("file access denied".into()),
                _ => Ok(None),
            }
        }
    }
    #[test]
    fn memos_scene_document_and_chat_normalization() {
        let scene = json!([
            " text ",
            "local.md",
            "https://example.com/file.pdf?download=1",
            "C:\\docs\\missing.txt",
            "",
            null
        ]);
        let result = coerce_scene_data(&scene, "doc", "now", &Parser).unwrap();
        assert_eq!(
            result,
            vec![
                json!([{"type":"text","text":"text"}]),
                json!([{"type":"file","file":{"filename":"local.md","file_data":"# Parsed"}}]),
                json!([{"type":"file","file":{"filename":"file.pdf","file_data":"https://example.com/file.pdf?download=1"}}]),
                json!([{"type":"file","file":{"filename":"missing.txt","file_data":"C:\\docs\\missing.txt"}}])
            ]
        );
        assert!(coerce_scene_data(&json!(["denied.txt"]), "doc", "now", &Parser).is_err());
        let input = json!([[{"role":"user","content":"a","chat_time":"earlier"},{"role":"assistant","content":"b"}],"text",[{"type":"text","text":"part"}],[]]);
        let result = coerce_scene_data(&input, "chat", "now", &Parser).unwrap();
        assert_eq!(result[0][1]["chat_time"], "earlier");
        assert!(input[0][1].get("chat_time").is_none());
        assert_eq!(result.len(), 3);
        let result = coerce_scene_data(
            &json!([[{"role":"user","content":"x"}]]),
            "chat",
            "now",
            &Parser,
        )
        .unwrap();
        assert_eq!(result[0][0]["chat_time"], "now");
        assert_eq!(
            coerce_scene_data(
                &json!([[{"type":"image_url","image_url":{"url":"https://example.com/a.png"}}]]),
                "doc",
                "now",
                &Parser
            )
            .unwrap()[0][0]["type"],
            "image_url"
        );
    }
}
