//! Memory model calls reuse the application's configured provider and protocol.
use crate::CliContext;
use poem_api::{ModelProvider, ModelRequest};
use poem_i18n::t;
use poem_memory::memos_openai::{Completion, Overrides};
use poem_protocol::{ContentBlock, Message, MessageRole, QueryEvent};
use serde_json::{Value, json};

pub struct SharedModel {
    context: CliContext,
    role_model: Option<String>,
    defaults: Option<poem_config::memos_llm::BaseLlmConfig>,
}
impl SharedModel {
    pub fn model_name(&self) -> Option<&str> {
        self.role_model
            .as_deref()
            .or(self.context.runtime_config.project.api.model.as_deref())
    }
    pub fn new(context: &CliContext) -> Self {
        Self {
            context: context.clone(),
            role_model: None,
            defaults: None,
        }
    }
    pub fn with_role_model(mut self, model: Option<String>) -> Self {
        self.role_model = model;
        self
    }
    pub fn with_defaults(mut self, defaults: poem_config::memos_llm::BaseLlmConfig) -> Self {
        self.defaults = Some(defaults);
        self
    }
    fn embed_remote_images(&self, messages: &mut Value) -> Result<(), String> {
        use base64::Engine;
        use std::io::Read;
        for message in messages
            .as_array_mut()
            .ok_or_else(|| t("cli.memosSharedModel.messagesNotList"))?
        {
            if let Some(blocks) = message["content"].as_array_mut() {
                for block in blocks {
                    if block["type"] != "image_url" {
                        continue;
                    }
                    let Some(url) = block["image_url"]["url"].as_str() else {
                        continue;
                    };
                    if !url.starts_with("http://") && !url.starts_with("https://") {
                        continue;
                    }
                    crate::runtime::model_api_network_guard(&self.context)
                        .check_url(url)
                        .map_err(|e| e.to_string())?;
                    let client = reqwest::blocking::Client::builder()
                        .timeout(self.context.timeout)
                        .redirect(reqwest::redirect::Policy::none())
                        .build()
                        .map_err(|e| e.to_string())?;
                    let response = client
                        .get(url)
                        .send()
                        .and_then(|r| r.error_for_status())
                        .map_err(|e| e.to_string())?;
                    if response.status().is_redirection() {
                        return Err(t("cli.memosSharedModel.imageRedirect"));
                    }
                    let media_type = response
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.split(';').next())
                        .unwrap_or("application/octet-stream")
                        .to_owned();
                    let mut bytes = Vec::new();
                    response
                        .take(20 * 1024 * 1024 + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| e.to_string())?;
                    if bytes.len() > 20 * 1024 * 1024 {
                        return Err(t("cli.memosSharedModel.imageTooLarge"));
                    }
                    let url = format!(
                        "data:{media_type};base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(bytes)
                    );
                    poem_memory::memos_image_reader::validate_data_url(&url)?;
                    block["image_url"]["url"] = json!(url);
                }
            }
        }
        Ok(())
    }
    pub fn generate(&self, messages: &Value, overrides: &Overrides) -> Result<Completion, String> {
        self.generate_scoped(None, messages, overrides)
    }
    pub fn generate_for_operation(
        &self,
        operation: &str,
        messages: &Value,
        overrides: &Overrides,
    ) -> Result<Completion, String> {
        self.generate_scoped(Some(operation), messages, overrides)
    }
    fn generate_scoped(
        &self,
        operation: Option<&str>,
        messages: &Value,
        overrides: &Overrides,
    ) -> Result<Completion, String> {
        let api = &self.context.runtime_config.project.api;
        let model = overrides
            .model
            .as_deref()
            .or(self.role_model.as_deref())
            .or(api.model.as_deref())
            .ok_or_else(|| t("cli.memosSharedModel.selectModel"))?;
        // Sampling defaults belong to this memory operation. Clone the context
        // so setting top_p does not mutate the application's selected model.
        let mut execution = self.context.clone();
        if let Some(top_p) = overrides
            .top_p
            .or_else(|| self.defaults.as_ref().map(|config| config.top_p))
        {
            if !top_p.is_finite() || !(0.0..=1.0).contains(&top_p) {
                return Err(t("cli.memosSharedModel.topPInvalid"));
            }
            execution.runtime_config.project.api.top_p = Some(top_p);
        }
        let temperature = overrides
            .temperature
            .or_else(|| self.defaults.as_ref().map(|config| config.temperature))
            .or(api.temperature);
        if temperature.is_some_and(|value| !value.is_finite() || value < 0.0) {
            return Err(t("cli.memosSharedModel.temperatureInvalid"));
        }
        // RealModelProvider serializes sampling from its provider config, not
        // ModelRequest.temperature. Bind both to the same operation value.
        execution.runtime_config.project.api.temperature = temperature;
        let provider = crate::runtime::build_http_provider_for_model(&execution, model)
            .ok_or_else(|| t("cli.memosSharedModel.apiNotConfigured"))?
            .with_network_guard(crate::runtime::model_api_network_guard(&self.context));
        let model = provider.model();
        let mut source = if let Some(operation) = operation {
            let bound = crate::memos_llm_factory::operation_messages(model, operation, messages)?;
            crate::memos_llm_factory::reserve_generation_budget(&bound, overrides)?;
            bound
        } else {
            messages.clone()
        };
        self.embed_remote_images(&mut source)?;
        let (mut messages, system) = convert_messages(&source)?;
        // Canonical System messages are consumed by all shared protocols.
        // The OpenAI Chat serializer only reads request.messages, whereas
        // Anthropic/Responses also understand the separate system field.
        // Use one representation so retrieval/extraction instructions survive
        // Chat transport without duplication on the other protocols.
        if !system.is_empty() {
            messages.insert(
                0,
                Message::new(
                    MessageRole::System,
                    vec![ContentBlock::Text { text: system }],
                ),
            );
        }
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let mut request = ModelRequest::new(session, model, messages).map_err(|e| e.to_string())?;
        request.stream = true;
        let max_tokens = overrides
            .max_tokens
            .or_else(|| self.defaults.as_ref().map(|config| config.max_tokens));
        request.max_tokens = match max_tokens {
            Some(value) => usize::try_from(value)
                .map_err(|_| t("cli.memosSharedModel.outputTokenLimitPositive"))?,
            None => api.max_tokens.unwrap_or(8192) as usize,
        };
        if request.max_tokens == 0 {
            return Err(t("cli.memosSharedModel.outputTokenLimitPositive"));
        }
        request.temperature = temperature.map(|v| v as f32);
        if let Some(tools) = &overrides.tools {
            let mut tools = tools.clone();
            crate::memos_llm_factory::adapt_memory_tool_descriptions(model, &mut tools);
            request.tools = tools
                .as_array()
                .ok_or_else(|| t("cli.memosSharedModel.toolsNotList"))?
                .iter()
                .map(|tool| {
                    let function = tool.get("function").unwrap_or(tool);
                    Ok(poem_api::ToolDefinition::new(
                        function["name"]
                            .as_str()
                            .ok_or_else(|| t("cli.memosSharedModel.toolNameMissing"))?,
                        function["description"].as_str().unwrap_or(""),
                        function
                            .get("parameters")
                            .or_else(|| function.get("input_schema"))
                            .cloned()
                            .unwrap_or(json!({"type":"object"}))
                            .to_string(),
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?;
        }
        // Transport-specific overrides must never override the shared endpoint,
        // credentials or selected model.
        if overrides.extra_body.as_ref().is_some_and(|value| {
            !value.is_null() && value.as_object().is_none_or(|v| !v.is_empty())
        }) {
            return Err(t("cli.memosSharedModel.extraBodyUnsupported"));
        }
        let response = provider
            .stream_message(request)
            .map_err(|e| e.to_string())?;
        if response.stop_reason.as_deref() == Some("max_tokens") {
            return Err(t("cli.memosSharedModel.responseTruncated"));
        }
        let mut text = String::new();
        let mut completed_text = String::new();
        let mut calls = Vec::new();
        for event in response.events {
            match event {
                QueryEvent::AssistantDelta { text: part } => text.push_str(&part),
                QueryEvent::Message { message } => {
                    for block in message.content {
                        match block {
                            ContentBlock::Text { text } => completed_text.push_str(&text),
                            ContentBlock::ToolUse { id, name, input_json } => calls.push(json!({"id":id.as_str(),"type":"function","function":{"name":name,"arguments":input_json}})),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if !calls.is_empty() {
            Ok(Completion::ToolCalls(calls))
        } else {
            let text = if completed_text.is_empty() {
                text
            } else {
                completed_text
            };
            Ok(Completion::Text(
                if self
                    .defaults
                    .as_ref()
                    .is_some_and(|config| config.remove_think_prefix)
                {
                    poem_memory::memos_openai::remove_thinking_tags(&text)
                } else {
                    text
                },
            ))
        }
    }
}
fn convert_messages(value: &Value) -> Result<(Vec<Message>, String), String> {
    let source = value
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| t("cli.memosSharedModel.messagesNotNonEmpty"))?;
    let mut output = Vec::new();
    let mut system = Vec::new();
    for message in source {
        let role = message["role"]
            .as_str()
            .ok_or_else(|| t("cli.memosSharedModel.roleMissing"))?;
        if role == "system" {
            system.push(
                message["content"]
                    .as_str()
                    .ok_or_else(|| t("cli.memosSharedModel.systemContentNotText"))?
                    .to_owned(),
            );
            continue;
        }
        let role = match role {
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            _ => return Err(t("cli.memosSharedModel.unsupportedRole")),
        };
        let content = if let Some(text) = message["content"].as_str() {
            vec![ContentBlock::Text { text: text.into() }]
        } else {
            message["content"]
                .as_array()
                .ok_or_else(|| t("cli.memosSharedModel.contentNotTextOrBlocks"))?
                .iter()
                .map(|block| {
                    if block["type"] == "image_url" {
                        let url = block["image_url"]["url"]
                            .as_str()
                            .ok_or_else(|| t("cli.memosSharedModel.imageUrlMissing"))?;
                        let data = url
                            .strip_prefix("data:")
                            .ok_or_else(|| t("cli.memosSharedModel.imageNotEmbedded"))?;
                        let (media_type, data) = data
                            .split_once(";base64,")
                            .ok_or_else(|| t("cli.memosSharedModel.invalidImageDataUrl"))?;
                        poem_memory::memos_image_reader::validate_data_url(url)?;
                        Ok(ContentBlock::Image {
                            media_type: media_type.into(),
                            data: data.into(),
                            detail: block["image_url"]
                                .get("detail")
                                .map(|value| {
                                    serde_json::from_value(value.clone()).map_err(|e| e.to_string())
                                })
                                .transpose()?,
                        })
                    } else {
                        if !matches!(
                            block["type"].as_str(),
                            Some(
                                "text"
                                    | "image"
                                    | "audio"
                                    | "document"
                                    | "tool_use"
                                    | "tool_result"
                                    | "thinking"
                            )
                        ) {
                            return Err(t("cli.memosSharedModel.unsupportedBlock"));
                        }
                        serde_json::from_value::<ContentBlock>(block.clone())
                            .map_err(|e| e.to_string())
                    }
                })
                .collect::<Result<Vec<_>, String>>()?
        };
        output.push(Message::new(role, content));
    }
    if output.is_empty() {
        return Err(t("cli.memosSharedModel.noConversation"));
    }
    Ok((output, system.join("\n\n")))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_role_changes_shared_model_but_preserves_api_credentials() {
        let (endpoint, server) = crate::memos_openai_runtime::tests::server_sequence(vec![(
            200,
            json!({"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
        )]);
        let mut context = CliContext::snapshot();
        let directory = tempfile::tempdir().unwrap();
        context.workspace_root = directory.path().into();
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
        context.runtime_config.project.api.api_key = Some("shared-key".into());
        context.runtime_config.project.api.model = Some("chat-model".into());
        poem_config::internal_memory::apply(&mut context.runtime_config.project);
        let mut root = json!({});
        poem_config::settings_patch::apply(
            &mut root,
            &json!({"runtime_preferences":{"memos_llm_roles":{"organize":"organization-model"}}}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert(
            "runtimePreferences".into(),
            root["runtimePreferences"].clone(),
        );
        let config = poem_config::memos_llm::LlmConfigFactory::parse(&json!({"backend":"openai","config":{"model_name_or_path":"base","api_key":"ignored","api_base":"http://127.0.0.1:1"}}), &Default::default()).unwrap();
        let config = crate::memos_llm_factory::resolve_role(&context, &config, "organize").unwrap();
        let model = crate::memos_llm_factory::ModelLlm::from_context(&context, config).unwrap();
        model
            .generate(
                &json!([{"role":"user","content":"organize"}]),
                &Default::default(),
            )
            .unwrap();
        let request = server.join().unwrap();
        assert!(request.contains("organization-model"));
        assert!(request.contains("shared-key"));
        assert!(!request.contains("ignored"));
        assert!(!request.contains("chat-model"));
    }

    #[test]
    fn shared_model_uses_selected_api_and_ignores_legacy_memory_credentials() {
        for selected in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            for (format, response) in [
                (
                    "openai",
                    json!({"choices":[{"message":{"role":"assistant","content":"remembered"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
                ),
                (
                    "anthropic",
                    json!({"id":"msg_memory","type":"message","role":"assistant","model":"shared-model","content":[{"type":"text","text":"remembered"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}),
                ),
            ] {
                let (endpoint, server) =
                    crate::memos_openai_runtime::tests::server_sequence(vec![(200, response)]);
                let mut context = CliContext::snapshot();
                let directory = tempfile::tempdir().unwrap();
                context.workspace_root = directory.path().into();
                context.runtime_config.project.api.provider = Some(format.into());
                context.runtime_config.project.api.format = format.into();
                context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
                context.runtime_config.project.api.api_key = Some("shared-key".into());
                context.runtime_config.project.api.model = Some(selected.into());
                poem_config::internal_memory::apply(&mut context.runtime_config.project);
                let legacy = poem_config::memos_llm::LlmConfigFactory::parse(&json!({"backend":"openai","config":{"model_name_or_path":"old-model","api_base":"http://127.0.0.1:1","api_key":"old-secret"}}), &Default::default()).unwrap();
                let model =
                    crate::memos_llm_factory::ModelLlm::from_context(&context, legacy).unwrap();
                let result = model
                .generate(
                    &json!([{"role":"system","content":"memory system instruction"},
                        {"role":"user","content":"tea"}]),
                    &Overrides { tools: Some(json!([{"type":"function","function":{"name":"Read","description":"Native memory Read","parameters":{"type":"object","properties":{"file_path":{"type":"string"}},"required":["file_path"],"additionalProperties":false}}}])), ..Default::default() },
                )
                .unwrap();
                assert!(matches!(result, Completion::Text(text) if text == "remembered"));
                let request = server.join().unwrap();
                assert!(request.contains("shared-key"));
                assert!(request.contains(selected));
                let body: Value =
                    serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                let function = if format == "anthropic" {
                    &body["tools"][0]
                } else {
                    &body["tools"][0]["function"]
                };
                let schema = if format == "anthropic" {
                    &function["input_schema"]
                } else {
                    &function["parameters"]
                };
                assert!(function["description"].as_str().unwrap().contains(&format!(
                    "[PoemAI tool guidance: {}]",
                    poem_agent::builtin_prompts::family(selected)
                )));
                assert_eq!(schema["required"], json!(["file_path"]));
                assert_eq!(schema["additionalProperties"], false);
                assert_eq!(request.matches("memory system instruction").count(), 1);
                assert!(!request.contains("old-secret"));
                assert!(!request.contains("old-model"));
            }
        }
    }
    #[test]
    fn shared_embedding_allows_keyless_selected_api_and_ignores_old_endpoint() {
        let (endpoint, server) = crate::memos_openai_runtime::tests::server_sequence(vec![(
            200,
            json!({"data":[{"index":0,"embedding":[1.0,0.0]}]}),
        )]);
        let mut context = CliContext::snapshot();
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
        context.runtime_config.project.api.api_key = None;
        poem_config::internal_memory::apply(&mut context.runtime_config.project);
        let config = poem_config::memory_embedding::parse(&json!({"model":"embed-model","dimensions":2,"baseUrl":"http://127.0.0.1:1","apiKey":"old-secret"})).unwrap();
        let (client, _) = crate::memory::embedding_client(&context, &config).unwrap();
        assert_eq!(client.embed(&["tea".into()]).unwrap(), vec![vec![1.0, 0.0]]);
        let request = server.join().unwrap();
        assert!(request.contains("embed-model"));
        assert!(!request.contains("old-secret"));
    }
    #[test]
    fn shared_messages_preserve_roles_and_reject_unsupported_content() {
        let (messages, system) = convert_messages(&json!([{"role":"system","content":"extract"},{"role":"user","content":[{"type":"text","text":"tea"}]}])).unwrap();
        assert_eq!(system, "extract");
        assert_eq!(messages[0].text_content(), "tea");
        assert!(
            convert_messages(&json!([{"role":"user","content":[{"type":"unknown"}]}])).is_err()
        );
    }
}
