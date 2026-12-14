//! Read-only audit: print counts, never private tool payloads.
use poem_gui_core::session::{MessageData, project_messages_for_display};
use poem_protocol::ContentBlock;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("expected transcript path")?;
    let source = std::fs::read_to_string(path)?;
    let transcript = poem_session::Transcript::decode_text(&source)
        .or_else(|_| poem_session::Transcript::decode_jsonl(&source))?;
    let protocol = transcript.restored_messages()?;
    let calls = protocol
        .iter()
        .flat_map(|message| &message.content)
        .filter(|block| matches!(block, ContentBlock::ToolUse { .. }))
        .count();
    let raw = protocol
        .into_iter()
        .enumerate()
        .map(|(index, message)| MessageData {
            is_meta: message.is_meta,
            skill_context: message.skill_context.clone(),
            id: format!("audit-{index}"),
            role: message.role.as_str().into(),
            content: message.text_content(),
            content_blocks: message.content,
            timestamp: index as i64,
            status: "complete".into(),
            thinking: None,
            process_items: Vec::new(),
            tool_use: None,
            tool_uses: Vec::new(),
            source: None,
        })
        .collect::<Vec<_>>();
    let raw_count = raw.len();
    let display = project_messages_for_display(raw);
    let tools = display
        .iter()
        .flat_map(|message| &message.tool_uses)
        .collect::<Vec<_>>();
    let empty = display
        .iter()
        .filter(|message| {
            message.content.trim().is_empty()
                && message.thinking.as_deref().unwrap_or("").is_empty()
                && message.tool_uses.is_empty()
                && message.process_items.is_empty()
        })
        .count();
    println!(
        "{}",
        serde_json::json!({
            "protocol_messages": raw_count, "protocol_tool_calls": calls,
            "display_messages": display.len(), "display_tools": tools.len(),
            "completed_tools": tools.iter().filter(|tool| tool.status.as_deref() == Some("complete")).count(),
            "error_tools": tools.iter().filter(|tool| tool.status.as_deref() == Some("error")).count(),
            "interrupted_tools": tools.iter().filter(|tool| tool.status.as_deref() == Some("interrupted")).count(),
            "empty_bubbles": empty
        })
    );
    if tools.len() < calls || empty > 0 {
        return Err("display history lost tools or retained empty bubbles".into());
    }
    Ok(())
}
