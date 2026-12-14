//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：conversation_recovery.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::transcript::LEGACY_ATTACHMENT_MESSAGE_PREFIX;
use poem_protocol::{ContentBlock, Message, MessageRole, ToolUseId};
use std::collections::BTreeSet;

/// TS `utils/messages.ts` 哨兵消息，在持久化的轮次以用户提示结尾且尚未执行恢复操作时插入。
pub const NO_RESPONSE_REQUESTED: &str = "No response requested.";

/// TS 合成的继续提示，用于规范化被中断的工具轮次。
pub const CONTINUE_FROM_INTERRUPTION_PROMPT: &str = "Continue from where you left off.";

/// TS 兼容的恢复反序列化结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeserializedConversation {
    /// 确定性恢复清理后的消息列表。
    pub messages: Vec<Message>,
    /// 检测到的中断状态。
    pub turn_interruption_state: TurnInterruptionState,
}

/// 与 TS `TurnInterruptionState` 对齐的恢复中断状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnInterruptionState {
    /// 未检测到中断的提示或轮次。
    None,
    /// 最后一个用户提示尚未收到任何助手响应。
    InterruptedPrompt { message: Message },
    /// 工具结果或类似附件的用户轮次被中断；TS 通过追加合成继续提示将其转换为中断的提示。
    InterruptedTurn,
}

/// 确定性地恢复已持久化的消息以供继续使用。
///
/// 该函数覆盖了 TS `deserializeMessagesWithInterruptDetection()` 的纯消息清理部分：
///
/// - 移除没有匹配 tool_result 的助手 tool_use 消息；
/// - 移除孤立的仅包含思考内容的助手消息；
/// - 移除仅包含空白字符的助手文本消息；
/// - 被中断的工具轮次会追加合成的继续提示；
/// - 在尾部用户消息之后插入 `No response requested.` 哨兵消息，
///   确保恢复后的对话即使不继续也是 API 有效的。
pub fn deserialize_messages_with_interrupt_detection(
    serialized_messages: &[Message],
) -> DeserializedConversation {
    let mut messages = filter_unresolved_tool_uses(serialized_messages);
    messages = filter_orphaned_thinking_only_assistant_messages(&messages);
    messages = filter_whitespace_only_assistant_messages(&messages);

    let mut turn_interruption_state = detect_turn_interruption(&messages);
    if matches!(
        turn_interruption_state,
        TurnInterruptionState::InterruptedTurn
    ) {
        let continuation =
            Message::text(MessageRole::User, CONTINUE_FROM_INTERRUPTION_PROMPT).with_meta(true);
        messages.push(continuation.clone());
        turn_interruption_state = TurnInterruptionState::InterruptedPrompt {
            message: continuation,
        };
    }

    if let Some(last_relevant_idx) = last_turn_relevant_index(&messages)
        && messages[last_relevant_idx].role == MessageRole::User
    {
        messages.insert(
            last_relevant_idx + 1,
            Message::text(MessageRole::Assistant, NO_RESPONSE_REQUESTED),
        );
    }

    DeserializedConversation {
        messages,
        turn_interruption_state,
    }
}

/// 便捷封装，对应 TS `deserializeMessages()`。
pub fn deserialize_messages(serialized_messages: &[Message]) -> Vec<Message> {
    deserialize_messages_with_interrupt_detection(serialized_messages).messages
}

fn filter_unresolved_tool_uses(messages: &[Message]) -> Vec<Message> {
    let resolved_ids = messages
        .iter()
        .flat_map(|message| message.tool_result_ids())
        .map(|id| id.as_str().to_string())
        .collect::<BTreeSet<_>>();

    messages
        .iter()
        .filter(|message| {
            if message.role != MessageRole::Assistant {
                return true;
            }
            let tool_uses = message.tool_uses();
            tool_uses.is_empty()
                || tool_uses
                    .iter()
                    .all(|id| resolved_ids.contains(id.as_str()))
        })
        .cloned()
        .collect()
}

fn filter_orphaned_thinking_only_assistant_messages(messages: &[Message]) -> Vec<Message> {
    messages
        .iter()
        .filter(|message| {
            !(message.role == MessageRole::Assistant
                && !message.content.is_empty()
                && message
                    .content
                    .iter()
                    .all(|block| matches!(block, ContentBlock::Thinking { .. })))
        })
        .cloned()
        .collect()
}

fn filter_whitespace_only_assistant_messages(messages: &[Message]) -> Vec<Message> {
    messages
        .iter()
        .filter(|message| {
            !(message.role == MessageRole::Assistant
                && !message.content.is_empty()
                && message.content.iter().all(|block| match block {
                    ContentBlock::Text { text } => text.trim().is_empty(),
                    _ => false,
                }))
        })
        .cloned()
        .collect()
}

fn detect_turn_interruption(messages: &[Message]) -> TurnInterruptionState {
    let Some(last_idx) = last_turn_relevant_index(messages) else {
        return TurnInterruptionState::None;
    };
    let last = &messages[last_idx];
    match last.role {
        MessageRole::Assistant => TurnInterruptionState::None,
        MessageRole::System => TurnInterruptionState::None,
        MessageRole::User => {
            if last.is_meta {
                return TurnInterruptionState::None;
            }
            if is_legacy_attachment_placeholder(last) {
                return TurnInterruptionState::InterruptedTurn;
            }
            if is_tool_result_message(last) {
                if is_terminal_tool_result(last, messages, last_idx) {
                    TurnInterruptionState::None
                } else {
                    TurnInterruptionState::InterruptedTurn
                }
            } else {
                TurnInterruptionState::InterruptedPrompt {
                    message: last.clone(),
                }
            }
        }
    }
}

fn last_turn_relevant_index(messages: &[Message]) -> Option<usize> {
    messages
        .iter()
        .rposition(|message| message.role != MessageRole::System)
}

fn is_tool_result_message(message: &Message) -> bool {
    message.content.iter().any(ContentBlock::is_tool_result)
}

fn is_legacy_attachment_placeholder(message: &Message) -> bool {
    message.content.iter().any(|block| match block {
        ContentBlock::Text { text } => text.starts_with(LEGACY_ATTACHMENT_MESSAGE_PREFIX),
        _ => false,
    })
}

fn is_terminal_tool_result(result: &Message, messages: &[Message], result_idx: usize) -> bool {
    let Some(tool_use_id) = first_tool_result_id(result) else {
        return false;
    };
    for message in messages[..result_idx].iter().rev() {
        if message.role != MessageRole::Assistant {
            continue;
        }
        for block in &message.content {
            if let ContentBlock::ToolUse { id, name, .. } = block
                && id == tool_use_id
                && is_terminal_tool_name(name)
            {
                return true;
            }
        }
    }
    false
}

fn first_tool_result_id(message: &Message) -> Option<&ToolUseId> {
    message.content.iter().find_map(|block| match block {
        ContentBlock::ToolResult { tool_use_id, .. }
        | ContentBlock::ToolResultBlocks { tool_use_id, .. } => Some(tool_use_id),
        _ => None,
    })
}

fn is_terminal_tool_name(name: &str) -> bool {
    matches!(name, "Brief" | "brief" | "SendUserFile")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_id(value: &str) -> ToolUseId {
        ToolUseId::new(value).unwrap()
    }

    #[test]
    fn trailing_user_prompt_gets_no_response_sentinel_like_ts_resume() {
        let prompt = Message::text(MessageRole::User, "write tests");
        let result = deserialize_messages_with_interrupt_detection(&[prompt.clone()]);

        assert_eq!(
            result.turn_interruption_state,
            TurnInterruptionState::InterruptedPrompt { message: prompt }
        );
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[0].role, MessageRole::User);
        assert_eq!(result.messages[1].role, MessageRole::Assistant);
        assert_eq!(result.messages[1].text_content(), NO_RESPONSE_REQUESTED);
    }

    #[test]
    fn unresolved_tool_use_is_removed_before_interruption_detection() {
        let id = tool_id("toolu_missing");
        let messages = vec![
            Message::text(MessageRole::User, "read file"),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id,
                    name: "Read".to_string(),
                    input_json: r#"{"file_path":"a.txt"}"#.to_string(),
                }],
            ),
        ];

        let result = deserialize_messages_with_interrupt_detection(&messages);

        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[0].role, MessageRole::User);
        assert_eq!(result.messages[1].role, MessageRole::Assistant);
        assert_eq!(result.messages[1].text_content(), NO_RESPONSE_REQUESTED);
        assert!(matches!(
            result.turn_interruption_state,
            TurnInterruptionState::InterruptedPrompt { .. }
        ));
    }

    #[test]
    fn unresolved_tool_result_turn_gets_continue_prompt_and_sentinel() {
        let id = tool_id("toolu_1");
        let messages = vec![
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "Read".to_string(),
                    input_json: "{}".to_string(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "partial".to_string(),
                    is_error: false,
                }],
            ),
        ];

        let result = deserialize_messages_with_interrupt_detection(&messages);

        assert_eq!(result.messages.len(), 4);
        assert_eq!(
            result.messages[2].text_content(),
            CONTINUE_FROM_INTERRUPTION_PROMPT
        );
        assert!(result.messages[2].is_meta);
        assert_eq!(result.messages[3].text_content(), NO_RESPONSE_REQUESTED);
        assert!(matches!(
            result.turn_interruption_state,
            TurnInterruptionState::InterruptedPrompt { .. }
        ));
    }

    #[test]
    fn terminal_brief_tool_result_is_not_marked_interrupted() {
        let id = tool_id("toolu_brief");
        let messages = vec![
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "Brief".to_string(),
                    input_json: "{}".to_string(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "sent".to_string(),
                    is_error: false,
                }],
            ),
        ];

        let result = deserialize_messages_with_interrupt_detection(&messages);

        assert_eq!(result.messages.len(), 3);
        assert_eq!(result.messages[2].text_content(), NO_RESPONSE_REQUESTED);
        assert_eq!(result.turn_interruption_state, TurnInterruptionState::None);
    }

    #[test]
    fn whitespace_and_orphan_thinking_assistants_are_removed() {
        let messages = vec![
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::Text {
                    text: "\n\n\t".to_string(),
                }],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::Thinking {
                    thinking: "private".to_string(),
                    state: None,
                }],
            ),
            Message::text(MessageRole::Assistant, "done"),
        ];

        let result = deserialize_messages_with_interrupt_detection(&messages);

        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].text_content(), "done");
        assert_eq!(result.turn_interruption_state, TurnInterruptionState::None);
    }

    #[test]
    fn trailing_system_message_does_not_mask_user_prompt_sentinel_position() {
        let messages = vec![
            Message::text(MessageRole::User, "hello"),
            Message::text(MessageRole::System, "bookkeeping"),
        ];

        let result = deserialize_messages_with_interrupt_detection(&messages);

        assert_eq!(result.messages.len(), 3);
        assert_eq!(result.messages[0].role, MessageRole::User);
        assert_eq!(result.messages[1].role, MessageRole::Assistant);
        assert_eq!(result.messages[1].text_content(), NO_RESPONSE_REQUESTED);
        assert_eq!(result.messages[2].role, MessageRole::System);
    }
}
