use super::ToolResultData;
use serde_json::Value;

/// Placeholders must never replace the name recorded by ToolStarted/ToolUse.
pub fn has_recorded_tool_name(name: &str) -> bool {
    let normalized: String = name
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect();
    !matches!(
        normalized.as_str(),
        "" | "unknown"
            | "unknowntool"
            | "toolresult"
            | "toolresults"
            | "toolcall"
            | "toolnamenotrecorded"
            | "permission"
            | "工具结果"
            | "工具调用"
            | "未记录工具名称"
    )
}

/// Recover only distinctive result schemas; an arbitrary path does not imply Read.
pub fn infer_tool_name_from_value(value: &Value) -> Option<String> {
    visit_value(value, 0, false)
}

pub(super) fn recover_tool_name(tool: &mut ToolResultData) {
    if !has_recorded_tool_name(&tool.tool_name) {
        if let Some(name) = tool
            .input
            .as_ref()
            .and_then(infer_tool_name_from_value)
            .or_else(|| infer_tool_name_from_value(&tool.result))
        {
            tool.tool_name = name;
        }
    }
}

pub(super) fn has_file_edit_checkpoint(value: &Value) -> bool {
    visit_value(value, 0, true).is_some()
}

fn visit_value(value: &Value, depth: usize, checkpoints_only: bool) -> Option<String> {
    if depth > 8 {
        return None;
    }
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            let trimmed = trimmed
                .strip_prefix("```")
                .map(|text| text.strip_suffix("```").unwrap_or(text).trim())
                .unwrap_or(trimmed);
            let trimmed = trimmed
                .strip_prefix("json")
                .or_else(|| trimmed.strip_prefix("JSON"))
                .unwrap_or(trimmed)
                .trim();
            serde_json::from_str::<Value>(trimmed)
                .ok()
                .and_then(|parsed| visit_value(&parsed, depth + 1, checkpoints_only))
        }
        Value::Array(items) => items
            .iter()
            .find_map(|item| visit_value(item, depth + 1, checkpoints_only)),
        Value::Object(record) => {
            let has_path = record.get("filePath").is_some_and(Value::is_string);
            let has_original = record
                .get("originalFile")
                .is_some_and(|v| v.is_null() || v.is_string());
            if has_path && has_original {
                let name = if record.get("edits").is_some_and(Value::is_array) {
                    Some("MultiEdit")
                } else if record.get("oldString").is_some_and(Value::is_string)
                    && record.get("newString").is_some_and(Value::is_string)
                {
                    Some("Edit")
                } else if record.get("content").is_some_and(Value::is_string) {
                    Some("Write")
                } else {
                    None
                };
                if let Some(name) = name {
                    return Some(name.into());
                }
            }
            if !checkpoints_only {
                for key in ["tool_name", "toolName", "tool"] {
                    if let Some(name) = record
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|name| has_recorded_tool_name(name))
                    {
                        return Some(name.into());
                    }
                }
                if record.get("scope").and_then(Value::as_str)
                    == Some("native_durable_agent_channels")
                    && record.get("channels").is_some_and(Value::is_array)
                {
                    return Some("ListAgentChannels".into());
                }
            }
            [
                "result",
                "output",
                "data",
                "content",
                "text",
                "structuredContent",
                "tool_result",
                "toolResult",
            ]
            .iter()
            .filter_map(|key| record.get(*key))
            .find_map(|nested| visit_value(nested, depth + 1, checkpoints_only))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{
        MessageData, ProcessItemData, SessionHandler, project_messages_for_display,
    };
    use poem_protocol::{ContentBlock, ToolUseId};
    use serde_json::json;

    #[test]
    fn tool_history_recovers_only_distinctive_legacy_results() {
        for placeholder in [
            "",
            " ",
            "unknown",
            "tool_result",
            "Tool results",
            "Tool name not recorded",
            "未记录工具名称",
        ] {
            assert!(!has_recorded_tool_name(placeholder));
        }
        assert!(has_recorded_tool_name("mcp__server__custom_tool"));
        assert_eq!(
            infer_tool_name_from_value(&json!({"content": [{"type":"text", "text":
            r#"{"scope":"native_durable_agent_channels","session_id":"s","channels":[]}"#}]})),
            Some("ListAgentChannels".into())
        );
        assert_eq!(
            infer_tool_name_from_value(
                &json!({"filePath":"a.rs","originalFile":"a","content":"b"})
            ),
            Some("Write".into())
        );
        assert_eq!(
            infer_tool_name_from_value(
                &json!({"filePath":"a.rs","originalFile":"a","oldString":"a","newString":"b"})
            ),
            Some("Edit".into())
        );
        assert_eq!(
            infer_tool_name_from_value(&json!({"filePath":"a.rs","originalFile":"a","edits":[]})),
            Some("MultiEdit".into())
        );
        assert_eq!(
            infer_tool_name_from_value(&json!({"scope":"unrelated","channels":[]})),
            None
        );
        assert_eq!(
            infer_tool_name_from_value(&json!({"filePath":"a.rs","content":"b"})),
            None
        );
    }

    #[test]
    fn tool_history_edit_checkpoint_survives_restart_and_display_projection() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let gui = root.path().join("gui");
        let handler = SessionHandler::new(gui.clone());
        handler.set_poemai_working_directory(&workspace);
        let session = handler
            .create_session_checked(Some("edit history".into()), None)
            .unwrap();
        let id = ToolUseId::generated();
        let checkpoint = json!({"filePath":"src/main.rs","originalFile":"old\n","oldString":"old","newString":"new"});
        let tool = ToolResultData {
            tool_use_id: Some(id.as_str().into()),
            tool_name: String::new(),
            result: checkpoint.clone(),
            success: true,
            error: None,
            status: Some("complete".into()),
            input: Some(json!({"file_path":"src/main.rs","old_string":"old","new_string":"new"})),
            progress: vec![],
            images: vec![],
        };
        let message = MessageData {
            is_meta: false,
            skill_context: vec![],
            id: "edited-turn".into(),
            role: "assistant".into(),
            content: "done".into(),
            content_blocks: vec![
                ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "Edit".into(),
                    input_json: tool.input.as_ref().unwrap().to_string(),
                },
                ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "The file has been updated successfully.".into(),
                    is_error: false,
                },
                ContentBlock::Text {
                    text: "done".into(),
                },
            ],
            timestamp: 1,
            status: "complete".into(),
            thinking: None,
            process_items: vec![ProcessItemData::Tool { tool: tool.clone() }],
            tool_use: Some(tool.clone()),
            tool_uses: vec![tool],
            source: None,
        };
        handler
            .add_message_to_session(&session.id, message)
            .unwrap();
        drop(handler);
        let restarted = SessionHandler::new(gui);
        restarted.set_poemai_working_directory(&workspace);
        let restored = restarted.load_session(&session.id).unwrap().messages;
        let snapshot = restored.clone();
        let displayed = project_messages_for_display(restored);
        let tool = &displayed[0].tool_uses[0];
        assert_eq!(tool.tool_name, "Edit");
        assert_eq!(tool.result, checkpoint);
        assert_eq!(tool.status.as_deref(), Some("complete"));
        assert!(
            matches!(&displayed[0].process_items[0], ProcessItemData::Tool { tool } if tool.tool_name == "Edit" && tool.result == checkpoint)
        );
        assert_eq!(project_messages_for_display(displayed.clone()), displayed);
        assert_eq!(
            restarted.load_session(&session.id).unwrap().messages,
            snapshot,
            "display recovery must not rewrite model history"
        );
    }

    #[test]
    fn tool_history_process_only_checkpoint_is_available_to_edited_files_card() {
        let message: MessageData = serde_json::from_value(json!({
            "id":"legacy", "role":"assistant", "content":"done", "timestamp":1, "status":"complete", "tool_use":null,
            "process_items":[{"type":"tool","tool":{"tool_use_id":"write-1","tool_name":"", "result":{
                "filePath":"a.rs","originalFile":null,"content":"hello"},"success":true,"error":null,"status":"complete"}}]
        })).unwrap();
        let displayed = project_messages_for_display(vec![message]);
        assert_eq!(displayed[0].tool_uses[0].tool_name, "Write");
        assert!(has_file_edit_checkpoint(&displayed[0].tool_uses[0].result));
    }
}
