//! 消息工具函数。
//!
//! 本模块对齐 TS `utils/messages.ts`，提供消息操作工具。

use serde::{Deserialize, Serialize};

/// 消息类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageType {
    /// 用户消息。
    User,
    /// 助手消息。
    Assistant,
    /// 系统消息。
    System,
    /// 工具结果。
    ToolResult,
    /// 工具调用。
    ToolUse,
}

/// 消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// 消息类型。
    pub message_type: MessageType,
    /// 消息内容。
    pub content: String,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// 创建用户消息。
pub fn user_message(content: impl Into<String>) -> Message {
    Message {
        message_type: MessageType::User,
        content: content.into(),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建助手消息。
pub fn assistant_message(content: impl Into<String>) -> Message {
    Message {
        message_type: MessageType::Assistant,
        content: content.into(),
        timestamp: chrono::Utc::now(),
    }
}

/// 创建系统消息。
pub fn system_message(content: impl Into<String>) -> Message {
    Message {
        message_type: MessageType::System,
        content: content.into(),
        timestamp: chrono::Utc::now(),
    }
}

/// 获取消息的文本内容。
pub fn get_text_content(message: &Message) -> &str {
    &message.content
}

/// 判断消息是否为用户消息。
pub fn is_user_message(message: &Message) -> bool {
    message.message_type == MessageType::User
}

/// 判断消息是否为助手消息。
pub fn is_assistant_message(message: &Message) -> bool {
    message.message_type == MessageType::Assistant
}

/// 判断消息是否为系统消息。
pub fn is_system_message(message: &Message) -> bool {
    message.message_type == MessageType::System
}

/// 获取消息的长度。
pub fn message_length(message: &Message) -> usize {
    message.content.len()
}

/// 截断消息内容。
pub fn truncate_message(message: &Message, max_len: usize) -> Message {
    let content = if message.content.len() > max_len {
        format!("{}...", &message.content[..max_len - 3])
    } else {
        message.content.clone()
    };
    Message {
        message_type: message.message_type.clone(),
        content,
        timestamp: message.timestamp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_message_creation() {
        let msg = user_message("hello");
        assert_eq!(msg.message_type, MessageType::User);
        assert_eq!(msg.content, "hello");
    }

    #[test]
    fn test_message_helpers() {
        let msg = assistant_message("response");
        assert!(is_assistant_message(&msg));
        assert!(!is_user_message(&msg));
    }

    #[test]
    fn test_truncate_message() {
        let msg = user_message("hello world this is a long message");
        let truncated = truncate_message(&msg, 10);
        assert!(truncated.content.len() <= 10);
    }
}
