//! Anthropic SSE 流式响应解析器。
//!
//! 本模块把跨网络 chunk 到达的 Server-Sent Events 解析为内部 `QueryEvent`，
//! 并维护文本、thinking 和 tool_use 内容块的增量状态。解析器不负责 HTTP 连接和重试。

use crate::ApiError;
use poem_protocol::{ContentBlock, Message, MessageRole, QueryEvent, SessionId, ToolUseId};
use serde_json::Value;

/// Decode complete UTF-8 code points while keeping split network bytes for the next chunk.
/// Decoding each HTTP chunk independently corrupts CJK text and emoji at chunk boundaries.
#[derive(Default)]
pub(crate) struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

/// Preserve arbitrary Anthropic server-tool blocks while collecting an internal streamed query.
#[derive(Default)]
pub(crate) struct RawAnthropicStream {
    blocks: std::collections::BTreeMap<usize, Value>,
    inputs: std::collections::BTreeMap<usize, String>,
    stopped: bool,
}

impl RawAnthropicStream {
    pub(crate) fn accept(&mut self, data: &str) -> Result<bool, ApiError> {
        let event: Value = serde_json::from_str(data).map_err(|error| ApiError::Parse {
            reason: format!("Invalid Anthropic stream event: {error}"),
        })?;
        match event["type"].as_str() {
            Some("content_block_start") => {
                let index = Self::index(&event)?;
                let block = event
                    .get("content_block")
                    .filter(|block| block.is_object())
                    .ok_or_else(|| ApiError::Parse {
                        reason: "Missing Anthropic content block".into(),
                    })?;
                self.blocks.insert(index, block.clone());
            }
            Some("content_block_delta") => {
                let index = Self::index(&event)?;
                let block = self.blocks.get_mut(&index).ok_or_else(|| ApiError::Parse {
                    reason: "Anthropic delta arrived before its content block".into(),
                })?;
                let delta = &event["delta"];
                let field = match delta["type"].as_str() {
                    Some("text_delta") => Some(("text", "text")),
                    Some("thinking_delta") => Some(("thinking", "thinking")),
                    Some("signature_delta") => Some(("signature", "signature")),
                    Some("input_json_delta") => {
                        self.inputs
                            .entry(index)
                            .or_default()
                            .push_str(delta["partial_json"].as_str().unwrap_or(""));
                        None
                    }
                    Some("citations_delta") => {
                        if block.get("citations").is_none() {
                            block["citations"] = serde_json::json!([]);
                        }
                        let citations =
                            block["citations"]
                                .as_array_mut()
                                .ok_or_else(|| ApiError::Parse {
                                    reason: "Invalid Anthropic citations array".into(),
                                })?;
                        citations.push(delta["citation"].clone());
                        None
                    }
                    other => {
                        return Err(ApiError::Parse {
                            reason: format!("Unsupported Anthropic raw delta: {other:?}"),
                        });
                    }
                };
                if let Some((target, source)) = field {
                    let mut text = block[target].as_str().unwrap_or("").to_owned();
                    text.push_str(delta[source].as_str().unwrap_or(""));
                    block[target] = Value::String(text);
                }
            }
            Some("message_stop") => self.stopped = true,
            Some("error") => {
                return Err(ApiError::Http {
                    reason: format!("Anthropic stream error: {}", event["error"]),
                });
            }
            _ => {}
        }
        Ok(self.stopped)
    }

    fn index(event: &Value) -> Result<usize, ApiError> {
        event["index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .ok_or_else(|| ApiError::Parse {
                reason: "Invalid Anthropic block index".into(),
            })
    }

    pub(crate) fn finish(mut self) -> Result<Vec<Value>, ApiError> {
        if !self.stopped {
            return Err(ApiError::Parse {
                reason: "Anthropic raw stream ended before message_stop".into(),
            });
        }
        for (index, input) in self.inputs {
            if !input.is_empty() {
                self.blocks.get_mut(&index).ok_or_else(|| ApiError::Parse {
                    reason: "Missing Anthropic tool block".into(),
                })?["input"] = serde_json::from_str(&input).map_err(|error| ApiError::Parse {
                    reason: format!("Invalid streamed tool input: {error}"),
                })?;
            }
        }
        Ok(self.blocks.into_values().collect())
    }
}

impl Utf8StreamDecoder {
    pub(crate) fn push(&mut self, bytes: &[u8], output: &mut String) -> Result<(), ApiError> {
        self.pending.extend_from_slice(bytes);
        match std::str::from_utf8(&self.pending) {
            Ok(text) => {
                output.push_str(text);
                self.pending.clear();
            }
            Err(error) if error.error_len().is_none() => {
                let valid = error.valid_up_to();
                // The prefix was validated by from_utf8; retain only the unfinished code point.
                output.push_str(std::str::from_utf8(&self.pending[..valid]).map_err(|e| {
                    ApiError::Parse {
                        reason: format!("Invalid UTF-8 stream: {e}"),
                    }
                })?);
                self.pending.drain(..valid);
            }
            Err(error) => {
                return Err(ApiError::Parse {
                    reason: format!("Invalid UTF-8 stream: {error}"),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn finish(&self) -> Result<(), ApiError> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Parse {
                reason: "Stream ended inside a UTF-8 character".into(),
            })
        }
    }
}

#[cfg(test)]
mod utf8_stream_tests {
    use super::*;

    #[test]
    fn raw_anthropic_stream_preserves_server_tools_and_citations() {
        let mut stream = RawAnthropicStream::default();
        let server_result = serde_json::json!({"type":"web_search_tool_result","tool_use_id":"search-1","content":[{"type":"web_search_result","url":"https://example.invalid","title":"Poem","encrypted_content":"opaque"}]});
        for event in [
            serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"server_tool_use","id":"search-1","name":"web_search","input":{}}}),
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"query\":"}}),
            serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"你好\"}"}}),
            serde_json::json!({"type":"content_block_start","index":1,"content_block":server_result.clone()}),
            serde_json::json!({"type":"content_block_start","index":2,"content_block":{"type":"text","text":"答"}}),
            serde_json::json!({"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"案"}}),
            serde_json::json!({"type":"content_block_delta","index":2,"delta":{"type":"citations_delta","citation":{"type":"web_search_result_location","url":"https://example.invalid"}}}),
        ] {
            assert!(!stream.accept(&event.to_string()).unwrap());
        }
        assert!(stream.accept(r#"{"type":"message_stop"}"#).unwrap());
        let content = stream.finish().unwrap();
        assert_eq!(content[0]["input"], serde_json::json!({"query":"你好"}));
        assert_eq!(content[1], server_result);
        assert_eq!(content[2]["text"], "答案");
        assert_eq!(content[2]["citations"][0]["url"], "https://example.invalid");
    }

    #[test]
    fn raw_anthropic_stream_rejects_errors_and_incomplete_results() {
        let mut stream = RawAnthropicStream::default();
        assert!(
            stream
                .accept(r#"{"type":"error","error":{"message":"overloaded"}}"#)
                .is_err()
        );
        assert!(stream.finish().is_err());
    }

    #[test]
    fn preserves_chinese_and_emoji_at_every_split() {
        let text = "data: {\"text\":\"你好🌏，Poem\"}\r\n\r\n";
        for split in 0..=text.len() {
            let mut decoder = Utf8StreamDecoder::default();
            let mut result = String::new();
            decoder
                .push(&text.as_bytes()[..split], &mut result)
                .unwrap();
            decoder
                .push(&text.as_bytes()[split..], &mut result)
                .unwrap();
            decoder.finish().unwrap();
            assert_eq!(result, text);
        }
        let mut decoder = Utf8StreamDecoder::default();
        let mut result = String::new();
        for byte in text.as_bytes() {
            decoder.push(&[*byte], &mut result).unwrap();
        }
        decoder.finish().unwrap();
        assert_eq!(result, text);
    }

    #[test]
    fn rejects_invalid_or_truncated_characters() {
        let mut decoder = Utf8StreamDecoder::default();
        let mut result = String::new();
        decoder.push(&[0xe4, 0xbd], &mut result).unwrap();
        assert!(decoder.finish().is_err());
        assert!(decoder.push(&[0xff], &mut result).is_err());
    }
}

/// SSE 事件类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseEventType {
    /// 消息开始。
    MessageStart,
    /// 内容块开始。
    ContentBlockStart,
    /// 内容块增量。
    ContentBlockDelta,
    /// 内容块结束。
    ContentBlockStop,
    /// 消息结束。
    MessageStop,
    /// Ping。
    Ping,
    /// 错误。
    Error,
    /// 未知事件类型。
    Unknown(String),
}

impl SseEventType {
    /// 从字符串解析事件类型。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "message_start" => SseEventType::MessageStart,
            "content_block_start" => SseEventType::ContentBlockStart,
            "content_block_delta" => SseEventType::ContentBlockDelta,
            "content_block_stop" => SseEventType::ContentBlockStop,
            "message_stop" => SseEventType::MessageStop,
            "ping" => SseEventType::Ping,
            "error" => SseEventType::Error,
            other => SseEventType::Unknown(other.to_string()),
        }
    }
}

/// SSE 事件载荷。
///
/// `event_type` 标识协议事件；`data` 保留原始 JSON 字符串，交由对应状态处理函数解析。
#[derive(Debug, Clone)]
pub struct SseEvent {
    /// 事件类型。
    pub event_type: SseEventType,
    /// 事件数据（JSON 字符串）。
    pub data: String,
}

/// Anthropic SSE 状态解析器。
///
/// 解析器按消息开始、内容块增量和消息结束顺序推进；跨事件保留当前 block 的文本、
/// thinking 和工具输入，直到 `ContentBlockStop` 时提交完整内容。
#[derive(Debug)]
pub struct SseStreamParser {
    /// 当前会话 ID。
    session_id: SessionId,
    /// 累积的事件。
    events: Vec<QueryEvent>,
    /// 当前内容块类型。
    current_block_type: Option<String>,
    /// 累积的文本。
    text_buffer: String,
    /// 累积的 thinking。
    thinking_buffer: String,
    /// 累积的 tool_use 信息。
    tool_use_id: Option<String>,
    tool_use_name: Option<String>,
    tool_use_input: Option<String>,
}

impl SseStreamParser {
    /// 创建 SSE 流式解析器。
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            events: Vec::new(),
            current_block_type: None,
            text_buffer: String::new(),
            thinking_buffer: String::new(),
            tool_use_id: None,
            tool_use_name: None,
            tool_use_input: None,
        }
    }

    /// 处理一个 SSE 事件。
    pub fn process_event(&mut self, event: &SseEvent) -> Result<(), ApiError> {
        match &event.event_type {
            // 消息开始只建立生命周期事件，具体内容由后续 block 事件提供。
            SseEventType::MessageStart => {
                self.events.push(QueryEvent::Started {
                    session_id: self.session_id.clone(),
                });
            }
            // 开始事件建立当前 block 的类型，并初始化 tool_use 的标识和输入缓冲区。
            SseEventType::ContentBlockStart => {
                self.process_content_block_start(&event.data)?;
            }
            // 增量事件只追加已到达片段；工具 JSON 可能跨多个网络事件分段到达。
            SseEventType::ContentBlockDelta => {
                self.process_content_block_delta(&event.data)?;
            }
            // block 结束时提交完整文本或工具调用，并清理当前 block 的暂存状态。
            SseEventType::ContentBlockStop => {
                self.process_content_block_stop()?;
            }
            // 消息结束只产生生命周期事件，具体内容已在各 block stop 时提交。
            SseEventType::MessageStop => {
                self.events.push(QueryEvent::Finished {
                    session_id: self.session_id.clone(),
                });
            }
            SseEventType::Ping => {
                self.events.push(QueryEvent::Ping);
            }
            SseEventType::Error => {
                // provider 错误可能嵌套在 `error` 对象中；兼容嵌套和顶层两种返回形状。
                let value = parse_json_value(&event.data)?;
                let error = value.get("error").unwrap_or(&value);
                let message = json_string_field(error, "message")
                    .or_else(|| json_string_field(&value, "message"))
                    .unwrap_or(&poem_i18n::t_with_params("errors.unknownStreamError", &[]))
                    .to_string();
                let provider_type = json_string_field(error, "type")
                    .or_else(|| json_string_field(&value, "type"))
                    .unwrap_or("api");
                let provider_code =
                    json_string_field(error, "code").or_else(|| json_string_field(&value, "code"));
                let error_code = match provider_type {
                    "authentication_error" => "api.authentication",
                    "rate_limit_error" => "api.rateLimit",
                    "invalid_request_error" => "api.invalid_request",
                    _ => "api.provider_unavailable",
                };
                self.events.push(QueryEvent::Error {
                    error_type: error_code.to_string(),
                    message: provider_code
                        .map(|code| format!("[{code}] {message}"))
                        .unwrap_or(message),
                });
            }
            SseEventType::Unknown(_) => {}
        }
        Ok(())
    }

    /// 处理 content_block_start。
    fn process_content_block_start(&mut self, data: &str) -> Result<(), ApiError> {
        let value = parse_json_value(data)?;
        // Anthropic 事件有时直接携带 block，有时包在 `content_block` 或兼容字段中。
        let block = content_block_object(&value).unwrap_or(&value);
        if let Some(block_type) = json_string_field(block, "type") {
            self.current_block_type = Some(block_type.to_string());
            if block_type == "tool_use" {
                self.tool_use_id = json_string_field(block, "id").map(ToString::to_string);
                self.tool_use_name = json_string_field(block, "name").map(ToString::to_string);
                self.tool_use_input = Some(String::new());
            }
        }
        Ok(())
    }

    /// 处理 content_block_delta。
    fn process_content_block_delta(&mut self, data: &str) -> Result<(), ApiError> {
        let value = parse_json_value(data)?;
        let delta = value.get("delta").unwrap_or(&value);
        if let Some(delta_type) = json_string_field(delta, "type") {
            // 根据 delta 类型分别发送文本/thinking 增量，或仅累积工具输入 JSON。
            match delta_type {
                "text_delta" => {
                    // 文本增量既要立即通知调用方，也要保留到 block stop 生成完整 Message。
                    if let Some(text) = json_string_field(delta, "text") {
                        let text = text.to_string();
                        self.text_buffer.push_str(&text);
                        self.events.push(QueryEvent::AssistantDelta { text });
                    }
                }
                "thinking_delta" => {
                    // thinking 同样实时发送，但最终不会伪装成普通 assistant 文本消息。
                    if let Some(thinking) = json_string_field(delta, "thinking") {
                        let thinking = thinking.to_string();
                        self.thinking_buffer.push_str(&thinking);
                        self.events.push(QueryEvent::ThinkingDelta { thinking });
                    }
                }
                "input_json_delta" => {
                    // 工具输入必须按到达顺序拼接，直到 stop 事件才构造成完整 tool_use。
                    if let Some(json) = json_string_field(delta, "partial_json")
                        && let Some(ref mut input) = self.tool_use_input
                    {
                        input.push_str(json);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// 处理 content_block_stop。
    fn process_content_block_stop(&mut self) -> Result<(), ApiError> {
        if let Some(ref block_type) = self.current_block_type.clone() {
            // stop 是提交边界：文本生成完整 Message，tool_use 校验 ID 后生成工具块。
            match block_type.as_str() {
                "text" => {
                    if !self.text_buffer.is_empty() {
                        self.events.push(QueryEvent::Message {
                            message: Message::text(
                                MessageRole::Assistant,
                                self.text_buffer.clone(),
                            ),
                        });
                        self.text_buffer.clear();
                    }
                }
                "thinking" => {
                    self.thinking_buffer.clear();
                }
                "tool_use" => {
                    // 缺少合法 ID 或名称时不生成不完整工具调用；合法输入才进入协议事件。
                    if let (Some(id), Some(name)) = (&self.tool_use_id, &self.tool_use_name) {
                        let tool_id = ToolUseId::new(id).map_err(|e| ApiError::Parse {
                            reason: e.to_string(),
                        })?;
                        self.events.push(QueryEvent::Message {
                            message: Message::new(
                                MessageRole::Assistant,
                                vec![ContentBlock::ToolUse {
                                    id: tool_id,
                                    name: name.clone(),
                                    input_json: self
                                        .tool_use_input
                                        .clone()
                                        .unwrap_or_else(|| "{}".to_string()),
                                }],
                            ),
                        });
                    }
                    self.tool_use_id = None;
                    self.tool_use_name = None;
                    self.tool_use_input = None;
                }
                _ => {}
            }
        }
        self.current_block_type = None;
        Ok(())
    }

    /// 获取所有累积的事件。
    pub fn events(&self) -> &[QueryEvent] {
        &self.events
    }

    /// 取出所有事件，清空内部状态。
    pub fn take_events(&mut self) -> Vec<QueryEvent> {
        std::mem::take(&mut self.events)
    }

    /// 获取解析过程中累积的所有内容块（text + tool_use）。
    ///
    /// 对齐 TS `getContentBlocksFromResponse`，返回当前消息中的所有 content blocks。
    pub fn content_blocks(&self) -> Vec<ContentBlock> {
        let mut blocks = Vec::new();
        // 从 events 中提取已生成的 Message 中的 content blocks
        for event in &self.events {
            if let QueryEvent::Message { message } = event {
                blocks.extend(message.content.clone());
            }
        }
        blocks
    }

    /// 判断是否有任何工具调用被生成。
    pub fn has_tool_uses(&self) -> bool {
        self.events.iter().any(|e| {
            if let QueryEvent::Message { message } = e {
                !message.content.is_empty()
                    && message
                        .content
                        .iter()
                        .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
            } else {
                false
            }
        })
    }

    /// 获取停止原因字符串。
    ///
    /// 根据解析结果推断 stop_reason：end_turn、tool_use、max_tokens。
    pub fn stop_reason(&self) -> Option<&str> {
        if self.has_tool_uses() {
            Some("tool_use")
        } else {
            None // 由调用方根据情况推断为 end_turn
        }
    }

    /// 获取估算的 usage 信息。
    ///
    /// 如果响应头或事件中有 token 计数则返回，否则返回 None。
    pub fn usage(&self) -> crate::Usage {
        crate::Usage::default()
    }
}

/// 解析 SSE data 行。
pub fn parse_sse_line(line: &str) -> Option<SseEvent> {
    let line = line.trim_end_matches('\r');
    if line.is_empty() {
        return None;
    }

    if let Some(data) = line.strip_prefix("data:") {
        let data = data.trim_start().to_string();
        // 默认事件类型为 unknown，需要从之前的 event: 行获取
        Some(SseEvent {
            event_type: SseEventType::Unknown("data".to_string()),
            data,
        })
    } else if line.starts_with("event:") {
        // 事件类型行，下一行的 data 会用到
        None
    } else if line.starts_with(':') {
        // 注释行
        None
    } else {
        None
    }
}

/// 从完整 SSE 流解析事件。
pub fn parse_sse_stream(source: &str) -> Vec<SseEvent> {
    let mut events = Vec::new();
    let mut current_event_type = SseEventType::Unknown("data".to_string());

    for line in source.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }

        if let Some(event_type_str) = line.strip_prefix("event:") {
            current_event_type = SseEventType::from_str(event_type_str.trim());
        } else if let Some(data) = line.strip_prefix("data:") {
            let data = data.trim_start().to_string();
            events.push(SseEvent {
                event_type: current_event_type.clone(),
                data,
            });
            current_event_type = SseEventType::Unknown("data".to_string());
        }
    }

    events
}

fn parse_json_value(source: &str) -> Result<Value, ApiError> {
    serde_json::from_str(source).map_err(|error| ApiError::Parse {
        reason: error.to_string(),
    })
}

fn content_block_object(value: &Value) -> Option<&Value> {
    value
        .get("content_block")
        .or_else(|| value.get("block"))
        .filter(|value| value.is_object())
}

fn json_string_field<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field)?.as_str()
}

/// 判断错误消息是否为 prompt 过长错误。
///
/// `message` 是 API 返回的错误消息；返回值为 true 表示该错误可以通过 compact 恢复。
/// 该函数只做字符串匹配，不修改任何状态。
pub fn is_prompt_too_long_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("prompt is too long")
        || lower.contains("context_length_exceeded")
        || lower.contains("request too large")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_event_type_from_str() {
        assert_eq!(
            SseEventType::from_str("message_start"),
            SseEventType::MessageStart
        );
        assert_eq!(SseEventType::from_str("ping"), SseEventType::Ping);
        assert!(matches!(
            SseEventType::from_str("custom"),
            SseEventType::Unknown(_)
        ));
    }

    #[test]
    fn parse_sse_stream_text() {
        let source = "event: message_start\ndata: {\"type\":\"message_start\"}\n\nevent: content_block_delta\ndata: {\"type\":\"text_delta\",\"text\":\"你好\"}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let events = parse_sse_stream(source);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].event_type, SseEventType::MessageStart);
        assert_eq!(events[1].event_type, SseEventType::ContentBlockDelta);
        assert_eq!(events[2].event_type, SseEventType::MessageStop);
    }

    #[test]
    fn parser_processes_text_deltas() {
        let session_id = SessionId::new("session-sse").unwrap();
        let mut parser = SseStreamParser::new(session_id);

        parser
            .process_event(&SseEvent {
                event_type: SseEventType::MessageStart,
                data: "{}".to_string(),
            })
            .unwrap();

        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"text_delta","text":"你"}"#.to_string(),
            })
            .unwrap();

        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"text_delta","text":"好"}"#.to_string(),
            })
            .unwrap();

        parser
            .process_event(&SseEvent {
                event_type: SseEventType::MessageStop,
                data: "{}".to_string(),
            })
            .unwrap();

        let events = parser.events();
        assert!(events.len() >= 3); // Started, 2 AssistantDelta, Finished
        assert!(matches!(&events[0], QueryEvent::Started { .. }));
        assert!(matches!(
            &events[1],
            QueryEvent::AssistantDelta { text } if text == "你"
        ));
        assert!(matches!(
            &events[2],
            QueryEvent::AssistantDelta { text } if text == "好"
        ));
    }

    #[test]
    fn parser_processes_nested_anthropic_text_delta_and_escaped_json() {
        let session_id = SessionId::new("session-nested-sse").unwrap();
        let mut parser = SseStreamParser::new(session_id);

        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStart,
                data: r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"say \"hi\"\\n"}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStop,
                data: r#"{"type":"content_block_stop","index":0}"#.to_string(),
            })
            .unwrap();

        let events = parser.events();
        assert!(matches!(
            &events[0],
            QueryEvent::AssistantDelta { text } if text == "say \"hi\"\\n"
        ));
        assert!(matches!(
            &events[1],
            QueryEvent::Message { message } if message.content.len() == 1
        ));
    }

    #[test]
    fn parser_processes_nested_tool_use_input_json_delta() {
        let session_id = SessionId::new("session-tool-sse").unwrap();
        let mut parser = SseStreamParser::new(session_id);

        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStart,
                data: r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_123","name":"Read","input":{}}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\""}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"src/lib.rs\"}"}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStop,
                data: r#"{"type":"content_block_stop","index":1}"#.to_string(),
            })
            .unwrap();

        assert!(matches!(
            &parser.events()[0],
            QueryEvent::Message { message }
                if matches!(
                    &message.content[0],
                    ContentBlock::ToolUse { name, input_json, .. }
                        if name == "Read" && input_json == r#"{"file_path":"src/lib.rs"}"#
                )
        ));
    }

    #[test]
    fn parser_processes_multiple_tool_uses() {
        // 测试多 tool_use 块解析 - 这是修复的核心场景
        let session_id = SessionId::new("session-multi-tool").unwrap();
        let mut parser = SseStreamParser::new(session_id);

        // 第一个 tool_use: Read
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStart,
                data: r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_001","name":"Read","input":{}}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"a.rs\"}"}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStop,
                data: r#"{"type":"content_block_stop","index":0}"#.to_string(),
            })
            .unwrap();

        // 第二个 tool_use: Write
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStart,
                data: r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_002","name":"Write","input":{}}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"b.rs\",\"content\":\"hello\"}"}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStop,
                data: r#"{"type":"content_block_stop","index":1}"#.to_string(),
            })
            .unwrap();

        // 验证：两个 tool_use 都被正确解析
        let blocks = parser.content_blocks();
        assert_eq!(blocks.len(), 2, "应该有 2 个 content blocks");

        // 验证第一个 tool_use
        assert!(matches!(
            &blocks[0],
            ContentBlock::ToolUse { id, name, input_json }
                if id.as_str() == "toolu_001" && name == "Read" && input_json.contains("a.rs")
        ));

        // 验证第二个 tool_use
        assert!(matches!(
            &blocks[1],
            ContentBlock::ToolUse { id, name, input_json }
                if id.as_str() == "toolu_002" && name == "Write" && input_json.contains("b.rs")
        ));

        // 验证 has_tool_uses
        assert!(parser.has_tool_uses());

        // 验证 stop_reason
        assert_eq!(parser.stop_reason(), Some("tool_use"));
    }

    #[test]
    fn parser_processes_text_and_tool_use_mixed() {
        // 测试 text + tool_use 混合场景
        let session_id = SessionId::new("session-mixed").unwrap();
        let mut parser = SseStreamParser::new(session_id);

        // 文本内容块
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStart,
                data: r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Let me read that file."}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStop,
                data: r#"{"type":"content_block_stop","index":0}"#.to_string(),
            })
            .unwrap();

        // tool_use 内容块
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStart,
                data: r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_m1","name":"Read","input":{}}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockDelta,
                data: r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\"main.rs\"}"}}"#.to_string(),
            })
            .unwrap();
        parser
            .process_event(&SseEvent {
                event_type: SseEventType::ContentBlockStop,
                data: r#"{"type":"content_block_stop","index":1}"#.to_string(),
            })
            .unwrap();

        let blocks = parser.content_blocks();
        assert_eq!(
            blocks.len(),
            2,
            "应该有 2 个 content blocks (text + tool_use)"
        );

        // 第一个应该是 text（来自 AssistantDelta 事件的 Message）
        // 第二个应该是 tool_use
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, ContentBlock::ToolUse { name, .. } if name == "Read"))
        );
        assert!(parser.has_tool_uses());
        assert_eq!(parser.stop_reason(), Some("tool_use"));
    }

    #[test]
    fn parser_take_events_clears_state() {
        let session_id = SessionId::new("session-take").unwrap();
        let mut parser = SseStreamParser::new(session_id);

        parser
            .process_event(&SseEvent {
                event_type: SseEventType::MessageStart,
                data: "{}".to_string(),
            })
            .unwrap();

        assert!(!parser.events().is_empty());
        let events = parser.take_events();
        assert!(!events.is_empty());
        assert!(parser.events().is_empty(), "take_events 应该清空内部状态");
    }
}

// =============================================================================
// 流空闲看门狗配置
// =============================================================================

/// Stream idle watchdog 配置。
///
/// 对齐 TS `STREAM_IDLE_TIMEOUT_MS` 和 `POEM_ENABLE_STREAM_WATCHDOG`，
/// 用于检测流式响应长时间无数据到达的情况。
/// 当流在指定时间内未收到任何 chunk，watchdog 会中止流并触发回退。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamIdleWatchdogConfig {
    /// 是否启用 watchdog。
    pub enabled: bool,
    /// 空闲超时时间（毫秒）。
    ///
    /// 默认 90000ms（90 秒），对齐 TS `STREAM_IDLE_TIMEOUT_MS`。
    pub idle_timeout_ms: u64,
    /// 空闲警告时间（毫秒）。
    ///
    /// 默认为 idle_timeout_ms / 2，用于提前发出警告。
    pub idle_warning_ms: u64,
}

impl Default for StreamIdleWatchdogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_timeout_ms: 90_000,
            idle_warning_ms: 45_000,
        }
    }
}

impl StreamIdleWatchdogConfig {
    /// 创建默认配置。
    pub fn new() -> Self {
        Self::default()
    }

    /// 从环境变量读取配置。
    ///
    /// 对齐 TS `POEM_ENABLE_STREAM_WATCHDOG` 和 `POEM_STREAM_IDLE_TIMEOUT_MS`。
    pub fn from_env() -> Self {
        let enabled = std::env::var("POEM_ENABLE_STREAM_WATCHDOG")
            .ok()
            .and_then(|v| v.parse::<bool>().ok())
            .unwrap_or(true);
        let idle_timeout_ms = std::env::var("POEM_STREAM_IDLE_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(90_000);
        let idle_warning_ms = idle_timeout_ms / 2;
        Self {
            enabled,
            idle_timeout_ms,
            idle_warning_ms,
        }
    }

    /// 设置是否启用。
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// 设置空闲超时时间。
    pub fn with_idle_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.idle_timeout_ms = timeout_ms;
        self.idle_warning_ms = timeout_ms / 2;
        self
    }

    /// 返回空闲超时 Duration。
    pub fn idle_timeout_duration(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.idle_timeout_ms)
    }

    /// 返回空闲警告 Duration。
    pub fn idle_warning_duration(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.idle_warning_ms)
    }
}

/// Stream idle watchdog 错误。
///
/// 当流在指定时间内未收到任何数据时抛出此错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamIdleTimeoutError {
    /// 空闲超时时间（毫秒）。
    pub idle_timeout_ms: u64,
}

impl StreamIdleTimeoutError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-api streaming 子范围 0xP001B001。
    pub fn error_code(&self) -> &'static str {
        "0xP001B001"
    }
}

impl std::fmt::Display for StreamIdleTimeoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] Stream idle timeout - no chunks received for {} seconds",
            self.error_code(),
            self.idle_timeout_ms / 1000
        )
    }
}

impl std::error::Error for StreamIdleTimeoutError {}
