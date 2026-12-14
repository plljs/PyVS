//! Native OpenAILLM request/response semantics from MemOS llms/openai.py.
//! HTTP, streaming and distributed rate limiting are separate execution layers.
use poem_config::memos_llm::{BaseLlmConfig, OpenAiConfig};
use serde_json::{Value, json};

pub fn remove_thinking_tags(text: &str) -> String {
    static TAGS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    TAGS.get_or_init(|| regex::Regex::new(r"(?s)^<think>.*?</think>\s*").unwrap())
        .replace(text, "")
        .trim()
        .into()
}
#[derive(Default, Clone)]
pub struct Overrides {
    pub model: Option<String>,
    pub temperature: Option<f64>,
    pub max_tokens: Option<i64>,
    pub top_p: Option<f64>,
    /// Provider-neutral top-k override.  HFLLM accepts ``top_k`` as a
    /// per-request generation kwarg; keeping it here lets the native path
    /// preserve that contract without exposing provider internals elsewhere.
    pub top_k: Option<i64>,
    pub extra_body: Option<Value>,
    pub enable_thinking: Option<bool>,
    pub tools: Option<Value>,
}
/// Return the actual HTTP body: SDK extra_body fields are flattened and may
/// override ordinary request fields, matching the upstream SDK contract.
pub fn request_body(
    common: &BaseLlmConfig,
    provider: &OpenAiConfig,
    messages: &Value,
    overrides: &Overrides,
) -> Result<Value, String> {
    if messages.as_array().is_none_or(Vec::is_empty) {
        return Err("completion messages must be a nonempty list".into());
    }
    let temperature = overrides.temperature.unwrap_or(common.temperature);
    let top_p = overrides.top_p.unwrap_or(common.top_p);
    let max_tokens = overrides.max_tokens.unwrap_or(common.max_tokens);
    let model = overrides
        .model
        .as_deref()
        .unwrap_or(&common.model_name_or_path);
    if model.trim().is_empty() || max_tokens <= 0 || !temperature.is_finite() || !top_p.is_finite()
    {
        return Err("invalid completion parameters".into());
    }
    let mut body = json!({"model":model,"messages":messages,"temperature":temperature,"max_tokens":max_tokens,"top_p":top_p});
    if let Some(tools) = &overrides.tools {
        if !tools.is_array() {
            return Err("completion tools must be a list".into());
        }
        body["tools"] = tools.clone();
    }
    let extra = overrides
        .extra_body
        .as_ref()
        .unwrap_or(&provider.extra_body);
    if !extra.is_null() {
        body.as_object_mut().unwrap().extend(
            extra
                .as_object()
                .ok_or("completion extra body must be an object")?
                .clone(),
        );
    }
    if let Some(thinking) = overrides.enable_thinking.or(provider.enable_thinking) {
        body["enable_thinking"] = json!(thinking);
    }
    Ok(body)
}

#[derive(Debug, PartialEq)]
pub enum Completion {
    Text(String),
    ToolCalls(Vec<Value>),
}
pub fn parse_response(response: &Value, remove_think_prefix: bool) -> Result<Completion, String> {
    let choices = response["choices"]
        .as_array()
        .ok_or("completion choices missing")?;
    if choices.is_empty() {
        return Ok(Completion::Text(String::new()));
    }
    let message = choices[0]["message"]
        .as_object()
        .ok_or("completion message missing")?;
    if let Some(calls) = message.get("tool_calls").filter(|value| !value.is_null()) {
        let calls = calls
            .as_array()
            .ok_or("completion tool_calls must be a list")?;
        if !calls.is_empty() {
            let calls = calls
                .iter()
                .map(|call| {
                    let id = call["id"].as_str().ok_or("tool call ID missing")?;
                    let name = call["function"]["name"]
                        .as_str()
                        .ok_or("tool function name missing")?;
                    let arguments: Value = serde_json::from_str(
                        call["function"]["arguments"]
                            .as_str()
                            .ok_or("tool arguments missing")?,
                    )
                    .map_err(|_| "tool arguments invalid JSON")?;
                    Ok(json!({"tool_call_id":id,"function_name":name,"arguments":arguments}))
                })
                .collect::<Result<Vec<_>, String>>()?;
            return Ok(Completion::ToolCalls(calls));
        }
    }
    let content = match message.get("content") {
        None | Some(Value::Null) => "",
        Some(value) => value.as_str().ok_or("completion content must be text")?,
    };
    if remove_think_prefix {
        return Ok(Completion::Text(remove_thinking_tags(content)));
    }
    let reasoning = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(Completion::Text(if reasoning.is_empty() {
        content.into()
    } else {
        format!("<think>{reasoning}</think>{content}")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_thinking_regex_contract() {
        assert_eq!(
            remove_thinking_tags("<think>a\nb</think> \n answer "),
            "answer"
        );
        assert_eq!(
            remove_thinking_tags("  <think>a</think>answer"),
            "<think>a</think>answer"
        );
        assert_eq!(
            remove_thinking_tags("<think>unfinished"),
            "<think>unfinished"
        );
        assert_eq!(
            remove_thinking_tags("<think>first</think><think>second</think>answer"),
            "<think>second</think>answer"
        );
    }
    #[test]
    fn response_reasoning_tool_precedence_and_validation() {
        let mut response = json!({"choices":[{"message":{"content":"<think>hidden</think> answer","reasoning_content":"external"}}]});
        assert_eq!(
            parse_response(&response, true).unwrap(),
            Completion::Text("answer".into())
        );
        assert_eq!(
            parse_response(&response, false).unwrap(),
            Completion::Text("<think>external</think><think>hidden</think> answer".into())
        );
        response["choices"][0]["message"]["tool_calls"] =
            json!([{"id":"call","function":{"name":"search","arguments":"{\"q\":\"中文\"}"}}]);
        assert_eq!(
            parse_response(&response, true).unwrap(),
            Completion::ToolCalls(vec![
                json!({"tool_call_id":"call","function_name":"search","arguments":{"q":"中文"}})
            ])
        );
        response["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] = json!("bad");
        assert!(parse_response(&response, false).is_err());
        assert_eq!(
            parse_response(&json!({"choices":[]}), false).unwrap(),
            Completion::Text("".into())
        );
    }
    #[test]
    fn request_overrides_extra_body_and_thinking_precedence() {
        let common: BaseLlmConfig =
            serde_json::from_value(json!({"model_name_or_path":"primary"})).unwrap();
        let provider:OpenAiConfig=serde_json::from_value(json!({"api_key":"key","api_base":"https://example.org/v1","rate_limit":{},"extra_body":{"vendor":"x","enable_thinking":true},"enable_thinking":false})).unwrap();
        let body = request_body(
            &common,
            &provider,
            &json!([{"role":"user","content":"hello"}]),
            &Overrides {
                max_tokens: Some(123),
                temperature: Some(0.25),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(body["max_tokens"], 123);
        assert_eq!(body["temperature"], 0.25);
        assert_eq!(body["enable_thinking"], false);
        assert_eq!(body["vendor"], "x");
        assert!(body.get("extra_body").is_none());
    }
}
