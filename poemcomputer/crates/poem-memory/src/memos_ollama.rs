//! Native MemOS OllamaLLM request and response contracts.
use crate::memos_openai::Completion;
use poem_config::memos_llm::{BaseLlmConfig, OllamaConfig};
use serde_json::{Value, json};
#[derive(Default)]
pub struct Overrides {
    pub model: Option<String>,
    pub temperature: Option<f64>,
    pub max_tokens: Option<i64>,
    pub top_p: Option<f64>,
    pub top_k: Option<i64>,
    pub tools: Option<Value>,
}
pub fn convert_messages(messages: &Value) -> Result<Value, String> {
    let messages = messages
        .as_array()
        .ok_or("Ollama messages must be a list")?;
    messages
        .iter()
        .map(|message| {
            let mut converted = message
                .as_object()
                .cloned()
                .ok_or("Ollama message must be an object")?;
            if let Some(parts) = message["content"].as_array() {
                let mut text = Vec::new();
                let mut images = Vec::new();
                for part in parts {
                    match part["type"].as_str() {
                        Some("text") => text.push(
                            part["text"]
                                .as_str()
                                .ok_or("Ollama text part missing")?
                                .to_owned(),
                        ),
                        Some("image_url") => {
                            let image = crate::memos_image_reader::source(part)?;
                            let url = image["url"].as_str().ok_or("Ollama image URL missing")?;
                            if !url.starts_with("data:image/") {
                                return Err(
                                    "Ollama remote image resolution is not yet bound".into()
                                );
                            }
                            crate::memos_image_reader::validate_data_url(url)?;
                            images.push(Value::String(
                                url.split_once(',')
                                    .ok_or("invalid Ollama image data URL")?
                                    .1
                                    .into(),
                            ));
                        }
                        _ => return Err("unsupported Ollama content part".into()),
                    }
                }
                converted.insert("content".into(), json!(text.join("\n")));
                if !images.is_empty() {
                    converted.insert("images".into(), json!(images));
                }
            } else if !message["content"].is_null() && !message["content"].is_string() {
                return Err("Ollama content must be text or supported parts".into());
            }
            Ok(Value::Object(converted))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(Value::Array)
}
pub fn request_body(
    common: &BaseLlmConfig,
    provider: &OllamaConfig,
    messages: &Value,
    overrides: &Overrides,
    stream: bool,
) -> Result<Value, String> {
    if messages
        .as_array()
        .is_none_or(|messages| messages.is_empty())
    {
        return Err("Ollama messages must be a nonempty list".into());
    }
    if stream
        && overrides
            .tools
            .as_ref()
            .is_some_and(|tools| !tools.is_null())
    {
        return Err("Ollama streaming tools unsupported by MemOS contract".into());
    }
    let temperature = overrides.temperature.unwrap_or(common.temperature);
    let top_p = overrides.top_p.unwrap_or(common.top_p);
    if !temperature.is_finite()
        || temperature < 0.
        || !top_p.is_finite()
        || !(0.0..=1.0).contains(&top_p)
    {
        return Err("invalid Ollama generation options".into());
    }
    let default = if common.model_name_or_path.is_empty() {
        "llama3.1:latest"
    } else {
        &common.model_name_or_path
    };
    let model = if stream {
        overrides.model.as_deref().unwrap_or(default)
    } else {
        default
    };
    let messages = convert_messages(messages)?;
    let mut body = json!({"model":model,"messages":messages,"stream":stream,"think":provider.enable_thinking,"options":{"temperature":temperature,"num_predict":overrides.max_tokens.unwrap_or(common.max_tokens),"top_p":top_p,"top_k":overrides.top_k.unwrap_or(common.top_k)}});
    if let Some(tools) = &overrides.tools {
        if !tools.is_null() {
            if !tools.is_array() {
                return Err("Ollama tools must be a list".into());
            }
            body["tools"] = tools.clone();
        }
    }
    Ok(body)
}
pub fn parse_response(response: &Value, remove_think_prefix: bool) -> Result<Completion, String> {
    if response.get("error").is_some() {
        return Err("Ollama returned a model error".into());
    }
    let message = response["message"]
        .as_object()
        .ok_or("Ollama message missing")?;
    if let Some(calls) = message.get("tool_calls").filter(|calls| !calls.is_null()) {
        let calls = calls.as_array().ok_or("Ollama tool calls must be a list")?;
        if !calls.is_empty() {
            return Ok(Completion::ToolCalls(
                calls
                    .iter()
                    .map(|call| {
                        let name = call["function"]["name"]
                            .as_str()
                            .filter(|name| !name.is_empty())
                            .ok_or("Ollama tool name missing")?;
                        let arguments = call["function"]
                            .get("arguments")
                            .filter(|arguments| arguments.is_object())
                            .ok_or("Ollama tool arguments must be an object")?;
                        Ok(json!({"function_name":name,"arguments":arguments}))
                    })
                    .collect::<Result<Vec<_>, String>>()?,
            ));
        }
    }
    let content = match message.get("content") {
        None | Some(Value::Null) => "",
        Some(value) => value.as_str().ok_or("Ollama content must be text")?,
    };
    if remove_think_prefix {
        return Ok(Completion::Text(crate::memos_openai::remove_thinking_tags(
            content,
        )));
    }
    let thinking = match message.get("thinking") {
        None | Some(Value::Null) => "",
        Some(value) => value.as_str().ok_or("Ollama thinking must be text")?,
    };
    Ok(Completion::Text(if thinking.is_empty() {
        content.into()
    } else {
        format!("<think>{thinking}</think>{content}")
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_options_and_response_thinking_and_tools() {
        let config=poem_config::memos_llm::LlmConfigFactory::parse(&json!({"backend":"ollama","config":{"model_name_or_path":"model","enable_thinking":true}}),&Default::default()).unwrap();
        let poem_config::memos_llm::ProviderConfig::Ollama(provider) = &config.provider else {
            panic!()
        };
        let body = request_body(
            &config.common,
            provider,
            &json!([{"role":"user","content":"hello"}]),
            &Overrides {
                max_tokens: Some(123),
                ..Default::default()
            },
            false,
        )
        .unwrap();
        assert_eq!(body["options"]["num_predict"], 123);
        assert_eq!(body["think"], true);
        assert_eq!(
            parse_response(
                &json!({"message":{"content":"answer","thinking":"reason"}}),
                false
            )
            .unwrap(),
            Completion::Text("<think>reason</think>answer".into())
        );
        assert_eq!(
            parse_response(
                &json!({"message":{"content":"<think>hidden</think> answer"}}),
                true
            )
            .unwrap(),
            Completion::Text("answer".into())
        );
        let calls = parse_response(
            &json!({"message":{"tool_calls":[{"function":{"name":"tool","arguments":{"x":1}}}]}}),
            false,
        )
        .unwrap();
        assert_eq!(
            calls,
            Completion::ToolCalls(vec![json!({"function_name":"tool","arguments":{"x":1}})])
        );
        assert!(parse_response(&json!({"error":"failed"}), false).is_err());
    }
}

pub struct StreamState {
    remove_thinking: bool,
    reasoning_open: bool,
    finished: bool,
}
impl StreamState {
    pub fn new(remove_thinking: bool) -> Self {
        Self {
            remove_thinking,
            reasoning_open: false,
            finished: false,
        }
    }
    pub fn finished(&self) -> bool {
        self.finished
    }
    pub fn push(&mut self, chunk: &Value) -> Result<Vec<String>, String> {
        if self.finished {
            return Err("Ollama stream already finished".into());
        }
        if chunk.get("error").is_some() {
            return Err("Ollama stream returned a model error".into());
        }
        let done = match chunk.get("done") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or("Ollama stream done must be boolean")?,
        };
        let message = match chunk.get("message") {
            None if done => None,
            Some(value) => Some(
                value
                    .as_object()
                    .ok_or("Ollama stream message must be an object")?,
            ),
            _ => return Err("Ollama stream message missing".into()),
        };
        let field = |key: &str| -> Result<&str, String> {
            match message.and_then(|message| message.get(key)) {
                None | Some(Value::Null) => Ok(""),
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| format!("Ollama stream {key} must be text")),
            }
        };
        let thinking = field("thinking")?;
        let content = field("content")?;
        if message
            .and_then(|message| message.get("tool_calls"))
            .is_some_and(|calls| {
                !calls.is_null() && calls.as_array().is_none_or(|calls| !calls.is_empty())
            })
        {
            return Err("Ollama streaming tool calls unsupported by MemOS contract".into());
        }
        let mut output = Vec::new();
        if !thinking.is_empty() && !self.remove_thinking {
            if !self.reasoning_open {
                output.push("<think>".into());
                self.reasoning_open = true;
            }
            output.push(thinking.into());
        }
        if !content.is_empty() {
            if self.reasoning_open {
                output.push("</think>".into());
                self.reasoning_open = false;
            }
            output.push(content.into());
        }
        if done {
            if self.reasoning_open {
                output.push("</think>".into());
                self.reasoning_open = false;
            }
            self.finished = true;
        }
        Ok(output)
    }
}
