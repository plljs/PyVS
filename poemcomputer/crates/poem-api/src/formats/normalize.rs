//! Validate canonical history before encoding a request. Never mutate stored history.
use poem_protocol::{ContentBlock, Message, MessageRole};
use std::collections::HashSet;

/// Older transcripts can contain an actual result but no original call metadata.
/// Preserve it as explicitly labelled historical context, never invent a call or
/// pair it with a different ID. Persisted/display history is left untouched.
pub fn normalize_history_for_protocol(
    format: super::ApiFormat,
    messages: &[Message],
) -> Result<Vec<Message>, String> {
    let mut seen = HashSet::new();
    let mut normalized = messages.to_vec();
    for message in &mut normalized {
        let mut blocks = Vec::new();
        for block in std::mem::take(&mut message.content) {
            match block {
                ContentBlock::ToolUse { ref id, .. } => {
                    seen.insert(id.as_str().to_owned());
                    blocks.push(block);
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } if !seen.contains(tool_use_id.as_str()) => {
                    blocks.push(ContentBlock::Text { text:format!("[Historical tool result {}; original call metadata unavailable; error={is_error}]\n{content}", tool_use_id.as_str()) });
                }
                ContentBlock::ToolResultBlocks {
                    tool_use_id,
                    content,
                    is_error,
                } if !seen.contains(tool_use_id.as_str()) => {
                    blocks.push(ContentBlock::Text { text:format!("[Historical tool result {}; original call metadata unavailable; error={is_error}]", tool_use_id.as_str()) });
                    for part in content {
                        match part {
                            poem_protocol::ToolResultContentBlock::Text { text } => {
                                blocks.push(ContentBlock::Text { text })
                            }
                            poem_protocol::ToolResultContentBlock::Image { media_type, data } => {
                                blocks.push(ContentBlock::Image {
                                    media_type,
                                    data,
                                    detail: None,
                                })
                            }
                            poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                                blocks.push(ContentBlock::Text { text: tool_name })
                            }
                        }
                    }
                }
                other => blocks.push(other),
            }
        }
        message.content = blocks;
    }
    validate_history_for_protocol(format, &normalized)?;
    Ok(normalized)
}

pub fn validate_for_protocol(
    _format: super::ApiFormat,
    blocks: &[ContentBlock],
) -> Result<(), String> {
    for block in blocks {
        if let ContentBlock::ToolUse {
            name, input_json, ..
        } = block
        {
            if name.trim().is_empty() {
                return Err("tool name must not be empty".into());
            }
            let value: serde_json::Value = serde_json::from_str(input_json)
                .map_err(|error| format!("invalid arguments for tool {name}: {error}"))?;
            if !value.is_object() {
                return Err(format!("arguments for tool {name} must be an object"));
            }
        }
    }
    Ok(())
}

pub fn validate_history_for_protocol(
    format: super::ApiFormat,
    messages: &[Message],
) -> Result<(), String> {
    let mut pending = HashSet::new();
    for (index, message) in messages.iter().enumerate() {
        validate_for_protocol(format, &message.content)?;
        for block in &message.content {
            match block {
                ContentBlock::ToolUse { id, .. } => {
                    if message.role != MessageRole::Assistant
                        || !pending.insert(id.as_str().to_owned())
                    {
                        return Err(format!(
                            "message {index}: misplaced or duplicate pending tool call {}",
                            id.as_str()
                        ));
                    }
                }
                ContentBlock::ToolResult { tool_use_id, .. }
                | ContentBlock::ToolResultBlocks { tool_use_id, .. } => {
                    if message.role != MessageRole::User || !pending.remove(tool_use_id.as_str()) {
                        return Err(format!(
                            "message {index}: orphan or duplicate tool result {}",
                            tool_use_id.as_str()
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    if !pending.is_empty() {
        return Err("history contains tool calls without results; finish or cancel execution before requesting a model response".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::ApiFormat;
    use super::*;
    use poem_protocol::ToolUseId;
    #[test]
    fn legacy_orphan_is_labelled_context_without_fabricated_calls() {
        let history = vec![Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("legacy-result").unwrap(),
                content: "actual old output".into(),
                is_error: true,
            }],
        )];
        for format in [
            ApiFormat::Anthropic,
            ApiFormat::OpenAiChat,
            ApiFormat::OpenAiResponses,
        ] {
            let wire = normalize_history_for_protocol(format, &history).unwrap();
            assert!(
                wire[0]
                    .text_content()
                    .contains("original call metadata unavailable")
            );
            assert!(wire[0].text_content().contains("error=true"));
            assert!(wire[0].text_content().contains("actual old output"));
            assert!(!wire.iter().flat_map(|m| &m.content).any(|b| matches!(
                b,
                ContentBlock::ToolUse { .. } | ContentBlock::ToolResult { .. }
            )));
        }
        assert!(matches!(
            history[0].content[0],
            ContentBlock::ToolResult { .. }
        ));
    }

    #[test]
    fn protocol_switch_retains_tool_ids_and_rejects_orphans() {
        let call = Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id: ToolUseId::new("call_1").unwrap(),
                name: "Read".into(),
                input_json: "{}".into(),
            }],
        );
        let result = Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("call_1").unwrap(),
                content: "".into(),
                is_error: true,
            }],
        );
        for format in [
            ApiFormat::Anthropic,
            ApiFormat::OpenAiChat,
            ApiFormat::OpenAiResponses,
        ] {
            assert!(validate_history_for_protocol(format, &[call.clone(), result.clone()]).is_ok());
            assert!(validate_history_for_protocol(format, &[result.clone()]).is_err());
            assert!(validate_history_for_protocol(format, &[call.clone()]).is_err());
            assert!(
                validate_history_for_protocol(
                    format,
                    &[call.clone(), result.clone(), result.clone()]
                )
                .is_err()
            );
        }
    }
}
