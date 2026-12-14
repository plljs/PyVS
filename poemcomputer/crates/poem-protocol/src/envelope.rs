//! PoemAI 协议Envelope类型定义模块。
//!
//! 定义跨进程通信的协议封装结构，包括Envelope类型、错误payload和transcript摘要。
//!
//! 文件名称：envelope.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::{Message, ProtocolVersion, SessionId};
use poem_i18n::t;

/// 跨进程协议 envelope 类型枚举。
///
/// 用于标识协议封装的消息类型。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EnvelopeKind {
    /// 请求类型。
    Request,
    /// 响应类型。
    Response,
    /// 事件类型。
    Event,
    /// 错误类型。
    Error,
}

/// 协议 envelope 结构体。
///
/// 用于封装跨进程通信的消息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProtocolEnvelope {
    /// 协议版本号。
    pub version: ProtocolVersion,
    /// envelope类型。
    pub kind: EnvelopeKind,
    /// 当前会话ID（可选）。
    pub session_id: Option<SessionId>,
    /// 方法或事件名。
    pub name: String,
    /// 请求ID（可选）。
    pub request_id: Option<String>,
    /// JSON payload原文。
    pub payload_json: String,
}

impl ProtocolEnvelope {
    /// 创建 envelope。
    ///
    /// # 参数
    /// - `version`: 协议版本号
    /// - `kind`: envelope类型
    /// - `name`: 方法或事件名
    /// - `payload_json`: JSON payload原文
    ///
    /// # 返回值
    /// 成功返回Ok(ProtocolEnvelope)，失败返回Err(String)
    ///
    /// # 功能说明
    /// 该函数创建协议封装对象，name不能为空字符串。
    /// 如果name为空，返回错误信息。
    pub fn new(
        version: ProtocolVersion,
        kind: EnvelopeKind,
        name: impl Into<String>,
        payload_json: impl Into<String>,
    ) -> Result<Self, String> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(t("protocol.error.envelopeNameEmpty"));
        }
        Ok(Self {
            version,
            kind,
            session_id: None,
            name,
            request_id: None,
            payload_json: payload_json.into(),
        })
    }

    /// 附加会话 ID。
    ///
    /// # 参数
    /// - `self`: 当前的ProtocolEnvelope对象
    /// - `session_id`: 要附加的会话ID
    ///
    /// # 返回值
    /// 返回带有session_id的ProtocolEnvelope对象
    ///
    /// # 功能说明
    /// 该函数为envelope添加会话ID标识，用于追踪请求来源。
    pub fn with_session_id(mut self, session_id: SessionId) -> Self {
        self.session_id = Some(session_id);
        self
    }

    /// 附加请求 ID。
    ///
    /// # 参数
    /// - `self`: 当前的ProtocolEnvelope对象
    /// - `request_id`: 要附加的请求ID
    ///
    /// # 返回值
    /// 返回带有request_id的ProtocolEnvelope对象
    ///
    /// # 功能说明
    /// 该函数为envelope添加请求ID，用于请求-响应配对。
    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }
}

/// 协议错误 envelope payload 结构体。
///
/// 用于封装协议错误信息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProtocolErrorPayload {
    /// 稳定机器错误码。
    #[serde(default)]
    pub error_code: Option<String>,
    /// 语言系统 key。
    #[serde(default)]
    pub message_key: Option<String>,
    /// 翻译参数。
    #[serde(default)]
    pub params: serde_json::Map<String, serde_json::Value>,
    /// 错误来源。
    #[serde(default)]
    pub source: Option<String>,
    /// 错误类型名称。
    pub error_type: String,
    /// 错误消息内容。
    pub message: String,
    /// 是否可重试标识。
    pub retryable: bool,
}

/// transcript 摘要结构体。
///
/// 用于统计消息记录的关键指标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptSummary {
    /// 消息总数。
    pub messages: usize,
    /// 文本字符总数。
    pub text_chars: usize,
    /// 工具调用总数。
    pub tool_uses: usize,
    /// 工具结果总数。
    pub tool_results: usize,
}

/// 汇总 transcript，用于测试 fixture 和远程桥接审计。
///
/// # 参数
/// - `messages`: 消息列表
///
/// # 返回值
/// 返回TranscriptSummary结构体，包含统计信息
///
/// # 功能说明
/// 该函数遍历所有消息，统计消息数、文本字符数、工具调用数和工具结果数。
/// 用于测试验证和远程桥接审计。
pub fn summarize_transcript(messages: &[Message]) -> TranscriptSummary {
    let mut summary = TranscriptSummary {
        messages: messages.len(),
        text_chars: 0,
        tool_uses: 0,
        tool_results: 0,
    };
    for message in messages {
        summary.text_chars += message.text_content().chars().count();
        summary.tool_uses += message.tool_uses().len();
        summary.tool_results += message.tool_result_ids().len();
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContentBlock, MessageRole, ToolUseId};

    /// 测试envelope要求name不为空。
    ///
    /// # 功能说明
    /// 验证正常name可以创建envelope，空name会返回错误。
    #[test]
    fn envelope_requires_name() {
        assert!(
            ProtocolEnvelope::new(ProtocolVersion::V1, EnvelopeKind::Request, "query", "{}")
                .is_ok()
        );
        assert!(
            ProtocolEnvelope::new(ProtocolVersion::V1, EnvelopeKind::Request, " ", "{}").is_err()
        );
    }

    /// 测试transcript摘要统计功能。
    ///
    /// # 功能说明
    /// 验证summarize_transcript函数能正确统计消息数、文本字符数、工具调用数和工具结果数。
    #[test]
    fn transcript_summary_counts_blocks() {
        let id = ToolUseId::new("tool-1").unwrap();
        let messages = vec![
            Message::text(MessageRole::User, "hello"),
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
                    content: "ok".to_string(),
                    is_error: false,
                }],
            ),
        ];
        let summary = summarize_transcript(&messages);
        assert_eq!(summary.messages, 3);
        assert_eq!(summary.text_chars, 5);
        assert_eq!(summary.tool_uses, 1);
        assert_eq!(summary.tool_results, 1);
    }
}
