//! Native preference extractor message formatting and basic information.
use serde_json::Value;
fn display(value: &Value) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(display).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(items) => format!(
            "{{{}}}",
            items
                .iter()
                .map(|(key, value)| format!(
                    "{}: {}",
                    serde_json::to_string(key).unwrap(),
                    display(value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => serde_json::to_string(value).unwrap(),
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
        Value::Number(v) => v.as_f64() != Some(0.0),
    }
}
pub fn convert_messages_to_string(messages: &[Value]) -> Result<String, String> {
    let mut lines = Vec::new();
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .ok_or("preference message requires a string role")?;
        let content = message
            .get("content")
            .map(|v| {
                v.as_str()
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_else(|| display(v))
            })
            .unwrap_or_default();
        match role {
            "user" if !content.is_empty() => lines.push(format!("User: {content}")),
            "assistant" => {
                let tools = message
                    .get("tool_calls")
                    .filter(|v| truthy(v))
                    .map(|v| format!("[tool_calls]: {}", display(v)))
                    .unwrap_or_default();
                if !content.is_empty() || !tools.is_empty() {
                    lines.push(format!("Assistant: {content} {tools}").trim().to_owned());
                }
            }
            "tool" => {
                let id = message
                    .get("tool_call_id")
                    .filter(|v| truthy(v))
                    .map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| display(v)));
                let line = match id {
                    Some(id) => format!("Tool: {content} [tool_call_id]: {id}"),
                    None => format!("Tool: {content}"),
                };
                lines.push(line.trim().to_owned());
            }
            _ => {}
        }
    }
    Ok(lines.join("\n").trim().to_owned())
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct PreferenceBasicInfo {
    pub dialog_id: String,
    pub original_text: String,
    pub created_at: String,
}
pub fn extract_basic_info(
    messages: &[Value],
    created_at: &str,
) -> Result<PreferenceBasicInfo, String> {
    let normalized = created_at.replacen(' ', "T", 1);
    if chrono::DateTime::parse_from_rfc3339(&normalized).is_err()
        && chrono::NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%dT%H:%M:%S%.f").is_err()
    {
        return Err("invalid preference creation timestamp".into());
    }
    Ok(PreferenceBasicInfo {
        dialog_id: uuid::Uuid::new_v4().to_string(),
        original_text: convert_messages_to_string(messages)?,
        created_at: created_at.into(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn memos_preference_messages_preserve_tools_and_attachments() {
        let messages = vec![
            json!({"role":"system","content":"hidden"}),
            json!({"role":"user","content":" 中文 "}),
            json!({"role":"assistant","content":"","tool_calls":[{"id":"call"}]}),
            json!({"role":"tool","content":"result","tool_call_id":"call"}),
            json!({"role":"user","content":["image",null]}),
        ];
        let text = convert_messages_to_string(&messages).unwrap();
        assert_eq!(
            text,
            "User: 中文\nAssistant:  [tool_calls]: [{\"id\": \"call\"}]\nTool: result [tool_call_id]: call\nUser: [\"image\", null]"
        );
        let first = extract_basic_info(&messages, "2026-10-12T10:00:00").unwrap();
        let second = extract_basic_info(&messages, "2026-10-12T10:00:00").unwrap();
        assert_ne!(first.dialog_id, second.dialog_id);
        assert_eq!(first.original_text, text);
        assert!(extract_basic_info(&messages, "bad").is_err());
    }
}
