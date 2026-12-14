use super::{MessageData, ProcessItemData, ToolResultData};
use poem_protocol::{ContentBlock, Message, MessageRole};
use serde::{Deserialize, Serialize};

pub(super) fn session_to_transcript(
    session: &super::SessionData,
) -> Result<poem_session::Transcript, String> {
    let mut entries = Vec::with_capacity(session.messages.len() + 1);
    entries.push(poem_session::TranscriptEntry {
        kind: "session_metadata".to_string(),
        text: serde_json::to_string(&CanonicalSessionMetadata::from(session))
            .map_err(|error| format!("failed to serialize GUI session metadata: {error}"))?,
    });
    for message in &session.messages {
        let metadata = serde_json::to_value(GuiMessageMetadata::from(message))
            .map_err(|error| format!("failed to serialize GUI message metadata: {error}"))?;
        entries.push(
            poem_session::TranscriptEntry::canonical_message(
                message_data_to_protocol_message(message),
                metadata,
            )
            .map_err(|error| format!("failed to serialize canonical GUI message: {error}"))?,
        );
    }
    Ok(poem_session::Transcript { entries })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CanonicalSessionMetadata {
    #[serde(default)]
    title: String,
    #[serde(
        default,
        alias = "createdAt",
        deserialize_with = "deserialize_historical_time"
    )]
    created_at: chrono::DateTime<chrono::Utc>,
    #[serde(
        default,
        alias = "updatedAt",
        deserialize_with = "deserialize_historical_time"
    )]
    updated_at: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default = "active_status")]
    status: String,
    #[serde(default)]
    working_directory: Option<String>,
}

fn active_status() -> String {
    "active".into()
}

fn deserialize_historical_time<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<chrono::DateTime<chrono::Utc>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(poem_session::timestamps::parse_timestamp(&value).unwrap_or_default())
}

impl From<&super::SessionData> for CanonicalSessionMetadata {
    fn from(session: &super::SessionData) -> Self {
        Self {
            title: session.title.clone(),
            created_at: session.created_at,
            updated_at: session.updated_at,
            agent: session.agent.clone(),
            status: session.status.clone(),
            working_directory: session.working_directory.clone(),
        }
    }
}

pub(super) struct RestoredSessionMetadata {
    pub(super) title: String,
    pub(super) created_at: chrono::DateTime<chrono::Utc>,
    pub(super) updated_at: chrono::DateTime<chrono::Utc>,
    pub(super) agent: Option<String>,
    pub(super) status: String,
    pub(super) working_directory: Option<String>,
}

pub(super) fn restore_session_metadata(
    transcript: &poem_session::Transcript,
) -> Option<RestoredSessionMetadata> {
    transcript
        .entries
        .iter()
        .rev()
        .filter(|entry| entry.kind == "session_metadata")
        .find_map(|entry| serde_json::from_str::<CanonicalSessionMetadata>(&entry.text).ok())
        .map(|metadata| RestoredSessionMetadata {
            title: metadata.title,
            created_at: metadata.created_at,
            updated_at: metadata.updated_at,
            agent: metadata.agent,
            status: metadata.status,
            working_directory: metadata.working_directory,
        })
}

fn message_data_to_protocol_message(message: &MessageData) -> Message {
    let role = match message.role.as_str() {
        "user" => MessageRole::User,
        "assistant" => MessageRole::Assistant,
        "system" => MessageRole::System,
        _ => MessageRole::Assistant,
    };
    let mut content = message.content_blocks.clone();
    if content.is_empty() && !message.content.is_empty() {
        content.push(ContentBlock::Text {
            text: message.content.clone(),
        });
    }
    if let Some(thinking) = message
        .thinking
        .as_deref()
        .filter(|value| !value.is_empty())
        .filter(|thinking| {
            !content.iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::Thinking { thinking: existing , .. } if existing == thinking
                )
            })
        })
    {
        content.push(ContentBlock::Thinking {
            thinking: thinking.to_string(),
            state: None,
        });
    }
    if content.is_empty() {
        content.push(ContentBlock::Text {
            text: String::new(),
        });
    }
    Message {
        role,
        content,
        cache_control: None,
        is_meta: message.is_meta,
        skill_context: message.skill_context.clone(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GuiMessageMetadata {
    #[serde(default)]
    is_meta: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    skill_context: Vec<poem_protocol::SkillContextBinding>,
    id: String,
    role: String,
    content: String,
    #[serde(default)]
    content_blocks: Vec<ContentBlock>,
    timestamp: i64,
    status: String,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    process_items: Vec<ProcessItemData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool_use: Option<ToolResultData>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tool_uses: Vec<ToolResultData>,
    /// 为 true 时 `tool_uses`/`tool_use` 没有落盘：它们与 `process_items` 里的工具
    /// 完全一致，读取时由 `process_items` 还原。避免每个工具结果在同一条消息里存两份。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tools_from_process_items: bool,
}

/// `process_items` 中按顺序出现的全部工具调用。
fn process_item_tools(items: &[ProcessItemData]) -> Vec<ToolResultData> {
    items
        .iter()
        .filter_map(|item| match item {
            ProcessItemData::Tool { tool } => Some(tool.clone()),
            ProcessItemData::Text { .. } | ProcessItemData::Warning { .. } => None,
        })
        .collect()
}

impl GuiMessageMetadata {
    /// 还原 `(tool_use, tool_uses)`；未去重的旧数据原样返回。
    fn resolved_tools(&self) -> (Option<ToolResultData>, Vec<ToolResultData>) {
        if self.tools_from_process_items {
            let tools = process_item_tools(&self.process_items);
            (tools.last().cloned(), tools)
        } else {
            (self.tool_use.clone(), self.tool_uses.clone())
        }
    }
}

impl From<&MessageData> for GuiMessageMetadata {
    fn from(message: &MessageData) -> Self {
        // 仅当 tool_uses 与 process_items 里的工具完全一致、且 tool_use 恰为最后一项时去重。
        let deduplicate = !message.tool_uses.is_empty()
            && message.tool_use.as_ref() == message.tool_uses.last()
            && process_item_tools(&message.process_items) == message.tool_uses;
        Self {
            is_meta: message.is_meta,
            skill_context: message.skill_context.clone(),
            id: message.id.clone(),
            role: message.role.clone(),
            content: message.content.clone(),
            content_blocks: message.content_blocks.clone(),
            timestamp: message.timestamp,
            status: message.status.clone(),
            thinking: message.thinking.clone(),
            process_items: message.process_items.clone(),
            tool_use: if deduplicate {
                None
            } else {
                message.tool_use.clone()
            },
            tool_uses: if deduplicate {
                Vec::new()
            } else {
                message.tool_uses.clone()
            },
            tools_from_process_items: deduplicate,
        }
    }
}

fn message_data_from_record(message: Message, metadata: GuiMessageMetadata) -> MessageData {
    let (tool_use, tool_uses) = metadata.resolved_tools();
    let mut skill_context = message.skill_context.clone();
    for binding in metadata.skill_context {
        if !skill_context.contains(&binding) {
            skill_context.push(binding);
        }
    }
    let is_meta = message.is_meta || metadata.is_meta;
    let content_blocks = message.content;
    let content = content_blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("");
    MessageData {
        is_meta,
        skill_context,
        id: metadata.id,
        role: message.role.as_str().to_string(),
        content,
        content_blocks,
        timestamp: metadata.timestamp,
        status: metadata.status,
        thinking: metadata.thinking,
        process_items: metadata.process_items,
        tool_use,
        tool_uses,
        source: None,
    }
}

/// Compare and store the same representation that a canonical reload returns.
/// A text-only caller may omit content_blocks; that is not a new message edit.
pub(super) fn normalize_message_record(message: MessageData) -> MessageData {
    message_data_from_record(
        message_data_to_protocol_message(&message),
        GuiMessageMetadata::from(&message),
    )
}

impl From<GuiMessageMetadata> for MessageData {
    fn from(message: GuiMessageMetadata) -> Self {
        let (tool_use, tool_uses) = message.resolved_tools();
        Self {
            is_meta: message.is_meta,
            skill_context: message.skill_context,
            id: message.id,
            role: message.role,
            content: message.content,
            content_blocks: message.content_blocks,
            timestamp: message.timestamp,
            status: message.status,
            thinking: message.thinking,
            process_items: message.process_items,
            tool_use,
            tool_uses,
            source: None,
        }
    }
}

pub(super) fn restore_canonical_message_records(
    transcript: &poem_session::Transcript,
) -> Option<Vec<MessageData>> {
    let mut messages = Vec::new();
    for entry in &transcript.entries {
        // 优先按新的 canonical message_record 格式解析
        if let Ok(Some(record)) = entry.canonical_message_record() {
            if let Ok(metadata) = serde_json::from_value::<GuiMessageMetadata>(record.metadata) {
                messages.push(message_data_from_record(record.message, metadata));
                continue;
            }
            messages.push(message_to_data(record.message, 0, messages.len()));
            continue;
        }
        // 兼容旧格式：kind=="message" 且 text 是 MessageData 的 JSON 字符串。
        // 旧版 GUI 把整个 MessageData 序列化为 text，格式如
        // {"id":"...","role":"user","content":"...","timestamp":...}
        // restored_messages 无法解析这种格式（它期望 role:content 文本），
        // 这里直接反序列化为 MessageData。
        if entry.kind == "message" || entry.kind == "message_meta" {
            if let Ok(message_data) = serde_json::from_str::<MessageData>(&entry.text) {
                if messages.iter().all(|m| m.id != message_data.id) {
                    messages.push(message_data);
                }
                continue;
            }
        }
        // 兼容旧格式：kind=="message_json"（Message 协议块）
        if entry.kind == "message_json" {
            if let Ok(message) = serde_json::from_str::<Message>(&entry.text) {
                let data = message_to_data(message, 0, messages.len());
                messages.push(data);
                continue;
            }
        }
        // CLI query events and GUI records coexist in the same transcript.
        // A single GUI command record must not hide the preceding CLI history.
        if matches!(
            entry.kind.as_str(),
            "message" | "message_meta" | "tool_finished" | "legacy_attachment"
        ) {
            let single = poem_session::Transcript {
                entries: vec![entry.clone()],
            };
            if let Ok(restored) = single.restored_messages() {
                for message in restored {
                    messages.push(message_to_data(message, 0, messages.len()));
                }
            }
        }
    }
    // Legacy CLI transcripts stored ToolStarted separately from ToolFinished.
    // Reconnect them by id before rendering instead of discarding call identity.
    let calls = transcript
        .entries
        .iter()
        .filter(|entry| entry.kind == "tool_started")
        .filter_map(|entry| {
            let mut parts = entry.text.splitn(3, ':');
            let id = parts.next()?;
            let name = parts.next()?;
            let input = parts.next()?;
            super::has_recorded_tool_name(name).then(|| {
                (
                    id,
                    (
                        name,
                        serde_json::from_str::<serde_json::Value>(input)
                            .unwrap_or_else(|_| serde_json::Value::String(input.into())),
                    ),
                )
            })
        })
        .collect::<std::collections::HashMap<_, _>>();
    for message in &mut messages {
        let tools = message
            .tool_uses
            .iter_mut()
            .chain(message.tool_use.iter_mut())
            .chain(message.process_items.iter_mut().filter_map(|item| {
                if let ProcessItemData::Tool { tool } = item {
                    Some(tool)
                } else {
                    None
                }
            }));
        for tool in tools {
            if let Some((name, input)) = tool.tool_use_id.as_deref().and_then(|id| calls.get(id)) {
                if !super::has_recorded_tool_name(&tool.tool_name) {
                    tool.tool_name = (*name).into();
                }
                if tool.input.is_none() {
                    tool.input = Some(input.clone());
                }
            }
        }
    }
    (!messages.is_empty()).then_some(messages)
}

#[cfg(test)]
mod mixed_transcript_tests {
    use super::*;
    #[test]
    fn tool_history_restores_legacy_started_call_names_and_inputs() {
        let call = poem_protocol::ToolUse::new(
            poem_protocol::ToolUseId::generated(),
            "ListAgentChannels",
            "{}",
        )
        .unwrap();
        let transcript = poem_session::Transcript::from_query_events(&[
            poem_protocol::QueryEvent::ToolStarted {
                tool_use: call.clone(),
            },
            poem_protocol::QueryEvent::ToolFinished {
                result: poem_protocol::ToolResult::new(
                    call.id,
                    r#"{"scope":"native_durable_agent_channels","channels":[]}"#,
                    false,
                ),
            },
        ]);
        let restored = restore_canonical_message_records(&transcript).unwrap();
        assert_eq!(restored[0].tool_uses[0].tool_name, "ListAgentChannels");
        assert_eq!(restored[0].tool_uses[0].input, Some(serde_json::json!({})));
        let displayed = super::super::display::project_messages_for_display(restored);
        assert_eq!(displayed[0].tool_uses[0].tool_name, "ListAgentChannels");
    }
    #[test]
    fn imported_images_retain_previewable_bytes_and_original_blocks() {
        let message = Message::new(
            MessageRole::User,
            vec![
                ContentBlock::Text {
                    text: "查看图片".into(),
                },
                ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: "aGVsbG8=".into(),
                    detail: None,
                },
            ],
        );
        let text = imported_message_content(&message);
        assert!(text.contains("![图片附件](data:image/png;base64,aGVsbG8=)"));
        assert!(matches!(&message.content[1],ContentBlock::Image {data,..} if data=="aGVsbG8="));
    }

    #[test]
    fn gui_command_does_not_hide_cli_chat_or_tool_results() {
        let command = message_to_data(
            Message::text(MessageRole::Assistant, "command output"),
            1,
            0,
        );
        let transcript = poem_session::Transcript {
            entries: vec![
                poem_session::TranscriptEntry {
                    kind: "message".into(),
                    text: "user:hello".into(),
                },
                poem_session::TranscriptEntry::canonical_message(
                    Message::text(MessageRole::Assistant, "answer"),
                    serde_json::Value::Null,
                )
                .unwrap(),
                poem_session::TranscriptEntry::canonical_message(
                    Message::from(command.clone()),
                    serde_json::to_value(GuiMessageMetadata::from(&command)).unwrap(),
                )
                .unwrap(),
            ],
        };
        let restored = restore_canonical_message_records(&transcript).unwrap();
        assert_eq!(restored.len(), 3);
        assert_eq!(restored[0].content, "hello");
        assert_eq!(restored[1].content, "answer");
        assert_eq!(restored[2].id, command.id);
        let round_trip = poem_session::Transcript {
            entries: restored
                .iter()
                .map(|message| {
                    poem_session::TranscriptEntry::canonical_message(
                        Message::from(message.clone()),
                        serde_json::to_value(GuiMessageMetadata::from(message)).unwrap(),
                    )
                    .unwrap()
                })
                .collect(),
        };
        assert_eq!(
            restore_canonical_message_records(&round_trip)
                .unwrap()
                .len(),
            3
        );
    }
}

pub(super) fn title_from_message_data(messages: &[MessageData]) -> Option<String> {
    messages
        .iter()
        .find(|message| message.role == "user")
        .or_else(|| messages.first())
        .map(|message| {
            let trimmed = message.content.trim();
            if trimmed.chars().count() > 30 {
                format!("{}...", trimmed.chars().take(30).collect::<String>())
            } else {
                trimmed.to_string()
            }
        })
        .filter(|title| !title.is_empty())
}

pub(super) fn message_to_data(message: Message, base_timestamp: i64, index: usize) -> MessageData {
    let content_blocks = message.content.clone();
    let mut tool_uses = Vec::new();
    for block in &message.content {
        match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => tool_uses.push(ToolResultData {
                tool_use_id: Some(tool_use_id.as_str().to_string()),
                tool_name: "tool_result".to_string(),
                result: serde_json::json!({ "content": content }),
                success: !*is_error,
                error: (*is_error).then(|| content.clone()),
                status: Some(if *is_error { "error" } else { "complete" }.to_string()),
                input: None,
                progress: Vec::new(),
                images: Vec::new(),
            }),
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error,
            } => tool_uses.push(ToolResultData {
                tool_use_id: Some(tool_use_id.as_str().to_string()),
                tool_name: "tool_result".to_string(),
                result: serde_json::json!({ "content": content }),
                success: !*is_error,
                error: (*is_error).then(|| "tool_result_blocks marked as error".to_string()),
                status: Some(if *is_error { "error" } else { "complete" }.to_string()),
                input: None,
                progress: Vec::new(),
                images: Vec::new(),
            }),
            _ => {}
        }
    }

    MessageData {
        is_meta: message.is_meta,
        skill_context: message.skill_context.clone(),
        id: format!("imported-{}-{}", base_timestamp, index),
        role: match message.role {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System => "system",
        }
        .to_string(),
        content: imported_message_content(&message),
        content_blocks,
        timestamp: if base_timestamp > 0 {
            base_timestamp + index as i64
        } else {
            0
        },
        status: "complete".to_string(),
        thinking: None,
        process_items: Vec::new(),
        tool_use: tool_uses.first().cloned(),
        tool_uses,
        source: None,
    }
}

fn imported_message_content(message: &Message) -> String {
    let mut parts = Vec::new();
    for block in &message.content {
        match block {
            ContentBlock::Text { text } => parts.push(text.clone()),
            ContentBlock::Thinking { thinking, .. } => {
                parts.push(format!("[thinking]\n{}", thinking))
            }
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => parts.push(format!(
                "[tool_use:{}] {} {}",
                id.as_str(),
                name,
                input_json
            )),
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => parts.push(format!(
                "[tool_result:{}{}]\n{}",
                tool_use_id.as_str(),
                if *is_error { ":error" } else { "" },
                content
            )),
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error,
            } => parts.push(format!(
                "[tool_result:{}{}]\n{}",
                tool_use_id.as_str(),
                if *is_error { ":error" } else { "" },
                serde_json::to_string_pretty(content).unwrap_or_else(|_| "[]".to_string())
            )),
            ContentBlock::Image {
                media_type, data, ..
            } => parts.push(poem_i18n::t_with_params(
                "gui.text.e86107c42a6e",
                &[("p0", &format!("{media_type}")), ("p1", &format!("{data}"))],
            )),
            ContentBlock::Audio { media_type, data } => parts.push(poem_i18n::t_with_params(
                "gui.text.64a7633b2945",
                &[("p0", &format!("{media_type}")), ("p1", &format!("{data}"))],
            )),
            ContentBlock::Document { media_type, data } => parts.push(format!(
                "[document:{};base64-bytes={}]",
                media_type,
                data.len()
            )),
        }
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod skill_context_roundtrip_tests {
    use super::*;
    fn bound() -> Message {
        let mut message = Message::text(MessageRole::User, "Skill-expanded instructions");
        message.is_meta = true;
        message
            .skill_context
            .push(poem_protocol::SkillContextBinding {
                schema_version: 1,
                name: "review".into(),
                catalog_revision: "a".repeat(64),
                expanded_content_revision: Some("b".repeat(64)),
            });
        message
    }
    #[test]
    fn source_metadata_survives_message_data_canonical_and_legacy_roundtrips() {
        let original = bound();
        let data = message_to_data(original.clone(), 1, 0);
        assert_eq!(Message::from(data.clone()), original);
        let transcript = poem_session::Transcript {
            entries: vec![
                poem_session::TranscriptEntry::canonical_message(
                    message_data_to_protocol_message(&data),
                    serde_json::to_value(GuiMessageMetadata::from(&data)).unwrap(),
                )
                .unwrap(),
            ],
        };
        let restored = restore_canonical_message_records(&transcript).unwrap();
        assert_eq!(Message::from(restored[0].clone()), original);
        let legacy: MessageData =
            serde_json::from_slice(&serde_json::to_vec(&data).unwrap()).unwrap();
        assert_eq!(Message::from(legacy), original);
        assert_eq!(
            normalize_message_record(data).skill_context,
            original.skill_context
        );
    }
    #[test]
    fn old_rows_default_empty_and_metadata_only_binding_is_not_discarded() {
        let row:MessageData=serde_json::from_value(serde_json::json!({"id":"old","role":"user","content":"old","timestamp":1,"status":"complete","tool_use":null})).unwrap();
        assert!(!row.is_meta);
        assert!(row.skill_context.is_empty());
        let original = bound();
        let data = message_to_data(original.clone(), 1, 0);
        let metadata = GuiMessageMetadata::from(&data);
        let restored =
            message_data_from_record(Message::text(MessageRole::User, "changed"), metadata);
        assert!(restored.is_meta);
        assert_eq!(restored.skill_context, original.skill_context);
    }
    #[test]
    fn display_projection_keeps_source_bound_rows_intact() {
        let original = bound();
        let data = message_to_data(original.clone(), 1, 0);
        let display = super::super::display::project_messages_for_display(vec![data]);
        assert_eq!(Message::from(display[0].clone()), original);
    }
}

#[cfg(test)]
mod tool_dedup_tests {
    use super::*;

    fn tool(id: &str, status: &str) -> ToolResultData {
        ToolResultData {
            tool_use_id: Some(id.to_string()),
            tool_name: "Read".into(),
            result: serde_json::Value::String("x".repeat(500)),
            success: true,
            error: None,
            status: Some(status.to_string()),
            input: None,
            progress: Vec::new(),
            images: Vec::new(),
        }
    }

    fn message(tool_uses: Vec<ToolResultData>, process_items: Vec<ProcessItemData>) -> MessageData {
        MessageData {
            is_meta: false,
            skill_context: Vec::new(),
            id: "m1".into(),
            role: "assistant".into(),
            content: "done".into(),
            content_blocks: Vec::new(),
            timestamp: 1,
            status: "complete".into(),
            thinking: None,
            process_items,
            tool_use: tool_uses.last().cloned(),
            tool_uses,
            source: None,
        }
    }

    #[test]
    fn identical_tool_lists_are_stored_once_and_restored_exactly() {
        let tools = vec![tool("a", "complete"), tool("b", "complete")];
        let items = vec![
            ProcessItemData::Text { text: "t".into() },
            ProcessItemData::Warning {
                text: "retry 2/10; HTTP 503".into(),
            },
            ProcessItemData::Tool {
                tool: tools[0].clone(),
            },
            ProcessItemData::Tool {
                tool: tools[1].clone(),
            },
        ];
        let data = message(tools, items);
        assert!(
            !message_data_to_protocol_message(&data)
                .text_content()
                .contains("HTTP 503"),
            "retry diagnostics must stay out of model context"
        );
        let metadata = GuiMessageMetadata::from(&data);
        assert!(metadata.tools_from_process_items);
        let json = serde_json::to_string(&metadata).unwrap();
        assert!(!json.contains("\"tool_uses\""));
        assert_eq!(json.matches(&"x".repeat(500)).count(), 2);
        let back: GuiMessageMetadata = serde_json::from_str(&json).unwrap();
        let restored = message_data_from_record(message_data_to_protocol_message(&data), back);
        assert_eq!(restored.tool_uses, data.tool_uses);
        assert_eq!(restored.tool_use, data.tool_use);
        assert_eq!(restored.process_items, data.process_items);
    }

    #[test]
    fn diverging_tool_lists_are_kept_verbatim() {
        let tools = vec![tool("a", "complete")];
        let items = vec![ProcessItemData::Tool {
            tool: tool("a", "running"),
        }];
        let data = message(tools, items);
        let metadata = GuiMessageMetadata::from(&data);
        assert!(!metadata.tools_from_process_items);
        let back: GuiMessageMetadata =
            serde_json::from_str(&serde_json::to_string(&metadata).unwrap()).unwrap();
        let restored = message_data_from_record(message_data_to_protocol_message(&data), back);
        assert_eq!(restored.tool_uses, data.tool_uses);
    }

    #[test]
    fn legacy_rows_without_the_flag_still_read_their_tool_uses() {
        let legacy = serde_json::json!({
            "id": "m", "role": "assistant", "content": "", "timestamp": 1, "status": "complete",
            "process_items": [],
            "tool_use": null,
            "tool_uses": [tool("a", "complete")],
        });
        let metadata: GuiMessageMetadata = serde_json::from_value(legacy).unwrap();
        let data: MessageData = metadata.into();
        assert_eq!(data.tool_uses.len(), 1);
    }
}
