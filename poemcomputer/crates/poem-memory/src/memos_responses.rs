//! Native MemOS Responses request and response semantics.
use crate::memos_openai::{Completion, Overrides, remove_thinking_tags};
use poem_config::memos_llm::{BaseLlmConfig, ResponsesConfig};
use serde_json::{Value, json};
pub fn request_body(
    common: &BaseLlmConfig,
    provider: &ResponsesConfig,
    messages: &Value,
    overrides: &Overrides,
) -> Result<Value, String> {
    if messages.as_array().is_none_or(Vec::is_empty) {
        return Err("Responses input must be a nonempty list".into());
    }
    let temperature = overrides.temperature.unwrap_or(common.temperature);
    let top_p = overrides.top_p.unwrap_or(common.top_p);
    let tokens = overrides.max_tokens.unwrap_or(common.max_tokens);
    let model = overrides
        .model
        .as_deref()
        .unwrap_or(&common.model_name_or_path);
    if model.trim().is_empty() || tokens <= 0 || !temperature.is_finite() || !top_p.is_finite() {
        return Err("invalid Responses parameters".into());
    }
    let input = convert_input(messages)?;
    let mut body = json!({"model":model,"input":input,"temperature":temperature,"top_p":top_p,"max_output_tokens":tokens});
    if provider.enable_thinking {
        body["reasoning"] = json!({"effort":"low","summary":"auto"});
    }
    if let Some(tools) = &overrides.tools {
        if !tools.is_array() {
            return Err("Responses tools must be a list".into());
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
                .ok_or("Responses extra body must be an object")?
                .clone(),
        );
    }
    if let Some(tools) = body.get("tools").filter(|tools| !tools.is_null()) {
        body["tools"] = convert_tools(tools)?;
    }
    Ok(body)
}
/// Flatten chat function definitions while preserving Responses-native tools.
pub fn convert_tools(tools: &Value) -> Result<Value, String> {
    let mut output = Vec::new();
    for tool in tools.as_array().ok_or("Responses tools must be a list")? {
        let mut tool = tool
            .as_object()
            .cloned()
            .ok_or("Responses tool must be an object")?;
        let kind = tool
            .get("type")
            .and_then(Value::as_str)
            .ok_or("Responses tool type missing")?
            .to_owned();
        if kind == "function" {
            if let Some(function) = tool.remove("function") {
                let function = function
                    .as_object()
                    .ok_or("Responses function definition must be an object")?;
                for (key, value) in function {
                    if tool.contains_key(key) {
                        return Err("Responses function has conflicting fields".into());
                    }
                    tool.insert(key.clone(), value.clone());
                }
            }
            if tool
                .get("name")
                .and_then(Value::as_str)
                .is_none_or(|name| name.trim().is_empty())
            {
                return Err("Responses function name missing".into());
            }
            if tool
                .get("description")
                .is_some_and(|value| !value.is_string())
            {
                return Err("Responses function description must be text".into());
            }
            if tool
                .get("parameters")
                .is_some_and(|value| !value.is_object())
            {
                return Err("Responses function parameters must be an object".into());
            }
            if tool
                .get("strict")
                .is_some_and(|value| !value.is_null() && !value.is_boolean())
            {
                return Err("Responses function strict must be boolean".into());
            }
        }
        output.push(Value::Object(tool));
    }
    Ok(Value::Array(output))
}
/// Convert canonical chat parts into Responses input without mutating stored history.
pub fn convert_input(messages: &Value) -> Result<Value, String> {
    let mut output = Vec::new();
    for message in messages
        .as_array()
        .ok_or("Responses input must be a list")?
    {
        let mut message = message.clone();
        if message.get("type").is_some() && message.get("role").is_none() {
            output.push(message);
            continue;
        }
        let role = message["role"]
            .as_str()
            .ok_or("Responses message role missing")?
            .to_owned();
        if role == "tool" {
            output.push(json!({"type":"function_call_output","call_id":message["tool_call_id"].as_str().ok_or("Responses tool result ID missing")?,"output":message["content"].as_str().ok_or("Responses tool result must be text")?}));
            continue;
        }
        if let Some(parts) = message["content"].as_array() {
            let mut converted = Vec::new();
            for part in parts {
                match part["type"].as_str(){
            Some("text")=>converted.push(json!({"type":if role=="assistant"{"output_text"}else{"input_text"},"text":part["text"].as_str().ok_or("Responses text part missing")?})),
            Some("image_url")=>{let source=crate::memos_image_reader::source(part)?;let url=source["url"].as_str().ok_or("Responses image URL missing")?;if url.starts_with("data:"){crate::memos_image_reader::validate_data_url(url)?;}else{let parsed=url::Url::parse(url).map_err(|_|"invalid Responses image URL")?;if !matches!(parsed.scheme(),"http"|"https")||!parsed.username().is_empty()||parsed.password().is_some(){return Err("unsupported Responses image URL".into());}}converted.push(json!({"type":"input_image","image_url":url,"detail":source["detail"]}));},
            Some("input_text"|"output_text"|"input_image"|"input_file")=>converted.push(part.clone()),
            _=>return Err("unsupported Responses content part".into()),
        }
            }
            message["content"] = Value::Array(converted);
        }
        let calls = message
            .as_object_mut()
            .ok_or("Responses message must be an object")?
            .remove("tool_calls");
        if !message["content"].is_null() {
            output.push(message);
        }
        if let Some(calls) = calls {
            for call in calls
                .as_array()
                .ok_or("Responses tool calls must be a list")?
            {
                output.push(json!({"type":"function_call","call_id":call["id"].as_str().ok_or("Responses tool ID missing")?,"name":call["function"]["name"].as_str().ok_or("Responses tool name missing")?,"arguments":call["function"]["arguments"].as_str().ok_or("Responses tool arguments must be text")?}));
            }
        }
    }
    Ok(Value::Array(output))
}
pub fn parse_response(response: &Value, remove_think: bool) -> Result<Completion, String> {
    if response.get("error").is_some_and(|value| !value.is_null())
        || matches!(
            response["status"].as_str(),
            Some("failed" | "incomplete" | "cancelled")
        )
    {
        return Err("Responses request failed or incomplete".into());
    }
    let output = response["output"]
        .as_array()
        .ok_or("Responses output missing")?;
    let mut calls = Vec::new();
    let mut text = String::new();
    let mut reasoning = None;
    for item in output {
        match item["type"].as_str() {
            Some("function_call") => {
                let arguments: Value = serde_json::from_str(
                    item["arguments"]
                        .as_str()
                        .ok_or("Responses tool arguments missing")?,
                )
                .map_err(|_| "Responses tool arguments invalid JSON")?;
                calls.push(json!({"tool_call_id":item["call_id"].as_str().ok_or("Responses tool call ID missing")?,"function_name":item["name"].as_str().ok_or("Responses tool name missing")?,"arguments":arguments}));
            }
            Some("message") => {
                for part in item["content"]
                    .as_array()
                    .ok_or("Responses message content missing")?
                {
                    if part["type"] == "output_text" {
                        text.push_str(part["text"].as_str().ok_or("Responses text missing")?);
                    }
                }
            }
            Some("reasoning") if reasoning.is_none() => {
                let summary = item["summary"]
                    .as_array()
                    .ok_or("Responses reasoning summary missing")?;
                reasoning = Some(
                    summary
                        .first()
                        .map(|part| {
                            part["text"]
                                .as_str()
                                .ok_or("Responses summary must be text")
                        })
                        .transpose()?
                        .unwrap_or("")
                        .to_owned(),
                );
            }
            _ => {}
        }
    }
    if !calls.is_empty() {
        return Ok(Completion::ToolCalls(calls));
    }
    if remove_think {
        return Ok(Completion::Text(remove_thinking_tags(&text)));
    }
    if let Some(reasoning) = reasoning.filter(|value| !value.is_empty()) {
        text = format!("<think>{reasoning}</think>{text}");
    }
    Ok(Completion::Text(text))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_and_output_contract() {
        let config=poem_config::memos_llm::LlmConfigFactory::parse(&json!({"backend":"openai_new","config":{"model_name_or_path":"model","api_key":"key","enable_thinking":true,"extra_body":{"vendor":true}}}),&Default::default()).unwrap();
        let poem_config::memos_llm::ProviderConfig::Responses(provider) = &config.provider else {
            panic!()
        };
        let body = request_body(
            &config.common,
            provider,
            &json!([{"role":"user","content":"hi"}]),
            &Default::default(),
        )
        .unwrap();
        assert_eq!(body["max_output_tokens"], 8192);
        assert_eq!(body["reasoning"], json!({"effort":"low","summary":"auto"}));
        assert_eq!(body["vendor"], true);
        let response = json!({"status":"completed","output":[{"type":"reasoning","summary":[{"text":"思考"}]},{"type":"message","content":[{"type":"output_text","text":"回答"}]}]});
        assert_eq!(
            parse_response(&response, false).unwrap(),
            Completion::Text("<think>思考</think>回答".into())
        );
        assert_eq!(
            parse_response(&response, true).unwrap(),
            Completion::Text("回答".into())
        );
        assert_eq!(
            parse_response(&json!({"output":[]}), false).unwrap(),
            Completion::Text(String::new())
        );
    }
    #[test]
    fn tool_calls_and_incomplete_errors() {
        let response = json!({"output":[{"type":"function_call","call_id":"call1","name":"tool","arguments":"{\"x\":1}"}]});
        assert_eq!(
            parse_response(&response, false).unwrap(),
            Completion::ToolCalls(vec![
                json!({"tool_call_id":"call1","function_name":"tool","arguments":{"x":1}})
            ])
        );
        assert!(parse_response(&json!({"status":"incomplete","output":[]}), false).is_err());
        assert!(
            parse_response(
                &json!({"output":[{"type":"function_call","arguments":"invalid"}]}),
                false
            )
            .is_err()
        );
    }
}
/// Responses events complete on response.completed, not Chat Completions [DONE].
pub struct StreamState {
    remove_thinking: bool,
    reasoning_open: bool,
    done: bool,
}
impl StreamState {
    pub fn new(remove_thinking: bool) -> Self {
        Self {
            remove_thinking,
            reasoning_open: false,
            done: false,
        }
    }
    pub fn done(&self) -> bool {
        self.done
    }
    pub fn push(&mut self, event: &str) -> Result<Vec<String>, String> {
        if self.done {
            return Err("Responses event after completion".into());
        }
        let event: Value =
            serde_json::from_str(event).map_err(|_| "invalid Responses stream JSON")?;
        let kind = event["type"]
            .as_str()
            .ok_or("Responses event type missing")?;
        match kind {
            "error" | "response.failed" | "response.incomplete" => {
                Err("Responses stream failed or incomplete".into())
            }
            "response.completed" => {
                if event["response"]["status"] != "completed" {
                    return Err("Responses completion status invalid".into());
                }
                if event["response"].get("error").is_some_and(|v| !v.is_null()) {
                    return Err("Responses completed with error".into());
                }
                self.done = true;
                Ok(self.close())
            }
            "response.reasoning.delta" | "response.reasoning_summary_text.delta" => {
                let text = event["delta"]
                    .as_str()
                    .ok_or("Responses reasoning delta must be text")?;
                if text.is_empty() || self.remove_thinking {
                    return Ok(Vec::new());
                }
                let mut output = Vec::new();
                if !self.reasoning_open {
                    output.push("<think>".into());
                    self.reasoning_open = true;
                }
                output.push(text.into());
                Ok(output)
            }
            "response.output_text.delta" => {
                let text = event["delta"]
                    .as_str()
                    .ok_or("Responses output delta must be text")?;
                if text.is_empty() {
                    return Ok(Vec::new());
                }
                let mut output = self.close();
                output.push(text.into());
                Ok(output)
            }
            "response.function_call_arguments.delta" | "response.function_call_arguments.done" => {
                Err("MemOS streaming tools are unsupported".into())
            }
            "response.output_item.added" | "response.output_item.done"
                if event["item"]["type"] == "function_call" =>
            {
                Err("MemOS streaming tools are unsupported".into())
            }
            _ => Ok(Vec::new()),
        }
    }
    fn close(&mut self) -> Vec<String> {
        if self.reasoning_open {
            self.reasoning_open = false;
            vec!["</think>".into()]
        } else {
            Vec::new()
        }
    }
}
#[cfg(test)]
mod stream_tests {
    use super::*;
    #[test]
    fn reasoning_stream_completes_and_errors_explicitly() {
        for remove in [false, true] {
            let mut state = StreamState::new(remove);
            let mut output = Vec::new();
            for event in [
                json!({"type":"response.created"}),
                json!({"type":"response.reasoning_summary_text.delta","delta":"思考"}),
                json!({"type":"response.output_text.delta","delta":"回答"}),
                json!({"type":"response.completed","response":{"status":"completed"}}),
            ] {
                output.extend(state.push(&event.to_string()).unwrap());
            }
            assert_eq!(
                output.join(""),
                if remove {
                    "回答"
                } else {
                    "<think>思考</think>回答"
                }
            );
            assert!(state.done());
            assert!(state.push("{}").is_err());
        }
        for event in [
            json!({"type":"response.incomplete"}),
            json!({"type":"response.failed"}),
            json!({"type":"response.completed","response":{"status":"incomplete"}}),
            json!({"type":"response.output_text.delta","delta":1}),
            json!({"type":"response.function_call_arguments.delta","delta":"{}"}),
        ] {
            assert!(StreamState::new(false).push(&event.to_string()).is_err());
        }
    }
}
#[cfg(test)]
mod input_tests {
    use super::*;
    #[test]
    fn multimodal_and_tool_history_conversion_preserves_original() {
        let data = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=";
        let original = json!([{"role":"user","content":[{"type":"text","text":"describe"},{"type":"image_url","image_url":{"url":data,"detail":"high"}}]},{"role":"assistant","content":null,"tool_calls":[{"id":"c1","function":{"name":"read","arguments":"{}"}}]},{"role":"tool","tool_call_id":"c1","content":"result"}]);
        let copy = original.clone();
        let converted = convert_input(&original).unwrap();
        assert_eq!(original, copy);
        assert_eq!(converted[0]["content"][0]["type"], "input_text");
        assert_eq!(
            converted[0]["content"][1],
            json!({"type":"input_image","image_url":data,"detail":"high"})
        );
        assert_eq!(converted[1]["type"], "function_call");
        assert_eq!(
            converted[2],
            json!({"type":"function_call_output","call_id":"c1","output":"result"})
        );
        for url in [
            "file:///secret",
            "http://user:pass@host/image.png",
            "data:image/png;base64,bad",
        ] {
            assert!(convert_input(
                &json!([{"role":"user","content":[{"type":"image_url","image_url":{"url":url}}]}])
            )
            .is_err());
        }
    }
}
#[cfg(test)]
mod tool_schema_tests {
    use super::*;
    #[test]
    fn chat_and_native_function_tools_normalize_without_mutation() {
        let input = json!([{"type":"function","function":{"name":"read","description":"read file","parameters":{"type":"object","properties":{"path":{"type":"string"}}},"strict":false}},{"type":"web_search_preview"}]);
        let copy = input.clone();
        let tools = convert_tools(&input).unwrap();
        assert_eq!(input, copy);
        assert_eq!(tools[0]["name"], "read");
        assert_eq!(tools[0]["strict"], false);
        assert!(tools[0].get("function").is_none());
        assert_eq!(convert_tools(&tools).unwrap(), tools);
        for invalid in [
            json!([{"type":"function","function":{"name":""}}]),
            json!([{"type":"function","name":"outer","function":{"name":"inner"}}]),
            json!([{"type":"function","name":"read","parameters":1}]),
            json!([{"type":"function","name":"read","strict":"yes"}]),
        ] {
            assert!(convert_tools(&invalid).is_err());
        }
    }
}
