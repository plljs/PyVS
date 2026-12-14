//! OpenAI Responses API format handling.
//!
//! Implements request construction, non-stream response parsing, and streaming
//! support for the Responses API (`/v1/responses`), OpenAI's modern replacement
//! for Chat Completions with flat `input`/`output` arrays, separate
//! `function_call`/`function_call_output` items, and `reasoning` items.
//!
//! ## Key differences from Chat Completions
//!
//! | Chat Completions (`/v1/chat/completions`) | Responses API (`/v1/responses`)           |
//! |------------------------------------------|------------------------------------------|
//! | `system` role message                    | Top-level `instructions` string           |
//! | `messages` array                         | `input` array of heterogeneous items      |
//! | `choices[0].message.tool_calls`          | Top-level `output` with `function_call` items |
//! | `tool` role message                      | `function_call_output` item               |
//! | `content` can be string or parts array   | `content` is always array of `{type,output_text}` |
//! | `reasoning` in `reasoning_content` field | Separate `reasoning` item in `output`    |
//!
//! ## Cross-protocol history safety
//!
//! The canonical `ContentBlock::ToolUse` → `ContentBlock::ToolResult` pairing
//! survives protocol switching: `ToolUseId` is protocol-agnostic, so a
//! function_call's `call_id` in a Responses request always matches the
//! corresponding `function_call_output`'s `call_id`, and the same ID is reused
//! as the OpenAI `tool_call_id` / Anthropic `tool_use_id` without any
//! intermediate mapping layer.

use crate::{
    ApiError, ModelRequest, ModelStreamResponse, ToolDefinition, Usage,
    provider::RealProviderConfig,
};
use poem_i18n::t_with_params;
use poem_protocol::{ContentBlock, Message, MessageRole, QueryEvent, ToolUseId};
use serde::Deserialize;
use serde_json::{Value, json};

// ─────────────────────────────────────────────────────────────────────────────
// Endpoint construction
// ─────────────────────────────────────────────────────────────────────────────

/// Build the Responses API endpoint URL from a base URL.
pub fn responses_endpoint_from_base_url(base_url: &str) -> String {
    // Preserve gateway query parameters while inspecting only the URL path.
    if let Ok(mut url) = reqwest::Url::parse(base_url.trim()) {
        if url.query().is_some() || url.fragment().is_some() {
            let path = url.path().trim_end_matches('/');
            let bare = format!("https://endpoint.invalid{path}");
            let endpoint = responses_endpoint_from_base_url(&bare);
            let endpoint = reqwest::Url::parse(&endpoint).expect("synthetic endpoint URL");
            url.set_path(endpoint.path());
            url.set_fragment(None);
            return url.to_string();
        }
    }
    let trimmed = base_url.trim().trim_end_matches('/');
    let normalized = if trimmed.is_empty() {
        "https://api.openai.com"
    } else {
        trimmed
    };
    // Replace a previous protocol endpoint instead of appending another /v1.
    let normalized = normalized
        .strip_suffix("/chat/completions")
        .or_else(|| normalized.strip_suffix("/messages"))
        .unwrap_or(normalized);
    if normalized.ends_with("/v1/responses") || normalized.ends_with("/responses") {
        normalized.to_string()
    } else if normalized.ends_with("/v1") {
        format!("{normalized}/responses")
    } else {
        format!("{normalized}/v1/responses")
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Request body
// ─────────────────────────────────────────────────────────────────────────────

/// Build a Responses API request body from the canonical [`ModelRequest`].
pub fn build_responses_request(
    request: &ModelRequest,
    config: &RealProviderConfig,
) -> Result<Value, ApiError> {
    let instructions = collect_instructions(request);

    let input = build_input_items(request, config)?;
    if input.is_empty() {
        return Err(ApiError::InvalidRequest { reason: "Responses request has no supported input content; instructions alone are not a task. Provide a non-empty user message or supported tool result.".into() });
    }

    let mut body = json!({
        "store": false,
        "include": ["reasoning.encrypted_content"],
        "model":   request.model,
        "input":   input,
        "stream":  request.stream,
        "max_output_tokens": config
            .max_tokens
            .clamp(1, crate::MAX_PROVIDER_MAX_TOKENS as u32),
    });

    if let Some(ref text) = instructions
        && let Some(map) = body.as_object_mut()
    {
        map.insert("instructions".to_string(), Value::String(text.clone()));
    }

    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .filter_map(responses_tool_value)
            .collect();
        if !tools.is_empty() {
            if let Some(map) = body.as_object_mut() {
                map.insert("tools".to_string(), Value::Array(tools));
            }
        }
    }

    if let Some(level) = config.custom_reasoning_effort.as_ref() {
        crate::custom_reasoning::validate_model_level(&request.model, level)?;
        body["reasoning"] = json!({"effort": level});
    }
    // Sampling parameters: skip for reasoning models.
    if config.custom_reasoning_effort.is_none() && model_supports_sampling(&request.model) {
        if let Some(temp) = config.temperature {
            if let Some(map) = body.as_object_mut() {
                map.insert("temperature".to_string(), json!(temp));
            }
        }
        if let Some(top_p) = config.top_p {
            if let Some(map) = body.as_object_mut() {
                map.insert("top_p".to_string(), json!(top_p));
            }
        }
    }

    Ok(body)
}

/// Collect system/user `System` role messages into a single `instructions`
/// string (Responses API uses a flat `instructions` field, not a system-role
/// message).
fn collect_instructions(request: &ModelRequest) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();

    // ModelRequest.system_prompt (field-level system prompt)
    if let Some(ref sp) = request.system_prompt {
        let trimmed = sp.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }

    // Messages with System role
    for msg in &request.messages {
        if msg.role == MessageRole::System {
            let text = msg.text_content();
            if !text.is_empty() {
                parts.push(text);
            }
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

/// Build the `input` array for the Responses API from canonical messages.
///
/// - `System` messages → consumed into `instructions`; skipped here.
/// - `User` messages → `{"type":"message","role":"user","content":[...]}`.
/// - `Assistant` messages with `Text`/`ToolUse` → corresponding items.
/// - `User` messages with `ToolResult` → `function_call_output` items.
/// - `Thinking` blocks → `reasoning` items (best-effort: non-Anthropic
///   sources rarely emit them in history).
fn build_input_items(
    request: &ModelRequest,
    config: &RealProviderConfig,
) -> Result<Vec<Value>, ApiError> {
    let mut items: Vec<Value> = Vec::new();

    for msg in &request.messages {
        match msg.role {
            MessageRole::System => continue,
            MessageRole::Assistant => {
                let scope =
                    super::convert::reasoning_scope(config, &request.model, "openai_responses");
                for block in &msg.content {
                    match block {
                        ContentBlock::Thinking { state:Some(state), .. }
                            if state.format == "openai_responses" && state.scope == scope => items.push(state.value.clone()),
                        ContentBlock::Text { text } if !text.is_empty() => items.push(json!({
                            "type":"message", "role":"assistant", "content":[{"type":"output_text", "text":text}], "status":"completed"
                        })),
                        ContentBlock::ToolUse { id, name, input_json } => items.push(json!({
                            "type":"function_call", "id":format!("fc_{}", id.as_str()), "name":name,
                            "arguments":input_json, "call_id":id.as_str(), "status":"completed"
                        })),
                        _ => {}
                    }
                }
            }
            MessageRole::User => {
                let mut has_function_outputs = false;

                // Tool results → function_call_output items
                for blk in &msg.content {
                    match blk {
                        ContentBlock::ToolResult {
                            tool_use_id,
                            content,
                            is_error,
                        } => {
                            has_function_outputs = true;
                            let output = if *is_error {
                                format!("[error] {content}")
                            } else {
                                content.clone()
                            };
                            items.push(json!({
                                "type": "function_call_output",
                                "call_id": tool_use_id.as_str(),
                                "output": output,
                            }));
                        }
                        ContentBlock::ToolResultBlocks {
                            tool_use_id,
                            content,
                            is_error,
                        } => {
                            has_function_outputs = true;
                            let output = if *is_error {
                                format!("[error] {}", tool_result_blocks_text(content))
                            } else {
                                tool_result_blocks_text(content)
                            };
                            items.push(json!({
                                "type": "function_call_output",
                                "call_id": tool_use_id.as_str(),
                                "output": output,
                            }));
                        }
                        _ => {}
                    }
                }

                // Preserve multimodal user input when changing protocols.
                let tool_images = super::convert::tool_result_image_blocks(&msg.content);
                let content: Vec<Value> = msg.content.iter().chain(tool_images.iter()).filter_map(|block| match block {
                    ContentBlock::Text { text } if !text.is_empty() => Some(json!({"type":"input_text", "text":text})),
                    ContentBlock::Image { media_type, data, detail } => {
                        let mut image = json!({"type":"input_image", "image_url":format!("data:{media_type};base64,{data}")});
                        if let Some(detail) = detail { image["detail"] = json!(detail); }
                        Some(image)
                    },
                    ContentBlock::Document { media_type, data } => Some(json!({"type":"input_file", "filename":"attachment.pdf", "file_data":format!("data:{media_type};base64,{data}")})),
                    _ => None,
                }).collect();
                if !content.is_empty() {
                    items.push(json!({"type":"message", "role":"user", "content":content}));
                }
                let _ = has_function_outputs;
            }
        }
    }

    Ok(items)
}

/// Extract concatenated text from non-tool content blocks.

/// Flatten structured tool_result blocks to text.
fn tool_result_blocks_text(blocks: &[poem_protocol::ToolResultContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            poem_protocol::ToolResultContentBlock::Text { text } => Some(text.as_str()),
            poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                Some(tool_name.as_str())
            }
            poem_protocol::ToolResultContentBlock::Image { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Convert a [`ToolDefinition`] to the Responses API tool JSON shape.
fn responses_tool_value(tool: &ToolDefinition) -> Option<Value> {
    if tool.name.trim().is_empty() || tool.input_schema_json.trim().is_empty() {
        return None;
    }
    let parameters = serde_json::from_str::<Value>(&tool.input_schema_json)
        .unwrap_or_else(|_| json!({"type": "object", "properties": {}}));

    let mut obj = serde_json::Map::new();
    obj.insert("type".to_string(), json!("function"));
    obj.insert("name".to_string(), json!(tool.name));
    if !tool.description.is_empty() {
        obj.insert("description".to_string(), json!(tool.description));
    }
    obj.insert("parameters".to_string(), parameters);
    obj.insert("strict".to_string(), json!(false));
    Some(Value::Object(obj))
}

/// Check whether a model supports `temperature`/`top_p` sampling parameters.
fn model_supports_sampling(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    !(lower.contains("reasoning")
        || lower.contains("thinking")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
        || lower.starts_with("codex"))
}

// ─────────────────────────────────────────────────────────────────────────────
// Non-stream response parsing
// ─────────────────────────────────────────────────────────────────────────────

/// Top-level Responses API non-stream response.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ResponsesApiResponse {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    status: Option<String>,
    output: Option<Vec<ResponsesOutputItem>>,
    #[serde(default)]
    usage: Option<ResponsesUsage>,
    #[serde(default)]
    incomplete_details: Option<ResponsesIncompleteDetails>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ResponsesIncompleteDetails {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ResponsesOutputItem {
    Message(ResponsesMessageItem),
    FunctionCall(ResponsesFunctionCallItem),
    Reasoning(ResponsesReasoningItem),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ResponsesMessageItem {
    #[serde(default)]
    role: Option<String>,
    content: Option<Vec<ResponsesContentPart>>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ResponsesFunctionCallItem {
    id: Option<String>,
    name: Option<String>,
    arguments: Option<String>,
    #[serde(rename = "call_id")]
    call_id: Option<String>,
}

#[derive(Debug, Deserialize, serde::Serialize)]
#[allow(dead_code)]
struct ResponsesReasoningItem {
    #[serde(default)]
    summary: Option<Vec<ResponsesSummaryPart>>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Deserialize, serde::Serialize)]
#[allow(dead_code)]
struct ResponsesSummaryPart {
    #[serde(rename = "type")]
    part_type: Option<String>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ResponsesContentPart {
    #[serde(rename = "type")]
    part_type: Option<String>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ResponsesUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
}

/// Parse a Responses API non-stream response body into a [`ModelStreamResponse`].
pub fn parse_non_stream_response(
    session_id: &poem_protocol::SessionId,
    body: &str,
) -> Result<ModelStreamResponse, ApiError> {
    let response: ResponsesApiResponse =
        serde_json::from_str(body).map_err(|e| ApiError::Parse {
            reason: t_with_params(
                "api.parseResponsesResponseFailed",
                &[("error", &e.to_string())],
            ),
        })?;

    if response.status.as_deref() == Some("failed") {
        let error = serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|value| value.get("error").cloned())
            .and_then(|error| {
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "The Responses API returned status=failed".to_string());
        return Err(ApiError::Http {
            reason: format!("OpenAI Responses API failed: {error}"),
        });
    }

    let mut content_blocks = parse_output_blocks(response.output.as_deref().unwrap_or(&[]));
    let raw: Value = serde_json::from_str(body).map_err(|error| ApiError::Parse {
        reason: error.to_string(),
    })?;
    let mut native = raw["output"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "reasoning");
    for block in &mut content_blocks {
        if matches!(block, ContentBlock::Thinking { .. }) {
            if let Some(value) = native.next() {
                *block = reasoning_block(value.clone());
            }
        }
    }
    let usage = parse_responses_usage(response.usage.as_ref());

    let stop_reason = determine_stop_reason(
        response.status.as_deref(),
        response.incomplete_details.as_ref(),
        &content_blocks,
    );

    let mut events = vec![QueryEvent::Started {
        session_id: session_id.clone(),
    }];
    if !content_blocks.is_empty() {
        events.push(QueryEvent::Message {
            message: Message::new(MessageRole::Assistant, content_blocks),
        });
    }
    events.push(QueryEvent::Usage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
    });
    events.push(QueryEvent::Finished {
        session_id: session_id.clone(),
    });

    Ok(ModelStreamResponse {
        events,
        usage,
        stop_reason: Some(stop_reason),
    })
}

fn parse_output_blocks(items: &[ResponsesOutputItem]) -> Vec<ContentBlock> {
    let mut blocks = Vec::new();
    for item in items {
        match item {
            ResponsesOutputItem::Message(msg) => {
                if let Some(parts) = &msg.content {
                    for part in parts {
                        if let Some("output_text") = part.part_type.as_deref() {
                            if let Some(text) = &part.text {
                                if !text.is_empty() {
                                    blocks.push(ContentBlock::Text { text: text.clone() });
                                }
                            }
                        }
                    }
                }
            }
            ResponsesOutputItem::FunctionCall(fc) => {
                let id_str = fc.call_id.as_deref().or(fc.id.as_deref()).unwrap_or("");
                let name = fc.name.as_deref().unwrap_or("");
                let args = fc.arguments.as_deref().unwrap_or("{}");

                if !id_str.is_empty() && !name.is_empty() {
                    if let Ok(id) = ToolUseId::new(id_str) {
                        blocks.push(ContentBlock::ToolUse {
                            id,
                            name: name.to_string(),
                            input_json: args.to_string(),
                        });
                    }
                }
            }
            ResponsesOutputItem::Reasoning(reasoning) => {
                let mut value = serde_json::to_value(reasoning).unwrap();
                value["type"] = json!("reasoning");
                blocks.push(reasoning_block(value));
            }
            ResponsesOutputItem::Unknown => {}
        }
    }
    blocks
}

fn reasoning_block(value: Value) -> ContentBlock {
    let thinking = value
        .get("summary")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    ContentBlock::Thinking {
        thinking,
        state: Some(poem_protocol::ProviderReasoningState {
            format: "openai_responses".into(),
            scope: String::new(),
            value,
        }),
    }
}

fn parse_responses_usage(usage: Option<&ResponsesUsage>) -> Usage {
    match usage {
        Some(u) => Usage {
            input_tokens: u.input_tokens.unwrap_or(0),
            output_tokens: u.output_tokens.unwrap_or(0),
            ..Usage::default()
        },
        None => Usage::default(),
    }
}

fn determine_stop_reason(
    status: Option<&str>,
    incomplete: Option<&ResponsesIncompleteDetails>,
    content_blocks: &[ContentBlock],
) -> String {
    let has_tool_calls = content_blocks
        .iter()
        .any(|b| matches!(b, ContentBlock::ToolUse { .. }));

    match status {
        Some("incomplete") => {
            let reason = incomplete
                .and_then(|d| d.reason.as_deref())
                .unwrap_or("unknown");
            match reason {
                "max_output_tokens" => "max_tokens".to_string(),
                _ => format!("incomplete: {reason}"),
            }
        }
        _ => {
            if has_tool_calls {
                "tool_use".to_string()
            } else {
                "end_turn".to_string()
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Streaming
// ─────────────────────────────────────────────────────────────────────────────

/// Accumulator for Responses API streaming events.
///
/// Streams carry heterogeneous SSE events. Each `response.output_item.added`
/// opens a new item; `response.output_text.delta` and
/// `response.function_call_arguments.delta` append to the in-progress item;
/// `response.output_item.done` seals the item; and `response.completed`
/// delivers the final usage and stop reason.
#[allow(dead_code)]
pub struct ResponsesStreamAccumulator {
    reasoning_items: std::collections::BTreeMap<usize, Value>,
    completed_output: Option<Vec<Value>>,
    failure: Option<String>,
    /// Text accumulated across all message-type output items.
    text: String,
    /// Function calls accumulated across the stream.
    tool_calls: Vec<ResponsesToolCallState>,
    /// Stream events for the caller (tool call started, input delta, etc.).
    stream_events: Vec<crate::ModelStreamEvent>,
    /// The item currently being accumulated (0-based output_index).
    current_output_index: Option<usize>,
    /// The current item's type ("message", "function_call", etc.).
    current_item_type: Option<String>,
    /// The current item's ID.
    #[allow(dead_code)]
    current_item_id: Option<String>,
    /// Per-message content accumulation (output_index → text).
    message_texts: Vec<String>,
}

#[derive(Default)]
#[allow(dead_code)]
struct ResponsesToolCallState {
    id: Option<String>,
    name: Option<String>,
    call_id: Option<String>,
    arguments: String,
    started_emitted: bool,
    arguments_emitted: bool,
    finished_emitted: bool,
}

impl Default for ResponsesStreamAccumulator {
    fn default() -> Self {
        Self {
            reasoning_items: Default::default(),
            completed_output: None,
            failure: None,
            text: String::new(),
            tool_calls: Vec::new(),
            stream_events: Vec::new(),
            current_output_index: None,
            current_item_type: None,
            current_item_id: None,
            message_texts: Vec::new(),
        }
    }
}

impl ResponsesStreamAccumulator {
    /// Apply a raw SSE event string to the accumulator.
    ///
    /// `event_str` is the full `data: {...}\n\n` payload (already stripped
    /// of the `data:` prefix by the caller).
    pub fn apply_event(
        &mut self,
        event_str: &str,
        events: &mut Vec<QueryEvent>,
        usage: &mut Usage,
        stop_reason: &mut Option<String>,
    ) -> bool {
        // Parse the top-level event JSON.
        let Ok(val) = serde_json::from_str::<Value>(event_str) else {
            return false;
        };
        let event_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");

        match event_type {
            "response.output_item.added" => {
                self.on_output_item_added(&val);
            }
            "response.content_part.added" => {
                // New content part; no-op for now.
            }
            "response.reasoning_summary_text.delta" => {
                if let Some(delta) = val.get("delta").and_then(Value::as_str) {
                    events.push(QueryEvent::ThinkingDelta {
                        thinking: delta.into(),
                    });
                }
            }
            "response.output_text.delta" => {
                self.on_text_delta(&val, events);
            }
            "response.output_text.done" => {
                // Text for this part is done; nothing to do here.
            }
            "response.function_call_arguments.delta" => {
                self.on_function_call_args_delta(&val);
            }
            "response.function_call_arguments.done" => {
                // Function call args done; nothing to do here.
            }
            "response.output_item.done" => {
                self.on_output_item_done(&val, events);
            }
            "response.completed" => {
                self.on_completed(&val, usage, stop_reason);
            }
            "response.incomplete" => {
                self.on_completed(&val, usage, stop_reason);
            }
            "response.failed" => {
                self.failure = Some(response_error_message(&val));
            }
            // Ignore unknown event types (e.g. ping, response.created, etc.)
            _ => {}
        }

        true
    }

    fn on_output_item_added(&mut self, val: &Value) {
        let item = val.get("output_index").and_then(Value::as_u64).unwrap_or(0) as usize;
        self.current_output_index = Some(item);
        let item_type = val
            .get("item")
            .and_then(|i| i.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.current_item_type = Some(item_type.clone());

        if item_type == "function_call" {
            while self.tool_calls.len() <= item {
                self.tool_calls.push(ResponsesToolCallState::default());
            }
            if let Some(item_obj) = val.get("item") {
                self.tool_calls[item].id = item_obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.tool_calls[item].name = item_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.tool_calls[item].call_id = item_obj
                    .get("call_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
        }

        // Ensure message_texts has a slot for this output_index.
        while self.message_texts.len() <= item {
            self.message_texts.push(String::new());
        }
    }

    fn on_text_delta(&mut self, val: &Value, events: &mut Vec<QueryEvent>) {
        let delta_text = val.get("delta").and_then(Value::as_str).unwrap_or("");
        if delta_text.is_empty() {
            return;
        }
        let output_index = val.get("output_index").and_then(Value::as_u64).unwrap_or(0) as usize;

        while self.message_texts.len() <= output_index {
            self.message_texts.push(String::new());
        }
        self.message_texts[output_index].push_str(delta_text);

        events.push(QueryEvent::AssistantDelta {
            text: delta_text.to_string(),
        });
    }

    fn on_function_call_args_delta(&mut self, val: &Value) {
        let delta_text = val.get("delta").and_then(Value::as_str).unwrap_or("");
        let output_index = val.get("output_index").and_then(Value::as_u64).unwrap_or(0) as usize;

        while self.tool_calls.len() <= output_index {
            self.tool_calls.push(ResponsesToolCallState::default());
        }
        let state = &mut self.tool_calls[output_index];
        state.arguments.push_str(delta_text);

        // Emit tool call started event once we have both id and name.
        if !state.started_emitted {
            if let (Some(id), Some(name)) = (state.id.as_ref(), state.name.as_ref()) {
                self.stream_events
                    .push(crate::ModelStreamEvent::ToolCallStarted {
                        index: output_index,
                        id: id.clone(),
                        name: name.clone(),
                    });
                state.started_emitted = true;
            }
        }

        // Emit input delta.
        if state.started_emitted {
            self.stream_events
                .push(crate::ModelStreamEvent::ToolCallInputDelta {
                    index: output_index,
                    partial_json: delta_text.to_string(),
                });
            state.arguments_emitted = true;
        }
    }

    fn on_output_item_done(&mut self, val: &Value, _events: &mut Vec<QueryEvent>) {
        if let Some(item) = val.get("item").filter(|item| item["type"] == "reasoning") {
            let index = val["output_index"].as_u64().unwrap_or(0) as usize;
            self.reasoning_items.insert(index, item.clone());
        }
    }

    fn on_completed(&mut self, val: &Value, usage: &mut Usage, stop_reason: &mut Option<String>) {
        // Parse usage from the completed response.
        if let Some(resp) = val.get("response") {
            if let Some(output) = resp.get("output").and_then(Value::as_array) {
                self.completed_output = Some(output.clone());
                for (index, item) in output.iter().enumerate() {
                    if item["type"] == "reasoning" {
                        self.reasoning_items.insert(index, item.clone());
                    }
                }
            }
            if let Some(u) = resp.get("usage") {
                usage.input_tokens = u
                    .get("input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(usage.input_tokens);
                usage.output_tokens = u
                    .get("output_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(usage.output_tokens);
            }
            let status = resp.get("status").and_then(Value::as_str).unwrap_or("");
            let has_tool_calls = self
                .tool_calls
                .iter()
                .any(|tc| tc.id.is_some() && tc.name.is_some());

            let reason = if status == "incomplete" {
                resp.get("incomplete_details")
                    .and_then(|d| d.get("reason"))
                    .and_then(Value::as_str)
                    .map(|r| match r {
                        "max_output_tokens" => "max_tokens".to_string(),
                        _ => format!("incomplete:{r}"),
                    })
                    .unwrap_or_else(|| "max_tokens".to_string())
            } else if has_tool_calls {
                "tool_use".to_string()
            } else {
                "end_turn".to_string()
            };
            *stop_reason = Some(reason);
        }
    }

    /// Drain the accumulated stream events.
    pub fn drain_stream_events(&mut self) -> Vec<crate::ModelStreamEvent> {
        std::mem::take(&mut self.stream_events)
    }

    /// Return the terminal Responses API failure, if the stream reported one.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Convert the accumulator state into canonical [`ContentBlock`]s.
    pub fn into_content_blocks(self) -> Result<Vec<ContentBlock>, ApiError> {
        if let Some(output) = self.completed_output {
            let items: Vec<ResponsesOutputItem> =
                serde_json::from_value(Value::Array(output.clone())).map_err(|error| {
                    ApiError::Parse {
                        reason: error.to_string(),
                    }
                })?;
            let mut blocks = parse_output_blocks(&items);
            let mut native = output
                .into_iter()
                .filter(|item| item["type"] == "reasoning");
            for block in &mut blocks {
                if matches!(block, ContentBlock::Thinking { .. }) {
                    if let Some(value) = native.next() {
                        *block = reasoning_block(value);
                    }
                }
            }
            return Ok(blocks);
        }
        let mut blocks = self
            .reasoning_items
            .into_values()
            .map(reasoning_block)
            .collect::<Vec<_>>();

        // Concatenate all message texts.
        let all_text = self.message_texts.join("");
        if !all_text.is_empty() {
            blocks.push(ContentBlock::Text { text: all_text });
        }

        // Convert tool calls.
        for (index, tc) in self.tool_calls.into_iter().enumerate() {
            let id_str = tc.call_id.as_deref().or(tc.id.as_deref()).unwrap_or("");
            let name = tc.name.as_deref().unwrap_or("");
            if id_str.is_empty() || name.is_empty() {
                tracing::warn!(
                    index,
                    has_call_id = tc.call_id.is_some(),
                    has_id = tc.id.is_some(),
                    has_name = tc.name.is_some(),
                    "dropping Responses API tool call without call_id or name"
                );
                continue;
            }
            let id = ToolUseId::new(id_str).map_err(|e| ApiError::Parse {
                reason: t_with_params(
                    "api.openaiToolCallInvalidId",
                    &[("index", &index.to_string()), ("error", &e.to_string())],
                ),
            })?;
            let arguments = if tc.arguments.is_empty() {
                "{}".to_string()
            } else {
                // Validate JSON.
                serde_json::from_str::<Value>(&tc.arguments).map_err(|e| ApiError::Parse {
                    reason: t_with_params(
                        "api.openaiToolCallArgumentsNotJson",
                        &[("index", &index.to_string()), ("error", &e.to_string())],
                    ),
                })?;
                tc.arguments
            };
            blocks.push(ContentBlock::ToolUse {
                id,
                name: name.to_string(),
                input_json: arguments,
            });
        }

        Ok(blocks)
    }
}

fn response_error_message(event: &Value) -> String {
    let response = event.get("response").unwrap_or(event);
    response
        .pointer("/error/message")
        .or_else(|| event.pointer("/error/message"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            response
                .pointer("/error/code")
                .or_else(|| event.pointer("/error/code"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "The Responses API returned response.failed".to_string())
}

/// Process a Responses API SSE buffer.
pub fn process_sse_buffer(
    buffer: &mut String,
    flush_remainder: bool,
    events: &mut Vec<QueryEvent>,
    accumulator: &mut ResponsesStreamAccumulator,
    usage: &mut Usage,
    stop_reason: &mut Option<String>,
) {
    // SSE boundary: look for "\n\n" or "\r\n\r\n".
    while let Some(event_end) = find_sse_event_boundary(buffer) {
        let event_str = buffer[..event_end].to_string();
        *buffer = buffer[event_end..].to_string();

        for line in event_str.lines() {
            let line = line.trim_end_matches('\r');
            if let Some(json_str) = line.strip_prefix("data:").map(str::trim_start) {
                if json_str.trim() == "[DONE]" {
                    continue;
                }
                accumulator.apply_event(json_str, events, usage, stop_reason);
            }
        }
    }
    if flush_remainder && !buffer.trim().is_empty() {
        let event_str = std::mem::take(buffer);
        for line in event_str.lines() {
            let line = line.trim_end_matches('\r');
            if let Some(json_str) = line.strip_prefix("data:").map(str::trim_start) {
                if json_str.trim() == "[DONE]" {
                    continue;
                }
                accumulator.apply_event(json_str, events, usage, stop_reason);
            }
        }
    }
}

/// Process a Responses API SSE buffer and forward events through a callback.
///
/// Mirrors the OpenAI-chat pattern: newly produced canonical events and
/// structured tool-call stream events are emitted to the callback so the
/// caller can render them in real time.
pub fn process_sse_buffer_with_callback(
    buffer: &mut String,
    flush_remainder: bool,
    events: &mut Vec<QueryEvent>,
    accumulator: &mut ResponsesStreamAccumulator,
    usage: &mut Usage,
    stop_reason: &mut Option<String>,
    mut callback: Option<&mut crate::ModelEventCallback<'_>>,
) {
    let before = events.len();
    process_sse_buffer(
        buffer,
        flush_remainder,
        events,
        accumulator,
        usage,
        stop_reason,
    );
    if let Some(callback) = callback.as_deref_mut() {
        for event in &events[before..] {
            callback(&crate::ModelStreamEvent::Query(event.clone()));
        }
        for event in accumulator.drain_stream_events() {
            callback(&event);
        }
    } else {
        let _ = accumulator.drain_stream_events();
    }
}

/// Find SSE event boundary (same logic as in provider.rs).
fn find_sse_event_boundary(buffer: &str) -> Option<usize> {
    if let Some(pos) = buffer.find("\r\n\r\n") {
        return Some(pos + 4);
    }
    if let Some(pos) = buffer.find("\n\n") {
        return Some(pos + 2);
    }
    if let Some(pos) = buffer.find("\r\r") {
        return Some(pos + 2);
    }
    None
}

// ─────────────────────────────────────────────────────────────────────────────
// Helpers
// ─────────────────────────────────────────────────────────────────────────────

/// Check whether the provider should use the Responses API path.
pub fn should_use_responses(provider_name: &str, base_url: &str, model: &str) -> bool {
    let url_lower = base_url.to_ascii_lowercase();
    let name_lower = provider_name.trim().to_ascii_lowercase();

    // URL path explicitly targets responses endpoint.
    if url_lower.contains("/v1/responses") || url_lower.ends_with("/responses") {
        return true;
    }
    // Responses-only model names.
    let model_lower = model.trim().to_ascii_lowercase();
    if model_lower.starts_with("codex")
        || model_lower.starts_with("gpt-5")
        || model_lower.starts_with("o1-")
        || model_lower.starts_with("o3-")
        || model_lower.starts_with("o4-")
        || model_lower == "o1"
        || model_lower == "o3"
        || model_lower == "o4"
    {
        return true;
    }
    // Explicit provider name.
    if name_lower == "responses" || name_lower == "openai-responses" {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::ContentBlock;

    #[test]
    fn encrypted_reasoning_survives_storage_and_native_replay_in_output_order() {
        let config = RealProviderConfig::default();
        let native = json!({"type":"reasoning","id":"rs_opaque","summary":[],"encrypted_content":"ciphertext+/=","vendor_extension":{"version":2}});
        let mut accumulator = ResponsesStreamAccumulator::default();
        accumulator.on_completed(&json!({"response":{"status":"completed","output":[
            {"type":"message","content":[{"type":"output_text","text":"before"}]}, native.clone(),
            {"type":"function_call","call_id":"call_1","name":"Read","arguments":"{}"}
        ]}}), &mut Usage::default(), &mut None);
        let mut blocks = accumulator.into_content_blocks().unwrap();
        assert!(matches!(&blocks[0], ContentBlock::Text { text } if text == "before"));
        if let ContentBlock::Thinking {
            state: Some(state), ..
        } = &mut blocks[1]
        {
            state.scope =
                super::super::convert::reasoning_scope(&config, "gpt-5", "openai_responses");
            assert_eq!(state.value, native);
        } else {
            panic!("missing opaque state");
        }
        let message = Message::new(MessageRole::Assistant, blocks);
        let stored = serde_json::to_vec(&message).unwrap();
        let restored: Message = serde_json::from_slice(&stored).unwrap();
        let request = ModelRequest::new(
            poem_protocol::SessionId::new("opaque").unwrap(),
            "gpt-5",
            vec![restored],
        )
        .unwrap();
        let input = build_input_items(&request, &config).unwrap();
        assert_eq!(input[1], native);
        assert_eq!(input[2]["call_id"], "call_1");
        let mut other = config.clone();
        other.api_key = "another-account".into();
        assert!(
            !build_input_items(&request, &other)
                .unwrap()
                .iter()
                .any(|item| item["type"] == "reasoning")
        );
        assert_eq!(build_input_items(&request, &config).unwrap()[1], native);
    }

    #[test]
    fn test_responses_endpoint() {
        assert_eq!(
            responses_endpoint_from_base_url("https://api.openai.com"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            responses_endpoint_from_base_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            responses_endpoint_from_base_url("https://api.openai.com/v1/responses"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            responses_endpoint_from_base_url("https://gw.example/"),
            "https://gw.example/v1/responses"
        );
    }

    #[test]
    fn test_should_use_responses() {
        assert!(should_use_responses(
            "openai",
            "https://api.openai.com/v1/responses",
            "gpt-4"
        ));
        assert!(should_use_responses(
            "openai",
            "https://api.openai.com",
            "gpt-5"
        ));
        assert!(should_use_responses(
            "openai",
            "https://api.openai.com",
            "codex-mini-latest"
        ));
        assert!(should_use_responses(
            "openai",
            "https://api.openai.com",
            "o3-mini"
        ));
        assert!(!should_use_responses(
            "openai",
            "https://api.openai.com",
            "gpt-4o"
        ));
        assert!(!should_use_responses(
            "openai",
            "https://api.openai.com",
            "deepseek-chat"
        ));
    }

    #[test]
    fn test_parse_non_stream_response() {
        let body = r#"{
            "id": "resp_123",
            "status": "completed",
            "output": [
                {
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "Hello!"}],
                    "status": "completed"
                }
            ],
            "usage": {"input_tokens": 5, "output_tokens": 2, "total_tokens": 7}
        }"#;
        let sid = poem_protocol::SessionId::new("test").unwrap();
        let resp = parse_non_stream_response(&sid, body).unwrap();
        // Non-stream responses produce a Message event, not individual deltas.
        let msg = resp.events.iter().find_map(|e| {
            if let QueryEvent::Message { message } = e {
                Some(message)
            } else {
                None
            }
        });
        let blocks = msg.map(|m| m.content.as_slice()).unwrap_or(&[]);
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, ContentBlock::Text { text } if text == "Hello!"))
        );
        assert_eq!(resp.stop_reason.as_deref(), Some("end_turn"));
    }

    #[test]
    fn failed_non_stream_response_is_returned_as_an_error() {
        let sid = poem_protocol::SessionId::new("failed-response").unwrap();
        let result = parse_non_stream_response(
            &sid,
            r#"{"status":"failed","error":{"message":"permission denied"},"output":[]}"#,
        );
        assert!(
            matches!(result, Err(ApiError::Http { reason }) if reason.contains("permission denied"))
        );
    }

    #[test]
    fn incomplete_stream_response_preserves_output_usage_and_stop_reason() {
        let mut accumulator = ResponsesStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let mut events = Vec::new();
        assert!(accumulator.apply_event(
            r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","content":[{"type":"output_text","text":"partial"}]}],"usage":{"input_tokens":7,"output_tokens":9}}}"#,
            &mut events,
            &mut usage,
            &mut stop_reason,
        ));
        assert_eq!(usage.input_tokens, 7);
        assert_eq!(usage.output_tokens, 9);
        assert_eq!(stop_reason.as_deref(), Some("max_tokens"));
        let blocks = accumulator.into_content_blocks().unwrap();
        assert!(matches!(&blocks[0], ContentBlock::Text { text } if text == "partial"));
    }

    #[test]
    fn failed_stream_response_exposes_provider_error() {
        let mut accumulator = ResponsesStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let mut events = Vec::new();
        accumulator.apply_event(
            r#"{"type":"response.failed","response":{"status":"failed","error":{"message":"dispatch denied"}}}"#,
            &mut events,
            &mut usage,
            &mut stop_reason,
        );
        assert_eq!(accumulator.failure(), Some("dispatch denied"));
    }

    #[test]
    fn test_parse_non_stream_response_with_tool_calls() {
        let body = r#"{
            "id": "resp_456",
            "status": "completed",
            "output": [
                {
                    "type": "function_call",
                    "id": "fc_1",
                    "name": "Read",
                    "arguments": "{\"path\":\"/tmp/test\"}",
                    "call_id": "call_abc",
                    "status": "completed"
                }
            ],
            "usage": {"input_tokens": 10, "output_tokens": 3}
        }"#;
        let sid = poem_protocol::SessionId::new("test").unwrap();
        let resp = parse_non_stream_response(&sid, body).unwrap();
        assert_eq!(resp.stop_reason.as_deref(), Some("tool_use"));
        // Extract the Message event's content blocks.
        let msg_events: Vec<_> = resp
            .events
            .iter()
            .filter_map(|e| {
                if let QueryEvent::Message { message } = e {
                    Some(message)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(msg_events.len(), 1);
        let blocks = &msg_events[0].content;
        assert_eq!(blocks.len(), 1);
        if let ContentBlock::ToolUse {
            id,
            name,
            input_json,
        } = &blocks[0]
        {
            assert_eq!(id.as_str(), "call_abc");
            assert_eq!(name, "Read");
            assert!(input_json.contains("/tmp/test"));
        } else {
            panic!("expected ToolUse block");
        }
    }

    #[test]
    fn test_build_input_items_roundtrip() {
        let assistant_msg = Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id: ToolUseId::new("call_123").unwrap(),
                name: "Read".to_string(),
                input_json: r#"{"p":"a"}"#.to_string(),
            }],
        );
        let result_msg = Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("call_123").unwrap(),
                content: "file content".to_string(),
                is_error: false,
            }],
        );
        let request = ModelRequest::new(
            poem_protocol::SessionId::new("t").unwrap(),
            "gpt-5",
            vec![
                Message::text(MessageRole::User, "read the file"),
                assistant_msg,
                result_msg,
                Message::text(MessageRole::User, "done"),
            ],
        )
        .unwrap();
        let config = RealProviderConfig::default();
        let body = build_responses_request(&request, &config).unwrap();
        let input = body.get("input").unwrap().as_array().unwrap();
        // Should have: user text, function_call, function_call_output, user text
        assert!(input.iter().any(|i| i["type"] == "function_call"));
        assert!(input.iter().any(|i| i["type"] == "function_call_output"));
    }

    #[test]
    fn test_build_input_items_empty_tool_result_is_skipped() {
        // An empty tool result should still produce a function_call_output.
        let assistant_msg = Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id: ToolUseId::new("c1").unwrap(),
                name: "Exec".to_string(),
                input_json: r#"{"cmd":"echo"}"#.to_string(),
            }],
        );
        let result_msg = Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("c1").unwrap(),
                content: String::new(),
                is_error: false,
            }],
        );
        let request = ModelRequest::new(
            poem_protocol::SessionId::new("t2").unwrap(),
            "gpt-5",
            vec![assistant_msg, result_msg],
        )
        .unwrap();
        let config = RealProviderConfig::default();
        let body = build_responses_request(&request, &config).unwrap();
        let input = body.get("input").unwrap().as_array().unwrap();
        assert!(input.iter().any(|i| i["type"] == "function_call_output"));
    }
}

#[cfg(test)]
mod reported_empty_input_regressions {
    use super::*;
    #[test]
    fn instructions_only_request_is_rejected_before_http() {
        let request = ModelRequest::new(
            poem_protocol::SessionId::new("empty-response").unwrap(),
            "gpt-5",
            vec![Message::text(MessageRole::System, "system only")],
        )
        .unwrap();
        assert!(matches!(
            build_responses_request(&request, &RealProviderConfig::default()),
            Err(ApiError::InvalidRequest { .. })
        ));
    }
    #[test]
    fn fresh_subagent_task_is_present_on_responses_wire() {
        let request = ModelRequest::new(
            poem_protocol::SessionId::new("fresh-subagent").unwrap(),
            "gpt-5",
            vec![
                Message::text(MessageRole::System, "agent instructions"),
                Message::text(MessageRole::User, "inspect the workspace"),
            ],
        )
        .unwrap();
        let body = build_responses_request(&request, &RealProviderConfig::default()).unwrap();
        assert_eq!(
            body["input"][0]["content"][0]["text"],
            "inspect the workspace"
        );
    }
}
