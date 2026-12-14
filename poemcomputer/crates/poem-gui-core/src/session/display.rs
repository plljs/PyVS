//! Display-only projection. Never write folded display turns over model history.
use super::tool_identity::{has_file_edit_checkpoint, has_recorded_tool_name, recover_tool_name};
use super::{MessageData, ProcessItemData, ToolResultData};
use poem_protocol::ContentBlock;

pub fn project_messages_for_display(messages: Vec<MessageData>) -> Vec<MessageData> {
    let mut output: Vec<MessageData> = Vec::new();
    for mut message in messages {
        // Source-bound/model-meta rows remain intact; never fold away their provenance.
        if message.is_meta || !message.skill_context.is_empty() {
            output.push(message);
            continue;
        }
        restore_tool_metadata(&mut message);
        let mut results = Vec::new();
        let mut text = Vec::new();
        let mut thinking = Vec::new();
        let mut structured = false;
        for block in &message.content_blocks {
            match block {
                ContentBlock::Text { text: value } => text.push(value.clone()),
                ContentBlock::Thinking {
                    thinking: value, ..
                } => {
                    structured = true;
                    thinking.push(value.clone());
                }
                ContentBlock::ToolUse {
                    id,
                    name,
                    input_json,
                } => {
                    structured = true;
                    let id = id.as_str();
                    if let Some(tool) = message
                        .tool_uses
                        .iter_mut()
                        .find(|tool| tool.tool_use_id.as_deref() == Some(id))
                    {
                        tool.tool_name = name.clone();
                        tool.input = Some(
                            serde_json::from_str(input_json)
                                .unwrap_or_else(|_| serde_json::Value::String(input_json.clone())),
                        );
                    }
                    if !message
                        .tool_uses
                        .iter()
                        .any(|tool| tool.tool_use_id.as_deref() == Some(id))
                    {
                        message.tool_uses.push(ToolResultData {
                            tool_use_id: Some(id.into()),
                            tool_name: name.clone(),
                            input: Some(
                                serde_json::from_str(input_json).unwrap_or_else(|_| {
                                    serde_json::Value::String(input_json.clone())
                                }),
                            ),
                            result: serde_json::Value::Null,
                            success: false,
                            error: None,
                            status: Some("interrupted".into()),
                            progress: Vec::new(),
                            images: Vec::new(),
                        });
                    }
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    structured = true;
                    results.push((
                        tool_use_id.as_str().to_owned(),
                        serde_json::Value::String(content.clone()),
                        *is_error,
                    ));
                }
                ContentBlock::ToolResultBlocks {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    structured = true;
                    results.push((
                        tool_use_id.as_str().to_owned(),
                        serde_json::to_value(content).unwrap_or_default(),
                        *is_error,
                    ));
                }
                _ => {}
            }
        }
        if structured {
            message.content = text.join("\n");
            if message.thinking.as_deref().unwrap_or("").is_empty() && !thinking.is_empty() {
                message.thinking = Some(thinking.join("\n"));
            }
        }
        // GUI checkpoints contain the call and result in the same assistant message.
        // Resolve locally before removing result-only protocol placeholders.
        if message.role == "assistant" {
            results.retain(|(id, result, is_error)| {
                if let Some(tool) = message
                    .tool_uses
                    .iter_mut()
                    .find(|tool| tool.tool_use_id.as_deref() == Some(id.as_str()))
                {
                    apply_tool_result(tool, result, *is_error);
                    false
                } else {
                    true
                }
            });
        }
        let mut result_metadata = Vec::new();
        if !results.is_empty() {
            message.tool_uses.retain(|tool| {
                let result_only = results
                    .iter()
                    .any(|(id, _, _)| tool.tool_use_id.as_deref() == Some(id.as_str()));
                if result_only {
                    result_metadata.push(tool.clone());
                }
                !result_only
            });
            message.tool_use = message.tool_uses.last().cloned();
            message.process_items.retain(|item| !matches!(item, ProcessItemData::Tool { tool } if results.iter().any(|(id, _, _)| tool.tool_use_id.as_deref() == Some(id.as_str()))));
        }
        let mut unmatched = Vec::new();
        for (id, result, is_error) in results {
            let owner = output
                .iter_mut()
                .rev()
                .take_while(|previous| previous.role != "user")
                .find(|previous| {
                    previous
                        .tool_uses
                        .iter()
                        .any(|tool| tool.tool_use_id.as_deref() == Some(&id))
                });
            if let Some(owner) = owner {
                for tool in &mut owner.tool_uses {
                    if tool.tool_use_id.as_deref() == Some(&id) {
                        apply_tool_result(tool, &result, is_error);
                    }
                }
                sync_tools(owner);
            } else {
                let mut tool = result_metadata
                    .iter()
                    .find(|tool| tool.tool_use_id.as_deref() == Some(&id))
                    .cloned()
                    .unwrap_or_else(|| ToolResultData {
                        tool_use_id: Some(id),
                        tool_name: poem_i18n::t("ui.text.d7fea1743a9d").into(),
                        result: result.clone(),
                        success: !is_error,
                        error: is_error.then(|| result.to_string()),
                        status: Some(if is_error { "error" } else { "complete" }.into()),
                        input: None,
                        progress: Vec::new(),
                        images: Vec::new(),
                    });
                apply_tool_result(&mut tool, &result, is_error);
                unmatched.push(tool);
            }
        }
        // Results encoded as user-role protocol messages are not user prompts.
        if structured && message.role == "user" && message.content.trim().is_empty() {
            if unmatched.is_empty() {
                continue;
            }
            message.role = "assistant".into();
            message.tool_uses = unmatched;
        } else {
            message.tool_uses.extend(unmatched);
        }
        sync_tools(&mut message);
        if message.content.trim().is_empty()
            && message.thinking.as_deref().unwrap_or("").trim().is_empty()
            && message.tool_uses.is_empty()
            && message.tool_use.is_none()
            && message.process_items.is_empty()
        {
            continue;
        }
        // Provider tool cycles are separate assistant messages in CLI history.
        // Keep their process chain in one display turn, like live GUI streaming.
        if message.role == "assistant"
            && output.last().is_some_and(|previous| {
                previous.role == "assistant"
                    && !previous.is_meta
                    && previous.skill_context.is_empty()
                    && previous
                        .content_blocks
                        .iter()
                        .any(|block| matches!(block, ContentBlock::ToolUse { .. }))
            })
        {
            let previous = output.last_mut().unwrap();
            if !message.content.is_empty() {
                if !previous.content.is_empty() {
                    previous.content.push_str("\n\n");
                }
                previous.content.push_str(&message.content);
            }
            if let Some(thinking) = message.thinking {
                let combined = previous.thinking.get_or_insert_with(String::new);
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(&thinking);
            }
            previous.content_blocks.extend(message.content_blocks);
            previous.tool_uses.extend(message.tool_uses);
            previous.process_items.extend(message.process_items);
            sync_tools(previous);
            continue;
        }
        output.push(message);
    }
    output
}

fn restore_tool_metadata(message: &mut MessageData) {
    let additional = message
        .tool_use
        .iter()
        .cloned()
        .chain(message.process_items.iter().filter_map(|item| match item {
            ProcessItemData::Tool { tool } => Some(tool.clone()),
            _ => None,
        }))
        .collect::<Vec<_>>();
    for tool in additional {
        if let Some(existing) = message.tool_uses.iter_mut().find(|existing| {
            (tool.tool_use_id.is_some() && existing.tool_use_id == tool.tool_use_id)
                || **existing == tool
        }) {
            if !has_recorded_tool_name(&existing.tool_name)
                && has_recorded_tool_name(&tool.tool_name)
            {
                existing.tool_name = tool.tool_name;
            }
            if existing.input.is_none() {
                existing.input = tool.input;
            }
            if has_file_edit_checkpoint(&tool.result) && !has_file_edit_checkpoint(&existing.result)
            {
                existing.result = tool.result;
            }
        } else {
            message.tool_uses.push(tool);
        }
    }
}

fn apply_tool_result(tool: &mut ToolResultData, result: &serde_json::Value, is_error: bool) {
    // Protocol/model results may be summaries. GUI checkpoints retain the exact
    // before/after data needed to rebuild the edited-files card after restart.
    if is_error
        || !tool.success
        || !has_file_edit_checkpoint(&tool.result)
        || has_file_edit_checkpoint(result)
    {
        tool.result = result.clone();
    }
    tool.success = !is_error;
    tool.error = is_error.then(|| {
        result
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| result.to_string())
    });
    tool.status = Some(if is_error { "error" } else { "complete" }.into());
}

fn sync_tools(message: &mut MessageData) {
    for tool in &mut message.tool_uses {
        recover_tool_name(tool);
    }
    if !message
        .process_items
        .iter()
        .any(|item| matches!(item, ProcessItemData::Text { .. }))
    {
        if let Some(thinking) = message.thinking.as_ref().filter(|value| !value.is_empty()) {
            message.process_items.insert(
                0,
                ProcessItemData::Text {
                    text: thinking.clone(),
                },
            );
        }
    }

    for item in &mut message.process_items {
        if let ProcessItemData::Tool { tool } = item {
            if let Some(updated) = message
                .tool_uses
                .iter()
                .find(|candidate| candidate.tool_use_id == tool.tool_use_id)
            {
                *tool = updated.clone();
            }
        }
    }
    for tool in &message.tool_uses {
        if !message.process_items.iter().any(|item| matches!(item, ProcessItemData::Tool { tool: existing } if existing.tool_use_id == tool.tool_use_id)) { message.process_items.push(ProcessItemData::Tool { tool: tool.clone() }); }
    }
    message.tool_use = message.tool_uses.last().cloned();
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{Message, MessageRole, ToolUseId};
    #[test]
    fn same_message_call_result_preserves_identity_and_is_idempotent() {
        let id = ToolUseId::new("local-call").unwrap();
        let protocol = Message::new(
            MessageRole::Assistant,
            vec![
                ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "McpCall".into(),
                    input_json: r#"{"server":"kicad","name":"create_board"}"#.into(),
                },
                ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "created".into(),
                    is_error: false,
                },
            ],
        );
        let raw = super::super::projection::message_to_data(protocol, 0, 0);
        let display = project_messages_for_display(vec![raw]);
        assert_eq!(display.len(), 1);
        assert_eq!(display[0].tool_uses.len(), 1);
        assert_eq!(display[0].tool_uses[0].tool_name, "McpCall");
        assert_eq!(
            display[0].tool_uses[0].input.as_ref().unwrap()["server"],
            "kicad"
        );
        assert_eq!(display[0].tool_uses[0].result, "created");
        assert_eq!(display[0].tool_uses[0].status.as_deref(), Some("complete"));
        assert_eq!(
            serde_json::to_value(project_messages_for_display(display.clone())).unwrap(),
            serde_json::to_value(display).unwrap()
        );
    }
    #[test]
    fn cli_tool_round_restores_thinking_inputs_results_without_empty_bubbles() {
        let call = Message {
            role: MessageRole::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    thinking: "planning".into(),
                    state: None,
                },
                ContentBlock::ToolUse {
                    id: ToolUseId::new("call-1").unwrap(),
                    name: "Write".into(),
                    input_json: r#"{"file_path":"a.py"}"#.into(),
                },
            ],
            cache_control: None,
            is_meta: false,
            skill_context: Vec::new(),
        };
        let result = Message {
            role: MessageRole::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("call-1").unwrap(),
                content: "written".into(),
                is_error: false,
            }],
            cache_control: None,
            is_meta: false,
            skill_context: Vec::new(),
        };
        let raw = [
            Message::text(MessageRole::User, "create"),
            call,
            result,
            Message::text(MessageRole::Assistant, "done"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, message)| super::super::projection::message_to_data(message, 10, index))
        .collect::<Vec<_>>();
        let protocol = raw
            .iter()
            .cloned()
            .map(poem_protocol::Message::from)
            .collect::<Vec<_>>();
        let transcript = poem_session::Transcript::from_messages(&protocol).unwrap();
        let decoded = poem_session::Transcript::decode_text(&transcript.encode_text()).unwrap();
        let raw = super::super::projection::restore_canonical_message_records(&decoded).unwrap();
        let snapshot = serde_json::to_string(&raw).unwrap();
        let display = project_messages_for_display(raw.clone());
        assert_eq!(display.len(), 2);
        assert_eq!(display[1].content, "done");
        assert_eq!(display[1].thinking.as_deref(), Some("planning"));
        assert!(
            matches!(&display[1].process_items[0], ProcessItemData::Text { text } if text == "planning")
        );
        assert_eq!(display[1].tool_uses[0].tool_name, "Write");
        assert_eq!(
            display[1].tool_uses[0].input.as_ref().unwrap()["file_path"],
            "a.py"
        );
        assert_eq!(display[1].tool_uses[0].result, "written");
        assert_eq!(display[1].tool_uses[0].status.as_deref(), Some("complete"));
        assert_eq!(serde_json::to_string(&raw).unwrap(), snapshot);
        assert_eq!(
            serde_json::to_value(project_messages_for_display(display.clone())).unwrap(),
            serde_json::to_value(display).unwrap()
        );
    }
    #[test]
    fn orphan_error_result_is_visible_and_does_not_attach_across_user_turns() {
        let id = ToolUseId::new("old-call").unwrap();
        let call = Message {
            role: MessageRole::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: id.clone(),
                name: "Bash".into(),
                input_json: "{}".into(),
            }],
            cache_control: None,
            is_meta: false,
            skill_context: Vec::new(),
        };
        let result = Message {
            role: MessageRole::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id,
                content: "failed".into(),
                is_error: true,
            }],
            cache_control: None,
            is_meta: false,
            skill_context: Vec::new(),
        };
        let raw = [
            call,
            Message::text(MessageRole::User, "new question"),
            result,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, message)| super::super::projection::message_to_data(message, 0, index))
        .collect();
        let display = project_messages_for_display(raw);
        assert_eq!(display.len(), 3);
        assert_eq!(
            display[0].tool_uses[0].status.as_deref(),
            Some("interrupted")
        );
        assert_eq!(display[2].role, "assistant");
        assert_eq!(display[2].tool_uses[0].status.as_deref(), Some("error"));
        assert!(
            display[2].tool_uses[0]
                .error
                .as_deref()
                .unwrap()
                .contains("failed")
        );
    }
}
