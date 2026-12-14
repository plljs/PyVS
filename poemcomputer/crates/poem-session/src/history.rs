//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：history.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_i18n::t_with_params;
use poem_protocol::{Message, SessionId};
use serde::{Deserialize, Serialize};

/// 历史事件。
///
/// 当前历史事件覆盖消息追加、会话恢复和系统标记。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum HistoryEvent {
    /// 追加消息。
    Message(Message),
    /// 恢复会话。
    Resumed {
        /// 恢复来源。
        from: SessionId,
    },
    /// 系统标记。
    Marker {
        /// 标记文本。
        label: String,
    },
}

/// 会话历史。
///
/// 该结构按顺序保存事件，用于 transcript 和 resume 构建。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionHistory {
    /// 会话 ID。
    pub session_id: SessionId,
    /// 事件列表。
    pub events: Vec<HistoryEvent>,
}

impl SessionHistory {
    /// 创建空历史。
    ///
    /// `session_id` 是会话 ID；返回值没有事件。
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            events: Vec::new(),
        }
    }

    /// 追加事件。
    ///
    /// `event` 是历史事件；函数只修改内存状态。
    pub fn push(&mut self, event: HistoryEvent) {
        self.events.push(event);
    }

    /// 返回事件数量。
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// 返回协议消息数量。
    pub fn message_count(&self) -> usize {
        self.events
            .iter()
            .filter(|event| matches!(event, HistoryEvent::Message(_)))
            .count()
    }

    /// 判断历史是否为空。
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// 获取上下文消息列表。
    ///
    /// 返回值从历史中提取消息事件，用于构建 API 请求上下文。
    pub fn context_messages(&self) -> Vec<&Message> {
        self.events
            .iter()
            .filter_map(|event| match event {
                HistoryEvent::Message(message) => Some(message),
                _ => None,
            })
            .collect()
    }

    /// 截断历史到指定消息数量。
    ///
    /// `max_messages` 是最大保留消息数；函数保留最新的消息。
    pub fn truncate(&mut self, max_messages: usize) {
        let message_count = self.message_count();
        if message_count <= max_messages {
            return;
        }
        let to_remove = message_count - max_messages;
        let mut removed = 0;
        self.events.retain(|event| {
            if removed >= to_remove {
                return true;
            }
            if matches!(event, HistoryEvent::Message(_)) {
                removed += 1;
                false
            } else {
                true
            }
        });
    }

    /// 压缩历史。
    ///
    /// `max_tokens` 是最大 token 预算；返回值是压缩后的事件数。
    /// 使用字符数/4 估算 token 数，保留最新的消息，截断最旧的。
    /// 在截断边界插入 compact marker 标记压缩位置。
    pub fn compact(&mut self, max_tokens: usize) -> usize {
        let total_tokens = estimate_history_tokens(self);
        if total_tokens <= max_tokens {
            return self.events.len();
        }

        // 计算需要保留的事件数：从最新的事件开始向前累计 token
        let mut keep_count = 0;
        let mut accumulated_tokens = 0;
        for event in self.events.iter().rev() {
            let event_tokens = estimate_event_tokens(event);
            if accumulated_tokens + event_tokens > max_tokens {
                break;
            }
            accumulated_tokens += event_tokens;
            keep_count += 1;
        }

        // 至少保留一个事件
        if keep_count == 0 && !self.events.is_empty() {
            keep_count = 1;
        }

        let total = self.events.len();
        if keep_count >= total {
            return self.events.len();
        }

        let remove_count = total - keep_count;
        // 保留 Marker 和 Resumed 事件，只截断 Message 事件
        let mut messages_removed = 0;
        self.events.retain(|event| {
            if messages_removed >= remove_count {
                return true;
            }
            if matches!(event, HistoryEvent::Message(_)) {
                messages_removed += 1;
                false
            } else {
                true
            }
        });

        // 在开头插入 compact marker
        self.events.insert(
            0,
            HistoryEvent::Marker {
                label: t_with_params(
                    "session.compressedMessages",
                    &[
                        ("count", &remove_count.to_string()),
                        ("tokens", &total_tokens.to_string()),
                    ],
                ),
            },
        );

        self.events.len()
    }

    /// 合并两个历史。
    ///
    /// `other` 是待合并的历史；函数将 `other` 的事件追加到当前历史末尾。
    /// 两个历史的 session_id 必须相同，否则返回错误。
    pub fn merge(&mut self, other: &SessionHistory) -> Result<(), crate::SessionError> {
        if self.session_id != other.session_id {
            return Err(crate::SessionError::InvalidInput {
                reason: t_with_params(
                    "session.sessionIdMismatch",
                    &[
                        ("id1", self.session_id.as_str()),
                        ("id2", other.session_id.as_str()),
                    ],
                ),
            });
        }
        self.events.extend(other.events.iter().cloned());
        Ok(())
    }
}

/// 估算历史的总 token 数。
///
/// 使用字符数/4 作为简单估算。
fn estimate_history_tokens(history: &SessionHistory) -> usize {
    history.events.iter().map(estimate_event_tokens).sum()
}

/// 估算单个事件的 token 数。
///
/// 使用字符数/4 作为简单估算。
fn estimate_event_tokens(event: &HistoryEvent) -> usize {
    let char_count = match event {
        HistoryEvent::Message(message) => message
            .content
            .iter()
            .map(|block| match block {
                poem_protocol::ContentBlock::Text { text } => text.len(),
                poem_protocol::ContentBlock::ToolUse {
                    name, input_json, ..
                } => name.len() + input_json.len(),
                poem_protocol::ContentBlock::ToolResult { content, .. } => content.len(),
                poem_protocol::ContentBlock::ToolResultBlocks { content, .. } => content
                    .iter()
                    .map(|block| match block {
                        poem_protocol::ToolResultContentBlock::Text { text } => text.len(),
                        poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                            tool_name.len() + 16
                        }
                        poem_protocol::ToolResultContentBlock::Image { media_type, .. } => {
                            media_type.len() + 100
                        }
                    })
                    .sum(),
                poem_protocol::ContentBlock::Image { media_type, .. } => media_type.len() + 100,
                poem_protocol::ContentBlock::Thinking { thinking, .. } => thinking.len(),
                poem_protocol::ContentBlock::Audio { media_type, .. }
                | poem_protocol::ContentBlock::Document { media_type, .. } => {
                    media_type.len() + 100
                }
            })
            .sum::<usize>(),
        HistoryEvent::Resumed { from } => from.as_str().len(),
        HistoryEvent::Marker { label } => label.len(),
    };
    // 字符数/4 估算 token，至少 1
    (char_count / 4).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::MessageRole;

    fn make_message(text: &str) -> HistoryEvent {
        HistoryEvent::Message(Message::text(MessageRole::User, text.to_string()))
    }

    /// 校验基本追加和长度。
    #[test]
    fn push_and_len() {
        let mut history = SessionHistory::new(SessionId::new("s1").unwrap());
        assert!(history.is_empty());
        history.push(make_message("hello"));
        assert_eq!(history.len(), 1);
        assert!(!history.is_empty());
    }

    /// 校验上下文消息提取。
    #[test]
    fn context_messages_extracts_only_messages() {
        let mut history = SessionHistory::new(SessionId::new("s2").unwrap());
        history.push(make_message("a"));
        history.push(HistoryEvent::Marker {
            label: "m".to_string(),
        });
        history.push(make_message("b"));
        let msgs = history.context_messages();
        assert_eq!(msgs.len(), 2);
    }

    /// 校验截断保留最新消息。
    #[test]
    fn truncate_keeps_newest() {
        let mut history = SessionHistory::new(SessionId::new("s3").unwrap());
        history.push(make_message("old1"));
        history.push(make_message("old2"));
        history.push(make_message("new1"));
        history.push(make_message("new2"));
        history.truncate(2);
        let msgs = history.context_messages();
        assert_eq!(msgs.len(), 2);
    }

    /// 校验 compact 基于 token 估算。
    #[test]
    fn compact_based_on_token_estimation() {
        let mut history = SessionHistory::new(SessionId::new("s4").unwrap());
        // 每条消息约 100 字符 = 25 tokens
        for i in 0..10 {
            history.push(make_message(&format!(
                "消息内容{i}:这是一段较长的测试文本用于估算token数量"
            )));
        }
        let original_len = history.len();
        // 设定一个很小的 token 预算，强制压缩
        let result = history.compact(50);
        // 压缩后应该有 marker + 保留的消息
        assert!(result < original_len + 1); // +1 是 marker 本身
        // 第一个事件应该是 compact marker
        assert!(matches!(
            &history.events[0],
            HistoryEvent::Marker { label } if label.contains("已压缩")
        ));
    }

    /// 校验 compact 在预算充足时不压缩。
    #[test]
    fn compact_noop_when_within_budget() {
        let mut history = SessionHistory::new(SessionId::new("s5").unwrap());
        history.push(make_message("短"));
        let result = history.compact(10000);
        assert_eq!(result, 1);
    }

    /// 校验 merge 合并两个历史。
    #[test]
    fn merge_combines_histories() {
        let mut h1 = SessionHistory::new(SessionId::new("s6").unwrap());
        h1.push(make_message("a"));
        let mut h2 = SessionHistory::new(SessionId::new("s6").unwrap());
        h2.push(make_message("b"));
        h2.push(make_message("c"));
        h1.merge(&h2).unwrap();
        assert_eq!(h1.len(), 3);
    }

    /// 校验 merge 拒绝不同 session_id。
    #[test]
    fn merge_rejects_different_session_id() {
        let mut h1 = SessionHistory::new(SessionId::new("s7a").unwrap());
        let h2 = SessionHistory::new(SessionId::new("s7b").unwrap());
        assert!(h1.merge(&h2).is_err());
    }
}
