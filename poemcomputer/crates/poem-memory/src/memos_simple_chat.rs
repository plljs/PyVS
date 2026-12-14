//! SimpleStruct's two-stage chat windowing, with explicit token-counter injection.
//! `chat_chunker` belongs to StrategyStruct; SimpleStruct uses ten-message scenes
//! and then token windows with a fixed 200-token whole-message overlap.
use serde_json::{Value, json};
#[derive(Clone, Debug, PartialEq)]
pub struct ChatWindow {
    pub text: String,
    pub sources: Vec<Value>,
    pub start_idx: usize,
}
/// Input is the normalized list of scenes returned by coerce_scene_data.
/// Non-list scenes and non-text/unsupported-role messages are skipped upstream.
pub fn scene_groups(scenes: &Value) -> Result<Vec<Vec<Value>>, String> {
    let scenes = scenes
        .as_array()
        .ok_or("normalized chat scenes must be an array")?;
    let mut groups = Vec::new();
    for scene in scenes {
        let Some(messages) = scene.as_array() else {
            continue;
        };
        let filtered=messages.iter().filter_map(|message|{
            let fields=message.as_object()?;
            let role=fields.get("role").and_then(Value::as_str)?.trim().to_lowercase();
            if !matches!(role.as_str(),"user"|"assistant"|"system"){return None;}
            let content=fields.get("content")?.as_str()?;
            if content.is_empty(){return None;}
            Some(json!({"role":role,"content":content,"chat_time":fields.get("chat_time").cloned().unwrap_or(json!(""))}))
        }).collect::<Vec<_>>();
        let mut window = Vec::new();
        for (index, message) in filtered.iter().enumerate() {
            window.push(message.clone());
            if window.len() >= 10 {
                groups.push(window.clone());
                window = if index + 1 < filtered.len() {
                    window[window.len() - 2..].to_vec()
                } else {
                    Vec::new()
                };
            }
        }
        if !window.is_empty() {
            groups.push(window);
        }
    }
    Ok(groups)
}
/// Mirrors _iter_chat_windows, including oversized individual messages and its
/// start_idx assignment after overlap removal (not the retained source index).
pub fn windows_with_counter(
    messages: &[Value],
    configured_max: i64,
    max_tokens: Option<i64>,
    overlap: i64,
    count: &dyn Fn(&str) -> Result<usize, String>,
) -> Result<Vec<ChatWindow>, String> {
    let maximum = max_tokens
        .filter(|value| *value != 0)
        .unwrap_or(configured_max);
    let mut result = Vec::new();
    let mut lines = Vec::<String>::new();
    let mut sources = Vec::new();
    let mut start_idx = 0;
    let mut current = String::new();
    for (index, message) in messages.iter().enumerate() {
        let role = message["role"].as_str().unwrap_or("");
        let content = message["content"]
            .as_str()
            .ok_or("chat window content must be text")?;
        let time = message.get("chat_time").cloned().unwrap_or(Value::Null);
        let mut prefix = String::new();
        if !role.is_empty() && role.to_lowercase() != "mix" {
            prefix.push_str(role);
            prefix.push_str(": ");
        }
        if let Some(time) = time.as_str().filter(|time| !time.is_empty()) {
            prefix.push_str(&format!("[{time}]: "));
        }
        let line = format!("{prefix}{content}\n");
        let next_count = i64::try_from(count(&format!("{current}{line}"))?)
            .map_err(|_| "chat token count exceeds integer range")?;
        if next_count > maximum && !current.is_empty() {
            result.push(ChatWindow {
                text: lines.concat(),
                sources: sources.clone(),
                start_idx,
            });
            while !lines.is_empty()
                && i64::try_from(count(&lines.concat())?)
                    .map_err(|_| "chat token count exceeds integer range")?
                    > overlap
            {
                lines.remove(0);
                sources.remove(0);
            }
            start_idx = index;
        }
        lines.push(line);
        sources.push(
            json!({"type":"chat","index":index,"role":role,"chat_time":time,"content":content}),
        );
        current = lines.concat();
    }
    if !lines.is_empty() {
        result.push(ChatWindow {
            text: current,
            sources,
            start_idx,
        });
    }
    Ok(result)
}
/// gpt-4o-mini's upstream tiktoken encoder, with special strings treated ordinarily.
pub fn count_tokens(text: &str) -> Result<usize, String> {
    static ENCODER: std::sync::LazyLock<Result<tiktoken_rs::CoreBPE, String>> =
        std::sync::LazyLock::new(|| tiktoken_rs::o200k_base().map_err(|error| error.to_string()));
    Ok(ENCODER
        .as_ref()
        .map_err(Clone::clone)?
        .encode_ordinary(text)
        .len())
}
pub fn windows(
    messages: &[Value],
    configured_max: i64,
    max_tokens: Option<i64>,
    overlap: i64,
) -> Result<Vec<ChatWindow>, String> {
    windows_with_counter(messages, configured_max, max_tokens, overlap, &count_tokens)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ten_message_scene_overlap_and_filtering() {
        let scene = (0..19)
            .map(|i| json!({"role":" User ","content":i.to_string()}))
            .chain([
                json!({"role":"tool","content":"skip"}),
                json!({"role":"user","content":[{"type":"text","text":"skip"}]}),
                json!({"role":"user","content":""}),
            ])
            .collect::<Vec<_>>();
        let groups = scene_groups(&json!(["unsupported", scene])).unwrap();
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), [10, 10, 3]);
        assert_eq!(groups[1][0]["content"], "8");
        assert_eq!(groups[2][0]["content"], "16");
    }
    #[test]
    fn real_upstream_window_fixtures() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos_simple_chat/upstream.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let groups = scene_groups(&case["scenes"]).unwrap();
            assert_eq!(json!(groups), case["groups"]);
            let windows=groups.iter().map(|group|windows(group,case["maximum"].as_i64().unwrap(),None,200).unwrap().into_iter().map(|window|json!({"text":window.text,"sources":window.sources,"start_idx":window.start_idx})).collect::<Vec<_>>()).collect::<Vec<_>>();
            assert_eq!(json!(windows), case["windows"]);
        }
    }
    #[test]
    fn override_and_whole_message_overlap() {
        let messages = vec![
            json!({"role":"user","content":"aaa"}),
            json!({"role":"assistant","content":"bbb"}),
            json!({"role":"mix","content":"cccccccccccc"}),
        ];
        let actual =
            windows_with_counter(&messages, 100, Some(20), 12, &|text| Ok(text.len())).unwrap();
        assert_eq!(actual.len(), 3);
        assert_eq!(actual[1].sources.len(), 2);
        assert_eq!(actual[1].start_idx, 1);
        assert!(actual[2].text.ends_with("cccccccccccc\n"));
        assert_eq!(
            windows_with_counter(&messages, 100, Some(0), 200, &|text| Ok(text.len()))
                .unwrap()
                .len(),
            1
        );
    }
}
