//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：transcript.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::history::{HistoryEvent, SessionHistory};
use poem_i18n::t_with_params;
use poem_protocol::{ContentBlock, Message, MessageRole, QueryEvent, ToolUseId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

pub(crate) const LEGACY_ATTACHMENT_MESSAGE_PREFIX: &str = "[legacy_attachment:";

/// Transcript 条目。
///
/// 条目使用行文本保存，支持 JSONL 和文本两种序列化格式。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    /// 条目类型。
    pub kind: String,
    /// 条目文本。
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalMessageRecord {
    pub message: Message,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub metadata: serde_json::Value,
}

impl TranscriptEntry {
    pub fn canonical_message(
        message: Message,
        metadata: serde_json::Value,
    ) -> Result<Self, crate::SessionError> {
        let record = CanonicalMessageRecord { message, metadata };
        let text =
            serde_json::to_string(&record).map_err(|error| crate::SessionError::InvalidInput {
                reason: t_with_params(
                    "session.serializeCanonicalMessageRecordFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        Ok(Self {
            kind: "message_record".to_string(),
            text,
        })
    }

    pub fn canonical_message_record(
        &self,
    ) -> Result<Option<CanonicalMessageRecord>, crate::SessionError> {
        if self.kind != "message_record" {
            return Ok(None);
        }
        serde_json::from_str(&self.text).map(Some).map_err(|error| {
            crate::SessionError::InvalidInput {
                reason: t_with_params(
                    "session.messageRecordEntryFormatInvalid",
                    &[("error", &error.to_string())],
                ),
            }
        })
    }
}

/// Transcript。
///
/// Transcript 是可持久化的会话输出视图。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Transcript {
    /// 条目列表。
    pub entries: Vec<TranscriptEntry>,
}

impl Transcript {
    /// 从完整协议消息构建可无损恢复的 canonical transcript。
    pub fn from_messages(messages: &[Message]) -> Result<Self, crate::SessionError> {
        let entries = messages
            .iter()
            .map(|message| {
                serde_json::to_string(message)
                    .map(|text| TranscriptEntry {
                        kind: "message_json".to_string(),
                        text,
                    })
                    .map_err(|error| crate::SessionError::InvalidInput {
                        reason: t_with_params(
                            "session.serializeCanonicalMessageFailed",
                            &[("error", &error.to_string())],
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { entries })
    }

    /// 从历史构建 transcript。
    ///
    /// `history` 是会话历史；返回值按事件顺序生成可写入文本。
    pub fn from_history(history: &SessionHistory) -> Self {
        let entries = history
            .events
            .iter()
            .map(|event| match event {
                HistoryEvent::Message(message) if !message.skill_context.is_empty() => {
                    TranscriptEntry::canonical_message(message.clone(), serde_json::Value::Null)
                        .expect("protocol message serialization must succeed")
                }
                HistoryEvent::Message(message) => TranscriptEntry {
                    kind: transcript_message_kind(message).to_string(),
                    text: format!("{}:{}", message.role.as_str(), message_text(message)),
                },
                HistoryEvent::Resumed { from } => TranscriptEntry {
                    kind: "resumed".to_string(),
                    text: from.as_str().to_string(),
                },
                HistoryEvent::Marker { label } => TranscriptEntry {
                    kind: "marker".to_string(),
                    text: label.clone(),
                },
            })
            .collect();
        Self { entries }
    }

    /// 从查询事件构建 transcript。
    ///
    /// `events` 是 core 产生的查询事件；返回值按事件顺序记录消息、工具、错误和生命周期。
    /// 该函数只转换内存事件，不写入磁盘，也不访问旧项目目录。
    pub fn from_query_events(events: &[QueryEvent]) -> Self {
        let entries = events
            .iter()
            .map(|event| match event {
                QueryEvent::TraceStarted {
                    trace_id,
                    span_id,
                    traceparent,
                    tracestate,
                } => TranscriptEntry {
                    kind: "trace_started".to_string(),
                    text: serde_json::json!({
                        "trace_id": trace_id,
                        "span_id": span_id,
                        "traceparent": traceparent,
                        "tracestate": tracestate,
                    })
                    .to_string(),
                },
                QueryEvent::Started { session_id } => TranscriptEntry {
                    kind: "query_started".to_string(),
                    text: session_id.as_str().to_string(),
                },
                QueryEvent::AssistantDelta { text } => TranscriptEntry {
                    kind: "assistant_delta".to_string(),
                    text: text.clone(),
                },
                QueryEvent::Message { message } => {
                    TranscriptEntry::canonical_message(message.clone(), serde_json::Value::Null)
                        .expect("protocol message serialization must succeed")
                }
                QueryEvent::ToolStarted { tool_use } => TranscriptEntry {
                    kind: "tool_started".to_string(),
                    text: format!(
                        "{}:{}:{}",
                        tool_use.id.as_str(),
                        tool_use.name,
                        tool_use.input_json
                    ),
                },
                QueryEvent::ToolProgress {
                    tool_use_id,
                    message,
                } => TranscriptEntry {
                    kind: "tool_progress".to_string(),
                    text: format!("{}:{message}", tool_use_id.as_str()),
                },
                QueryEvent::ToolFinished { result } => TranscriptEntry {
                    kind: "tool_finished".to_string(),
                    text: serde_json::json!({
                        "tool_use_id": result.tool_use_id.as_str(),
                        "is_error": result.is_error,
                        "content": result.content,
                    })
                    .to_string(),
                },
                QueryEvent::ToolFailed { tool_use_id, error } => TranscriptEntry {
                    kind: "tool_failed".to_string(),
                    text: format!("{}:{error}", tool_use_id.as_str()),
                },
                QueryEvent::PermissionRequested { request } => TranscriptEntry {
                    kind: "permission_requested".to_string(),
                    text: serde_json::json!({
                        "tool_use_id": request.tool_use_id.as_str(),
                        "tool_name": request.tool_name,
                        "reason": request.reason,
                    })
                    .to_string(),
                },
                QueryEvent::PermissionResolved { response } => TranscriptEntry {
                    kind: "permission_resolved".to_string(),
                    text: serde_json::json!({
                        "tool_use_id": response.tool_use_id.as_str(),
                        "behavior": response.behavior.as_str(),
                        "message": response.message.as_deref().unwrap_or(""),
                    })
                    .to_string(),
                },
                QueryEvent::SandboxPermissionRequested { request } => TranscriptEntry {
                    kind: "sandbox_permission_requested".to_string(),
                    text: serde_json::json!({
                        "request_id": request.request_id,
                        "host": request.host,
                        "worker_name": request.worker_name.as_deref().unwrap_or(""),
                    })
                    .to_string(),
                },
                QueryEvent::SandboxPermissionResolved { response } => TranscriptEntry {
                    kind: "sandbox_permission_resolved".to_string(),
                    text: serde_json::json!({
                        "request_id": response.request_id,
                        "host": response.host,
                        "allow": response.allow,
                        "persist_to_settings": response.persist_to_settings,
                    })
                    .to_string(),
                },
                QueryEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => TranscriptEntry {
                    kind: "usage".to_string(),
                    text: format!("input={input_tokens};output={output_tokens}"),
                },
                QueryEvent::Transition { reason, attempt } => TranscriptEntry {
                    kind: "transition".to_string(),
                    text: serde_json::json!({
                        "reason": reason,
                        "attempt": attempt,
                    })
                    .to_string(),
                },
                QueryEvent::ContextCompacted { messages, reason } => TranscriptEntry {
                    kind: "context_compacted".to_string(),
                    text: serde_json::json!({
                        "reason": reason,
                        "message_count": messages.len(),
                        "messages": messages,
                    })
                    .to_string(),
                },
                QueryEvent::CompactBoundary {
                    content,
                    compact_metadata_json,
                } => TranscriptEntry {
                    kind: "compact_boundary".to_string(),
                    text: serde_json::json!({
                        "content": content,
                        "compact_metadata_json": compact_metadata_json,
                    })
                    .to_string(),
                },
                QueryEvent::LegacyAttachment { attachment } => TranscriptEntry {
                    kind: "legacy_attachment".to_string(),
                    text: serde_json::to_string(attachment).unwrap_or_else(|_| {
                        serde_json::json!({
                            "type": attachment.type_name(),
                        })
                        .to_string()
                    }),
                },
                QueryEvent::Finished { session_id } => TranscriptEntry {
                    kind: "query_finished".to_string(),
                    text: session_id.as_str().to_string(),
                },
                QueryEvent::ThinkingDelta { thinking } => TranscriptEntry {
                    kind: "thinking_delta".to_string(),
                    text: thinking.clone(),
                },
                QueryEvent::Ping => TranscriptEntry {
                    kind: "ping".to_string(),
                    text: String::new(),
                },
                QueryEvent::Error {
                    error_type,
                    message,
                } => TranscriptEntry {
                    kind: "error".to_string(),
                    text: format!("{error_type}:{message}"),
                },
            })
            .collect();
        Self { entries }
    }

    /// 编码为文本。
    ///
    /// 返回值是稳定行格式；特殊字符使用调试格式转义。
    pub fn encode_text(&self) -> String {
        let mut output = String::new();
        for entry in &self.entries {
            output.push_str(&entry.kind);
            output.push('\t');
            output.push_str(&format!("{:?}", entry.text));
            output.push('\n');
        }
        output
    }

    /// 从稳定文本解码 transcript。
    ///
    /// `source` 是 `encode_text` 输出的行文本；返回值是 transcript 条目集合。
    /// 该函数不读取磁盘、不写 session 文件；格式错误时返回会话输入错误。
    pub fn decode_text(source: &str) -> Result<Self, crate::SessionError> {
        let mut entries = Vec::new();
        for (index, line) in source.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (kind, encoded_text) =
                line.split_once('\t')
                    .ok_or_else(|| crate::SessionError::InvalidInput {
                        reason: t_with_params(
                            "session.transcriptLineMissingDelimiter",
                            &[("line", &(index + 1).to_string())],
                        ),
                    })?;
            let text = decode_debug_string(encoded_text).ok_or_else(|| {
                crate::SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.transcriptLineTextFormatInvalid",
                        &[("line", &(index + 1).to_string())],
                    ),
                }
            })?;
            entries.push(TranscriptEntry {
                kind: kind.to_string(),
                text,
            });
        }
        Ok(Self { entries })
    }

    /// 编码为 JSONL 格式。
    ///
    /// 每行一个 JSON 对象，便于流式追加和逐行解析。
    /// 返回值是 UTF-8 文本，换行符为 LF。
    pub fn encode_jsonl(&self) -> String {
        let mut output = String::new();
        for entry in &self.entries {
            if let Ok(json) = serde_json::to_string(entry) {
                output.push_str(&json);
                output.push('\n');
            }
        }
        output
    }

    /// 从 JSONL 格式解码 transcript。
    ///
    /// `source` 是 `encode_jsonl` 输出的文本；返回值是 transcript 条目集合。
    /// 空行被跳过，格式错误的行返回错误。
    pub fn decode_jsonl(source: &str) -> Result<Self, crate::SessionError> {
        let mut entries = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let value: serde_json::Value = serde_json::from_str(trimmed).map_err(|error| {
                crate::SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.jsonlLineParseFailed",
                        &[
                            ("line", &(index + 1).to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                }
            })?;
            let entry =
                decode_jsonl_value(value).ok_or_else(|| crate::SessionError::InvalidInput {
                    reason: t_with_params(
                        "session.jsonlLineMissingRecoverableTranscriptField",
                        &[("line", &(index + 1).to_string())],
                    ),
                })?;
            entries.push(entry);
        }
        Ok(Self { entries })
    }

    /// 从 JSONL 格式容错解码 transcript。
    ///
    /// `source` 是 `encode_jsonl` 输出的文本；返回值是 transcript 条目集合和跳过的错误行数。
    /// 空行被跳过，格式错误的行会被跳过并在返回值中计数。
    /// 对齐旧实现 `utils/sessionStorage.ts` 中的 JSONL 解析容错逻辑。
    pub fn decode_jsonl_tolerant(source: &str) -> (Self, usize) {
        let mut entries = Vec::new();
        let mut skipped = 0usize;
        for line in source.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<serde_json::Value>(trimmed)
                .ok()
                .and_then(decode_jsonl_value)
            {
                Some(entry) => entries.push(entry),
                None => skipped += 1,
            }
        }
        (Self { entries }, skipped)
    }

    /// 通过 parentUuid 链解码旧版 TS 项目的 JSONL transcript。
    ///
    /// TS `loadMessagesFromJsonlPath()` 和 `getLastSessionLog()` 不会按照原始文件顺序恢复。
    /// 它们会加载以 `uuid` 为键的 transcript 消息，从 `parentUuid` 计算叶子 UUID，
    /// 选择最新的非侧链叶子节点，然后从 `parentUuid` 回溯到根节点（带循环保护）。
    /// 该辅助函数将确定性链选择逻辑移植到 Rust transcript 边界，同时仍然返回
    /// 当前的轻量级 `TranscriptEntry` 视图。
    pub fn decode_legacy_ts_jsonl_main_chain(source: &str) -> Result<Self, crate::SessionError> {
        Self::decode_legacy_ts_jsonl_main_chain_with_cwd(source, None)
    }

    /// 使用 `cwd` 解码旧版 TS 项目的 JSONL transcript，用于 TS 风格的附件 displayPath 回填。
    pub fn decode_legacy_ts_jsonl_main_chain_with_cwd(
        source: &str,
        cwd: Option<&Path>,
    ) -> Result<Self, crate::SessionError> {
        let mut messages = BTreeMap::<String, LegacyTsChainMessage>::new();
        let mut progress_bridge = HashMap::<String, Option<String>>::new();
        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                continue;
            };
            if let Some((uuid, parent_uuid)) = decode_legacy_progress_bridge(&value) {
                let bridged_parent = parent_uuid
                    .as_deref()
                    .and_then(|parent| progress_bridge.get(parent))
                    .cloned()
                    .unwrap_or(parent_uuid);
                progress_bridge.insert(uuid, bridged_parent);
                continue;
            }
            if let Some(message) = decode_legacy_ts_chain_message(value, index, cwd) {
                let message = bridge_legacy_message_parent(message, &progress_bridge);
                messages.insert(message.uuid.clone(), message);
            }
        }

        let Some(tip_uuid) = newest_non_sidechain_leaf_uuid(&messages) else {
            return Ok(Self {
                entries: Vec::new(),
            });
        };

        let mut chain_uuids = Vec::new();
        let mut seen = BTreeSet::new();
        let mut current_uuid = Some(tip_uuid.as_str());
        while let Some(uuid) = current_uuid {
            if !seen.insert(uuid.to_string()) {
                break;
            }
            let Some(message) = messages.get(uuid) else {
                break;
            };
            chain_uuids.push(message.uuid.clone());
            current_uuid = message.parent_uuid.as_deref();
        }
        chain_uuids.reverse();
        let chain_uuids = recover_orphaned_parallel_tool_results(&messages, chain_uuids, &mut seen);
        let entries = chain_uuids_to_entries_merging_thinking_siblings(&messages, chain_uuids)?;
        Ok(Self { entries })
    }

    /// 修复 transcript，移除无效条目。
    ///
    /// 返回值是修复后的新 transcript，包含所有有效条目。
    /// 无效条目包括：kind 为空或 text 为空的条目。
    pub fn repair(&self) -> Self {
        let entries = self
            .entries
            .iter()
            .filter(|entry| !entry.kind.is_empty() && !entry.text.is_empty())
            .cloned()
            .collect();
        Self { entries }
    }

    /// 渲染恢复摘要。
    ///
    /// 返回值包含消息、恢复和标记条目数量，用于恢复 UI 和 CLI 诊断。
    /// 该函数不读取外部状态，也不泄漏消息正文。
    pub fn recovery_summary(&self) -> String {
        let messages = self
            .entries
            .iter()
            .filter(|entry| {
                is_transcript_message_kind(&entry.kind)
                    || entry.kind == "message_record"
                    || entry.kind == "message_json"
            })
            .count();
        let tools = self
            .entries
            .iter()
            .filter(|entry| entry.kind.starts_with("tool_"))
            .count();
        let permissions = self
            .entries
            .iter()
            .filter(|entry| {
                entry.kind.starts_with("permission_")
                    || entry.kind.starts_with("sandbox_permission_")
            })
            .count();
        let usage = self
            .entries
            .iter()
            .filter(|entry| entry.kind == "usage")
            .count();
        let resumed = self
            .entries
            .iter()
            .filter(|entry| entry.kind == "resumed")
            .count();
        let markers = self
            .entries
            .iter()
            .filter(|entry| entry.kind == "marker")
            .count();
        format!(
            "messages={messages};tools={tools};permissions={permissions};usage={usage};resumed={resumed};markers={markers}"
        )
    }

    /// 恢复 transcript 中的协议消息。
    ///
    /// 返回值会从 `message` 条目恢复用户、助手和系统文本消息，并从
    /// `tool_finished` 条目恢复可回灌模型的工具结果消息。
    /// 权限和 usage 事件仍保留在 transcript 条目中，用于 UI 诊断和后续上下文压缩。
    /// 函数不访问磁盘，也不调用模型。
    pub fn restored_messages(&self) -> Result<Vec<Message>, crate::SessionError> {
        let mut messages = Vec::new();
        for entry in &self.entries {
            if let Some(record) = entry.canonical_message_record()? {
                messages.push(record.message);
            } else if entry.kind == "message_json" {
                let message: Message = serde_json::from_str(&entry.text).map_err(|error| {
                    crate::SessionError::InvalidInput {
                        reason: t_with_params(
                            "session.messageJsonEntryFormatInvalid",
                            &[("error", &error.to_string())],
                        ),
                    }
                })?;
                messages.push(message);
            } else if is_transcript_message_kind(&entry.kind) {
                let (role_text, text) = entry.text.split_once(':').ok_or_else(|| {
                    crate::SessionError::InvalidInput {
                        reason: t_with_params(
                            "session.messageEntryMissingRoleDelimiter",
                            &[("text", &entry.text)],
                        ),
                    }
                })?;
                let role = parse_message_role(role_text)?;
                let message =
                    Message::text(role, text.to_string()).with_meta(entry.kind == "message_meta");
                messages.push(message);
            } else if entry.kind == "legacy_attachment" {
                if let Some(message) = restore_sidecar_legacy_attachment_message(&entry.text) {
                    messages.push(message);
                }
            } else if entry.kind == "tool_finished" {
                messages.push(parse_tool_result_message(&entry.text)?);
            }
        }
        Ok(messages)
    }

    /// Restore the effective model context, while leaving the full display/audit
    /// history available through `restored_messages`.
    pub fn restored_model_messages(&self) -> Result<Vec<Message>, crate::SessionError> {
        let mut checkpoint = None;
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.kind != "context_compacted" {
                continue;
            }
            let value: serde_json::Value = serde_json::from_str(&entry.text).map_err(|error| {
                crate::SessionError::InvalidInput {
                    reason: format!("Invalid context checkpoint: {error}"),
                }
            })?;
            let Some(raw) = value.get("messages") else {
                continue;
            }; // Older count-only diagnostics.
            let messages: Vec<Message> = serde_json::from_value(raw.clone()).map_err(|error| {
                crate::SessionError::InvalidInput {
                    reason: format!("Invalid context checkpoint messages: {error}"),
                }
            })?;
            if messages.is_empty()
                || value
                    .get("message_count")
                    .and_then(serde_json::Value::as_u64)
                    != Some(messages.len() as u64)
            {
                return Err(crate::SessionError::InvalidInput {
                    reason: "Empty or inconsistent context checkpoint".into(),
                });
            }
            checkpoint = Some((index, messages));
        }
        let Some((index, mut messages)) = checkpoint else {
            return self.restored_messages();
        };
        messages.extend(
            Self {
                entries: self.entries[index + 1..].to_vec(),
            }
            .restored_messages()?,
        );
        Ok(messages)
    }
}

#[derive(Debug, Clone)]
struct LegacyTsChainMessage {
    uuid: String,
    parent_uuid: Option<String>,
    type_text: String,
    is_sidechain: bool,
    assistant_message_id: Option<String>,
    has_tool_result_blocks: bool,
    timestamp_ms: Option<i64>,
    line_index: usize,
    entry: TranscriptEntry,
}

fn decode_legacy_ts_chain_message(
    value: serde_json::Value,
    line_index: usize,
    cwd: Option<&Path>,
) -> Option<LegacyTsChainMessage> {
    let object = value.as_object()?;
    let type_text = object.get("type").and_then(|value| value.as_str())?;
    if !matches!(type_text, "user" | "assistant" | "system" | "attachment") {
        return None;
    }
    let uuid = object.get("uuid").and_then(|value| value.as_str())?;
    let entry = if type_text == "attachment" {
        decode_legacy_attachment(object, cwd)?
    } else {
        let message = object.get("message")?;
        decode_legacy_message(type_text, message)?
    };
    let message = object.get("message");
    Some(LegacyTsChainMessage {
        uuid: uuid.to_string(),
        parent_uuid: object
            .get("parentUuid")
            .and_then(|value| value.as_str())
            .map(ToString::to_string),
        type_text: type_text.to_string(),
        is_sidechain: object
            .get("isSidechain")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        assistant_message_id: if type_text == "assistant" {
            message
                .and_then(|value| value.get("id"))
                .and_then(|value| value.as_str())
                .map(ToString::to_string)
        } else {
            None
        },
        has_tool_result_blocks: type_text == "user"
            && message
                .and_then(|value| value.get("content"))
                .and_then(|value| value.as_array())
                .map(|items| {
                    items.iter().any(|item| {
                        item.get("type").and_then(|value| value.as_str()) == Some("tool_result")
                    })
                })
                .unwrap_or(false),
        timestamp_ms: object
            .get("timestamp")
            .and_then(|value| value.as_str())
            .and_then(parse_legacy_timestamp_ms),
        line_index,
        entry,
    })
}

fn decode_legacy_progress_bridge(value: &serde_json::Value) -> Option<(String, Option<String>)> {
    let object = value.as_object()?;
    if object.get("type").and_then(|value| value.as_str())? != "progress" {
        return None;
    }
    let uuid = object.get("uuid").and_then(|value| value.as_str())?;
    let parent_uuid = object
        .get("parentUuid")
        .and_then(|value| value.as_str())
        .map(ToString::to_string);
    Some((uuid.to_string(), parent_uuid))
}

fn bridge_legacy_message_parent(
    mut message: LegacyTsChainMessage,
    progress_bridge: &HashMap<String, Option<String>>,
) -> LegacyTsChainMessage {
    if let Some(parent_uuid) = message.parent_uuid.as_deref()
        && let Some(bridged_parent) = progress_bridge.get(parent_uuid)
    {
        message.parent_uuid = bridged_parent.clone();
    }
    message
}

fn recover_orphaned_parallel_tool_results(
    messages: &BTreeMap<String, LegacyTsChainMessage>,
    chain: Vec<String>,
    seen: &mut BTreeSet<String>,
) -> Vec<String> {
    let chain_assistants: Vec<&LegacyTsChainMessage> = chain
        .iter()
        .filter_map(|uuid| messages.get(uuid))
        .filter(|message| {
            message.type_text == "assistant" && message.assistant_message_id.is_some()
        })
        .collect();
    if chain_assistants.is_empty() {
        return chain;
    }

    let mut anchor_by_msg_id = BTreeMap::<String, String>::new();
    for assistant in &chain_assistants {
        if let Some(message_id) = &assistant.assistant_message_id {
            anchor_by_msg_id.insert(message_id.clone(), assistant.uuid.clone());
        }
    }

    let mut siblings_by_msg_id = BTreeMap::<String, Vec<&LegacyTsChainMessage>>::new();
    let mut tool_results_by_assistant = BTreeMap::<String, Vec<&LegacyTsChainMessage>>::new();
    for message in messages.values() {
        if message.type_text == "assistant" {
            if let Some(message_id) = &message.assistant_message_id {
                siblings_by_msg_id
                    .entry(message_id.clone())
                    .or_default()
                    .push(message);
            }
        } else if message.type_text == "user"
            && message.has_tool_result_blocks
            && let Some(parent_uuid) = &message.parent_uuid
        {
            tool_results_by_assistant
                .entry(parent_uuid.clone())
                .or_default()
                .push(message);
        }
    }

    let mut processed_groups = BTreeSet::<String>::new();
    let mut inserts = BTreeMap::<String, Vec<String>>::new();
    let mut recovered_count = 0usize;
    for assistant in chain_assistants {
        let Some(message_id) = &assistant.assistant_message_id else {
            continue;
        };
        if !processed_groups.insert(message_id.clone()) {
            continue;
        }

        let mut orphaned_siblings = Vec::<&LegacyTsChainMessage>::new();
        let mut orphaned_tool_results = Vec::<&LegacyTsChainMessage>::new();
        if let Some(group) = siblings_by_msg_id.get(message_id) {
            for sibling in group {
                if !seen.contains(&sibling.uuid) {
                    orphaned_siblings.push(sibling);
                }
            }
            for member in group {
                if let Some(tool_results) = tool_results_by_assistant.get(&member.uuid) {
                    for tool_result in tool_results {
                        if !seen.contains(&tool_result.uuid) {
                            orphaned_tool_results.push(tool_result);
                        }
                    }
                }
            }
        }

        if orphaned_siblings.is_empty() && orphaned_tool_results.is_empty() {
            continue;
        }
        orphaned_siblings.sort_by(|left, right| {
            left.timestamp_ms
                .cmp(&right.timestamp_ms)
                .then_with(|| left.line_index.cmp(&right.line_index))
                .then_with(|| left.uuid.cmp(&right.uuid))
        });
        orphaned_tool_results.sort_by(|left, right| {
            left.timestamp_ms
                .cmp(&right.timestamp_ms)
                .then_with(|| left.line_index.cmp(&right.line_index))
                .then_with(|| left.uuid.cmp(&right.uuid))
        });

        let Some(anchor_uuid) = anchor_by_msg_id.get(message_id) else {
            continue;
        };
        let entries: Vec<String> = orphaned_siblings
            .into_iter()
            .chain(orphaned_tool_results.into_iter())
            .map(|message| {
                seen.insert(message.uuid.clone());
                message.uuid.clone()
            })
            .collect();
        recovered_count += entries.len();
        inserts.insert(anchor_uuid.clone(), entries);
    }

    if recovered_count == 0 {
        return chain;
    }

    let mut result = Vec::with_capacity(chain.len() + recovered_count);
    for uuid in chain {
        result.push(uuid.clone());
        if let Some(entries) = inserts.get(&uuid) {
            result.extend(entries.iter().cloned());
        }
    }
    result
}

fn chain_uuids_to_entries_merging_thinking_siblings(
    messages: &BTreeMap<String, LegacyTsChainMessage>,
    chain_uuids: Vec<String>,
) -> Result<Vec<TranscriptEntry>, crate::SessionError> {
    let mut entries = Vec::<TranscriptEntry>::new();
    let mut pending_thinking_by_message_id = BTreeMap::<String, Vec<ContentBlock>>::new();

    for uuid in chain_uuids {
        let Some(message) = messages.get(&uuid) else {
            continue;
        };
        // Provenance-bearing messages must not be reconstructed from content
        // blocks by the legacy thinking-sibling optimization below.
        if message.entry.kind == "message_json"
            && serde_json::from_str::<serde_json::Value>(&message.entry.text)
                .ok()
                .is_some_and(|value| value.get("skill_context").is_some())
        {
            entries.push(message.entry.clone());
            continue;
        }

        if message.type_text == "assistant"
            && let Some(message_id) = message.assistant_message_id.as_ref()
        {
            if let Some(blocks) = message_json_blocks(&message.entry)? {
                let all_thinking = !blocks.is_empty()
                    && blocks
                        .iter()
                        .all(|block| matches!(block, ContentBlock::Thinking { .. }));
                if all_thinking {
                    pending_thinking_by_message_id
                        .entry(message_id.clone())
                        .or_default()
                        .extend(blocks);
                    continue;
                }

                if let Some(mut thinking) = pending_thinking_by_message_id.remove(message_id) {
                    thinking.extend(blocks);
                    entries.push(TranscriptEntry {
                        kind: "message_json".to_string(),
                        text: serde_json::to_string(&Message::new(
                            MessageRole::Assistant,
                            thinking,
                        ))
                        .map_err(|error| {
                            crate::SessionError::InvalidInput {
                                reason: t_with_params(
                                    "session.mergeLegacyThinkingSiblingFailed",
                                    &[("error", &error.to_string())],
                                ),
                            }
                        })?,
                    });
                    continue;
                }
            }

            if let Some(text) = plain_assistant_message_text(&message.entry)
                && let Some(mut thinking) = pending_thinking_by_message_id.remove(message_id)
            {
                thinking.push(ContentBlock::Text { text });
                entries.push(TranscriptEntry {
                    kind: "message_json".to_string(),
                    text: serde_json::to_string(&Message::new(MessageRole::Assistant, thinking))
                        .map_err(|error| crate::SessionError::InvalidInput {
                            reason: t_with_params(
                                "session.mergeLegacyThinkingTextSiblingFailed",
                                &[("error", &error.to_string())],
                            ),
                        })?,
                });
                continue;
            }
        }

        entries.push(message.entry.clone());
    }

    Ok(entries)
}

fn message_json_blocks(
    entry: &TranscriptEntry,
) -> Result<Option<Vec<ContentBlock>>, crate::SessionError> {
    if entry.kind != "message_json" {
        return Ok(None);
    }
    let message: Message =
        serde_json::from_str(&entry.text).map_err(|error| crate::SessionError::InvalidInput {
            reason: t_with_params(
                "session.messageJsonEntryFormatInvalid",
                &[("error", &error.to_string())],
            ),
        })?;
    Ok(Some(message.content))
}

fn plain_assistant_message_text(entry: &TranscriptEntry) -> Option<String> {
    if !is_transcript_message_kind(&entry.kind) {
        return None;
    }
    let (role, text) = entry.text.split_once(':')?;
    (role == "assistant").then(|| text.to_string())
}

fn newest_non_sidechain_leaf_uuid(
    messages: &BTreeMap<String, LegacyTsChainMessage>,
) -> Option<String> {
    let parent_uuids = messages
        .values()
        .filter_map(|message| message.parent_uuid.as_deref())
        .collect::<BTreeSet<_>>();
    messages
        .values()
        .filter(|message| !message.is_sidechain && !parent_uuids.contains(message.uuid.as_str()))
        .max_by(|left, right| {
            left.timestamp_ms
                .cmp(&right.timestamp_ms)
                .then_with(|| left.line_index.cmp(&right.line_index))
                .then_with(|| left.uuid.cmp(&right.uuid))
        })
        .map(|message| message.uuid.clone())
}

fn parse_legacy_timestamp_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|timestamp| timestamp.timestamp_millis())
}

fn decode_jsonl_value(value: serde_json::Value) -> Option<TranscriptEntry> {
    if let Ok(entry) = serde_json::from_value::<TranscriptEntry>(value.clone())
        && !entry.kind.trim().is_empty()
    {
        return Some(entry);
    }
    let object = value.as_object()?;
    let type_text = object
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("legacy");
    if let Some(message) = object.get("message")
        && let Some(entry) = decode_legacy_message(type_text, message)
    {
        return Some(entry);
    }
    if type_text == "attachment"
        && let Some(entry) = decode_legacy_attachment(object, None)
    {
        return Some(entry);
    }
    let text = serde_json::to_string(&value).ok()?;
    Some(TranscriptEntry {
        kind: format!("legacy_{type_text}"),
        text,
    })
}

fn decode_legacy_attachment(
    object: &serde_json::Map<String, serde_json::Value>,
    cwd: Option<&Path>,
) -> Option<TranscriptEntry> {
    let attachment = object.get("attachment")?.as_object()?;
    let attachment_type = attachment
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let migrated_type = legacy_attachment_migrated_type(attachment_type);
    let label = legacy_attachment_label(attachment, attachment_type, cwd);
    Some(TranscriptEntry {
        kind: "message".to_string(),
        text: format!("user:{LEGACY_ATTACHMENT_MESSAGE_PREFIX}{migrated_type}] {label}"),
    })
}

fn restore_sidecar_legacy_attachment_message(text: &str) -> Option<Message> {
    let attachment: poem_protocol::LegacyAttachment = serde_json::from_str(text).ok()?;
    let attachment_type = attachment.type_name();
    let migrated_type = legacy_attachment_migrated_type(attachment_type);
    let label = sidecar_legacy_attachment_label(&attachment);
    Some(Message::text(
        MessageRole::User,
        format!("{LEGACY_ATTACHMENT_MESSAGE_PREFIX}{migrated_type}] {label}"),
    ))
}

fn sidecar_legacy_attachment_label(attachment: &poem_protocol::LegacyAttachment) -> String {
    match attachment {
        poem_protocol::LegacyAttachment::File {
            display_path,
            filename,
            ..
        }
        | poem_protocol::LegacyAttachment::AlreadyReadFile {
            display_path,
            filename,
            ..
        }
        | poem_protocol::LegacyAttachment::CompactFileReference {
            display_path,
            filename,
        }
        | poem_protocol::LegacyAttachment::PdfReference {
            display_path,
            filename,
            ..
        } => {
            if display_path.trim().is_empty() {
                filename.clone()
            } else {
                display_path.clone()
            }
        }
        poem_protocol::LegacyAttachment::NewFile { filename }
        | poem_protocol::LegacyAttachment::OpenedFileInIde { filename }
        | poem_protocol::LegacyAttachment::EditedTextFile { filename, .. }
        | poem_protocol::LegacyAttachment::EditedImageFile { filename, .. } => filename.clone(),
        poem_protocol::LegacyAttachment::NewDirectory { path } => path.clone(),
        poem_protocol::LegacyAttachment::Directory {
            display_path, path, ..
        } => {
            if display_path.trim().is_empty() {
                path.clone()
            } else {
                display_path.clone()
            }
        }
        poem_protocol::LegacyAttachment::SelectedLinesInIde {
            display_path,
            filename,
            ..
        } => {
            if display_path.trim().is_empty() {
                filename.clone()
            } else {
                display_path.clone()
            }
        }
    }
}

fn legacy_attachment_migrated_type(attachment_type: &str) -> &str {
    match attachment_type {
        "new_file" => "file",
        "new_directory" => "directory",
        other => other,
    }
}

fn legacy_attachment_label(
    attachment: &serde_json::Map<String, serde_json::Value>,
    attachment_type: &str,
    cwd: Option<&Path>,
) -> String {
    if matches!(attachment_type, "new_file" | "new_directory")
        && let Some(source_path) = legacy_attachment_source_path(attachment)
    {
        return legacy_attachment_relative_display_path(cwd, source_path);
    }
    if let Some(display_path) = attachment
        .get("displayPath")
        .and_then(|value| value.as_str())
    {
        return display_path.to_string();
    }
    if let Some(source_path) = legacy_attachment_source_path(attachment) {
        return legacy_attachment_relative_display_path(cwd, source_path);
    }
    if attachment_type == "invoked_skills"
        && let Some(label) = legacy_invoked_skills_label(attachment)
    {
        return label;
    }
    if let Some(skills) = attachment.get("skills").and_then(|value| value.as_array()) {
        return format!("skills={}", skills.len());
    }
    serde_json::to_string(attachment).unwrap_or_else(|_| "{}".to_string())
}

fn legacy_invoked_skills_label(
    attachment: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    let skills = attachment.get("skills")?.as_array()?;
    let labels: Vec<String> = skills
        .iter()
        .filter_map(|skill| {
            let skill = skill.as_object()?;
            let name = skill.get("name").and_then(|value| value.as_str())?;
            let path = skill.get("path").and_then(|value| value.as_str())?;
            skill.get("content").and_then(|value| value.as_str())?;
            Some(format!("{name}@{path}"))
        })
        .collect();
    if labels.is_empty() {
        None
    } else {
        Some(labels.join(", "))
    }
}

fn legacy_attachment_source_path(
    attachment: &serde_json::Map<String, serde_json::Value>,
) -> Option<&str> {
    attachment
        .get("filename")
        .or_else(|| attachment.get("path"))
        .or_else(|| attachment.get("skillDir"))
        .and_then(|value| value.as_str())
}

fn legacy_attachment_relative_display_path(cwd: Option<&Path>, source_path: &str) -> String {
    let Some(cwd) = cwd else {
        return source_path.to_string();
    };
    let normalized_cwd = normalize_legacy_path(&cwd.to_string_lossy());
    let normalized_source = normalize_legacy_path(source_path);
    if let Some(relative) = strip_normalized_path_prefix(&normalized_cwd, &normalized_source) {
        return relative;
    }
    source_path.to_string()
}

fn normalize_legacy_path(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

fn strip_normalized_path_prefix(base: &str, path: &str) -> Option<String> {
    if path == base {
        return Some(".".to_string());
    }
    let suffix = path.strip_prefix(base)?;
    suffix
        .strip_prefix('/')
        .filter(|relative| !relative.is_empty())
        .map(ToString::to_string)
}

fn decode_legacy_message(type_text: &str, message: &serde_json::Value) -> Option<TranscriptEntry> {
    let role = message.get("role").and_then(|value| value.as_str())?;
    let content = message.get("content")?;
    if let Some(binding) = message
        .get("skill_context")
        .or_else(|| message.get("skillContext"))
    {
        let blocks = legacy_structured_content_blocks(content).or_else(|| {
            legacy_content_text(content).map(|text| vec![ContentBlock::Text { text }])
        })?;
        let restored = Message::new(parse_legacy_message_role(role)?, blocks).with_meta(
            type_text == "system"
                || message
                    .get("isMeta")
                    .or_else(|| message.get("is_meta"))
                    .and_then(serde_json::Value::as_bool)
                    == Some(true),
        );
        let mut value = serde_json::to_value(restored).ok()?;
        // Preserve even malformed provenance so strict restored_messages rejects
        // it instead of returning the instructions with their authority stripped.
        value["skill_context"] = binding.clone();
        return Some(TranscriptEntry {
            kind: "message_json".into(),
            text: serde_json::to_string(&value).ok()?,
        });
    }
    if let Some(blocks) = legacy_structured_content_blocks(content)
        && blocks
            .iter()
            .any(|block| !matches!(block, ContentBlock::Text { .. }))
    {
        let role = parse_legacy_message_role(role)?;
        let restored = Message::new(role, blocks).with_meta(
            type_text == "system"
                || message.get("isMeta").and_then(|value| value.as_bool()) == Some(true),
        );
        return Some(TranscriptEntry {
            kind: "message_json".to_string(),
            text: serde_json::to_string(&restored).ok()?,
        });
    }
    let text = legacy_content_text(content)?;
    Some(TranscriptEntry {
        kind: if type_text == "system"
            || message.get("isMeta").and_then(|value| value.as_bool()) == Some(true)
        {
            "message_meta".to_string()
        } else {
            "message".to_string()
        },
        text: format!("{role}:{text}"),
    })
}

fn parse_legacy_message_role(role: &str) -> Option<MessageRole> {
    match role {
        "user" => Some(MessageRole::User),
        "assistant" => Some(MessageRole::Assistant),
        "system" => Some(MessageRole::System),
        _ => None,
    }
}

fn legacy_structured_content_blocks(content: &serde_json::Value) -> Option<Vec<ContentBlock>> {
    let items = content.as_array()?;
    let mut blocks = Vec::with_capacity(items.len());
    for item in items {
        let block = legacy_structured_content_block(item)?;
        blocks.push(block);
    }
    Some(blocks)
}

fn legacy_structured_content_block(item: &serde_json::Value) -> Option<ContentBlock> {
    match item.get("type").and_then(|value| value.as_str()) {
        Some("text") => Some(ContentBlock::Text {
            text: item
                .get("text")
                .and_then(|value| value.as_str())?
                .to_string(),
        }),
        Some("tool_use") => Some(ContentBlock::ToolUse {
            id: ToolUseId::new(item.get("id").and_then(|value| value.as_str())?).ok()?,
            name: item
                .get("name")
                .and_then(|value| value.as_str())?
                .to_string(),
            input_json: serde_json::to_string(
                item.get("input").unwrap_or(&serde_json::Value::Null),
            )
            .ok()?,
        }),
        Some("tool_result") => legacy_tool_result_block(item),
        Some("image") => legacy_media_content_block(item, true),
        Some("document") => legacy_media_content_block(item, false),
        Some("audio") => serde_json::from_value(item.clone()).ok(),
        Some("thinking") => item
            .get("thinking")
            .or_else(|| item.get("text"))
            .and_then(|value| value.as_str())
            .map(|thinking| ContentBlock::Thinking {
                thinking: thinking.to_string(),
                state: None,
            }),
        _ => None,
    }
}

fn legacy_media_content_block(item: &serde_json::Value, image: bool) -> Option<ContentBlock> {
    let (media_type, data) = legacy_media_source_fields(item)?;
    if image {
        let detail = item
            .get("detail")
            .filter(|value| !value.is_null())
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .ok()?;
        Some(ContentBlock::Image {
            media_type,
            data,
            detail,
        })
    } else {
        Some(ContentBlock::Document { media_type, data })
    }
}

fn legacy_media_source_fields(item: &serde_json::Value) -> Option<(String, String)> {
    let source = item.get("source").unwrap_or(item);
    let media_type = source
        .get("media_type")
        .or_else(|| source.get("mediaType"))
        .and_then(|value| value.as_str())?
        .to_string();
    let data = source
        .get("data")
        .and_then(|value| value.as_str())?
        .to_string();
    Some((media_type, data))
}

fn legacy_tool_result_block(item: &serde_json::Value) -> Option<ContentBlock> {
    let tool_use_id =
        ToolUseId::new(item.get("tool_use_id").and_then(|value| value.as_str())?).ok()?;
    let is_error = item
        .get("is_error")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let content = item.get("content")?;
    if let Some(text) = content.as_str() {
        return Some(ContentBlock::ToolResult {
            tool_use_id,
            content: text.to_string(),
            is_error,
        });
    }
    let blocks = legacy_tool_result_content_blocks(content.as_array()?)?;
    Some(ContentBlock::ToolResultBlocks {
        tool_use_id,
        content: blocks,
        is_error,
    })
}

fn legacy_tool_result_content_blocks(
    items: &[serde_json::Value],
) -> Option<Vec<poem_protocol::ToolResultContentBlock>> {
    let mut blocks = Vec::with_capacity(items.len());
    for item in items {
        let block = match item.get("type").and_then(|value| value.as_str()) {
            Some("text") => poem_protocol::ToolResultContentBlock::Text {
                text: item
                    .get("text")
                    .and_then(|value| value.as_str())?
                    .to_string(),
            },
            Some("tool_reference") => poem_protocol::ToolResultContentBlock::ToolReference {
                tool_name: item
                    .get("tool_name")
                    .or_else(|| item.get("toolName"))
                    .and_then(|value| value.as_str())?
                    .to_string(),
            },
            Some("image") => poem_protocol::ToolResultContentBlock::Image {
                media_type: item
                    .get("media_type")
                    .or_else(|| item.get("mediaType"))
                    .and_then(|value| value.as_str())?
                    .to_string(),
                data: item
                    .get("data")
                    .and_then(|value| value.as_str())?
                    .to_string(),
            },
            _ => return None,
        };
        blocks.push(block);
    }
    Some(blocks)
}

fn legacy_content_text(content: &serde_json::Value) -> Option<String> {
    match content {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                if let Some(text) = item.get("text").and_then(|value| value.as_str()) {
                    parts.push(text.to_string());
                    continue;
                }
                if let Some(tool_type) = item.get("type").and_then(|value| value.as_str()) {
                    parts.push(format!("[{tool_type}]"));
                }
            }
            Some(parts.join(""))
        }
        _ => None,
    }
}

/// 返回 transcript 中协议消息条目的类型。
fn transcript_message_kind(message: &Message) -> &'static str {
    if message.is_meta {
        "message_meta"
    } else {
        "message"
    }
}

/// 判断 transcript 条目是否是可恢复的协议消息。
fn is_transcript_message_kind(kind: &str) -> bool {
    matches!(kind, "message" | "message_meta")
}

/// 解析消息角色。
///
/// `role` 是 transcript 中的 role 文本；返回值是协议角色。
fn parse_message_role(role: &str) -> Result<MessageRole, crate::SessionError> {
    match role {
        "user" => Ok(MessageRole::User),
        "assistant" => Ok(MessageRole::Assistant),
        "system" => Ok(MessageRole::System),
        other => Err(crate::SessionError::InvalidInput {
            reason: t_with_params("session.unknownMessageRole", &[("role", other)]),
        }),
    }
}

/// 解析工具结果消息。
///
/// `text` 可以是当前版本写入的 JSON 对象，也可以是旧版本的
/// `tool_use_id:is_error:content` 文本；返回值是可注入模型上下文的用户工具结果消息。
fn parse_tool_result_message(text: &str) -> Result<Message, crate::SessionError> {
    let (tool_use_id_text, is_error_text, content) = if let Ok(record) =
        serde_json::from_str::<serde_json::Value>(text)
    {
        let object = record
            .as_object()
            .ok_or_else(|| crate::SessionError::InvalidInput {
                reason: t_with_params("session.toolFinishedEntryFormatInvalid", &[("text", text)]),
            })?;
        let tool_use_id = object
            .get("tool_use_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| crate::SessionError::InvalidInput {
                reason: t_with_params("session.toolFinishedEntryFormatInvalid", &[("text", text)]),
            })?;
        let is_error = object
            .get("is_error")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| crate::SessionError::InvalidInput {
                reason: t_with_params("session.toolFinishedEntryFormatInvalid", &[("text", text)]),
            })?;
        let content = object
            .get("content")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| crate::SessionError::InvalidInput {
                reason: t_with_params("session.toolFinishedEntryFormatInvalid", &[("text", text)]),
            })?;
        (
            tool_use_id.to_string(),
            is_error.to_string(),
            content.to_string(),
        )
    } else {
        let parts = text.splitn(3, ':').collect::<Vec<_>>();
        if parts.len() != 3 {
            return Err(crate::SessionError::InvalidInput {
                reason: t_with_params("session.toolFinishedEntryFormatInvalid", &[("text", text)]),
            });
        }
        (
            parts[0].to_string(),
            parts[1].to_string(),
            parts[2].to_string(),
        )
    };
    let tool_use_id =
        ToolUseId::new(&tool_use_id_text).map_err(|error| crate::SessionError::InvalidInput {
            reason: t_with_params(
                "session.toolFinishedToolIdInvalid",
                &[("error", &error.to_string())],
            ),
        })?;
    let is_error =
        is_error_text
            .parse::<bool>()
            .map_err(|error| crate::SessionError::InvalidInput {
                reason: t_with_params(
                    "session.toolFinishedErrorFlagInvalid",
                    &[("error", &error.to_string())],
                ),
            })?;
    Ok(Message::new(
        MessageRole::User,
        vec![ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        }],
    ))
}

/// 解码调试格式字符串。
///
/// `value` 是 `format!("{:?}", text)` 产生的字符串；返回值是还原后的文本。
/// 该函数只处理常见转义，保证 transcript 往返测试稳定。
fn decode_debug_string(value: &str) -> Option<String> {
    let inner = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut output = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                'n' => output.push('\n'),
                'r' => output.push('\r'),
                't' => output.push('\t'),
                '0' => output.push('\0'),
                'u' if chars.peek() == Some(&'{') => {
                    chars.next();
                    let mut digits = String::new();
                    loop {
                        let digit = chars.next()?;
                        if digit == '}' {
                            break;
                        }
                        if !digit.is_ascii_hexdigit() || digits.len() >= 6 {
                            return None;
                        }
                        digits.push(digit);
                    }
                    let codepoint = u32::from_str_radix(&digits, 16).ok()?;
                    output.push(char::from_u32(codepoint)?);
                }
                '"' => output.push('"'),
                '\\' => output.push('\\'),
                other => {
                    output.push('\\');
                    output.push(other);
                }
            }
        } else {
            output.push(ch);
        }
    }
    Some(output)
}

/// 提取消息文本。
///
/// `message` 是协议消息；返回值会拼接文本块并用工具块占位描述非文本内容。
fn message_text(message: &Message) -> String {
    message
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.clone(),
            ContentBlock::ToolUse { name, .. } => format!("[tool_use:{name}]"),
            ContentBlock::ToolResult { content, .. } => format!("[tool_result:{content}]"),
            ContentBlock::ToolResultBlocks { content, .. } => {
                let summary = content
                    .iter()
                    .map(|block| match block {
                        poem_protocol::ToolResultContentBlock::Text { text } => {
                            format!("text:{}", text.len())
                        }
                        poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                            format!("tool_reference:{tool_name}")
                        }
                        poem_protocol::ToolResultContentBlock::Image { media_type, .. } => {
                            format!("image:{media_type}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                format!("[tool_result_blocks:{summary}]")
            }
            ContentBlock::Image { media_type, .. } => format!("[image:{media_type}]"),
            ContentBlock::Thinking { thinking, .. } => format!("[thinking:{}]", thinking.len()),
            ContentBlock::Audio { media_type, .. } => format!("[audio:{media_type}]"),
            ContentBlock::Document { media_type, .. } => format!("[document:{media_type}]"),
        })
        .collect::<Vec<_>>()
        .join("")
}

#[cfg(test)]
mod tests {
    #[test]
    fn audio_attachment_survives_canonical_and_legacy_history() {
        let message = poem_protocol::Message::new(
            poem_protocol::MessageRole::User,
            vec![poem_protocol::ContentBlock::Audio {
                media_type: "audio/wav".into(),
                data: "aGVsbG8=".into(),
            }],
        );
        let transcript = super::Transcript::from_messages(&[message.clone()]).unwrap();
        assert_eq!(
            super::Transcript::decode_text(&transcript.encode_text())
                .unwrap()
                .restored_messages()
                .unwrap(),
            vec![message]
        );
        let legacy = serde_json::json!({"type":"audio","source":{"type":"base64","media_type":"audio/wav","data":"aGVsbG8="}});
        assert!(matches!(
            super::legacy_structured_content_block(&legacy),
            Some(poem_protocol::ContentBlock::Audio { .. })
        ));
    }
    use super::{CanonicalMessageRecord, Transcript, TranscriptEntry};
    use poem_protocol::{
        ContentBlock, Message, MessageRole, QueryEvent, SandboxPermissionRequest,
        SandboxPermissionResponse, SessionId, ToolUseId,
    };

    /// 校验 transcript 文本可以往返。
    #[test]
    fn transcript_text_roundtrips() {
        let transcript = Transcript {
            entries: vec![
                TranscriptEntry {
                    kind: "message".to_string(),
                    text: "assistant:你好".to_string(),
                },
                TranscriptEntry {
                    kind: "marker".to_string(),
                    text: "done".to_string(),
                },
            ],
        };
        let decoded = Transcript::decode_text(&transcript.encode_text()).unwrap();
        assert_eq!(decoded, transcript);
        assert_eq!(
            decoded.recovery_summary(),
            "messages=1;tools=0;permissions=0;usage=0;resumed=0;markers=1"
        );
    }

    #[test]
    fn canonical_messages_roundtrip_tool_use_and_tool_result_without_loss() {
        let tool_use_id = ToolUseId::new("canonical-tool").unwrap();
        let messages = vec![
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: tool_use_id.clone(),
                    name: "Read".to_string(),
                    input_json: r#"{"file_path":"src/main.rs"}"#.to_string(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id,
                    content: "file contents".to_string(),
                    is_error: false,
                }],
            ),
        ];

        let transcript = Transcript::from_messages(&messages).unwrap();
        let decoded = Transcript::decode_text(&transcript.encode_text()).unwrap();

        assert_eq!(decoded.restored_messages().unwrap(), messages);
    }

    #[test]
    fn canonical_message_record_restores_protocol_message_and_metadata() {
        let message = Message::text(MessageRole::Assistant, "complete");
        let metadata = serde_json::json!({
            "id": "assistant-1",
            "status": "complete"
        });
        let entry = TranscriptEntry::canonical_message(message.clone(), metadata.clone()).unwrap();
        let transcript = Transcript {
            entries: vec![entry.clone()],
        };
        let record = entry.canonical_message_record().unwrap().unwrap();

        assert_eq!(
            record,
            CanonicalMessageRecord {
                message: message.clone(),
                metadata
            }
        );
        assert_eq!(transcript.restored_messages().unwrap(), vec![message]);
    }

    /// 校验查询事件可以编码为 transcript 并保留工具链信息。
    #[test]
    fn query_events_convert_to_transcript() {
        let session_id = SessionId::new("session-events").unwrap();
        let tool_id = ToolUseId::new("tool-events").unwrap();
        let events = vec![
            QueryEvent::Started {
                session_id: session_id.clone(),
            },
            QueryEvent::Message {
                message: Message::new(
                    MessageRole::Assistant,
                    vec![ContentBlock::ToolUse {
                        id: tool_id.clone(),
                        name: "Echo".to_string(),
                        input_json: "{}".to_string(),
                    }],
                ),
            },
            QueryEvent::ToolFinished {
                result: poem_protocol::ToolResult::new(tool_id, "ok", false),
            },
            QueryEvent::SandboxPermissionRequested {
                request: SandboxPermissionRequest::new("sandbox-events", "example.com")
                    .with_worker_name("worker-a"),
            },
            QueryEvent::SandboxPermissionResolved {
                response: SandboxPermissionResponse::new("sandbox-events", "example.com", true)
                    .with_persist_to_settings(true),
            },
            QueryEvent::Usage {
                input_tokens: 3,
                output_tokens: 5,
            },
            QueryEvent::Finished { session_id },
        ];
        let transcript = Transcript::from_query_events(&events);
        assert_eq!(transcript.entries.len(), 7);
        let restored = Transcript::decode_text(&transcript.encode_text())
            .unwrap()
            .restored_messages()
            .unwrap();
        assert!(
            matches!(&restored[0].content[0], ContentBlock::ToolUse { id, name, input_json } if id.as_str() == "tool-events" && name == "Echo" && input_json == "{}")
        );
        let encoded = transcript.encode_text();
        assert!(encoded.contains("tool_finished"));
        assert!(encoded.contains("sandbox_permission_requested"));
        assert!(
            transcript.entries[3]
                .text
                .contains(r#""request_id":"sandbox-events""#)
        );
        assert!(
            transcript.entries[3]
                .text
                .contains(r#""host":"example.com""#)
        );
        assert!(
            transcript.entries[3]
                .text
                .contains(r#""worker_name":"worker-a""#)
        );
        assert!(encoded.contains("sandbox_permission_resolved"));
        assert!(transcript.entries[4].text.contains(r#""allow":true"#));
        assert!(
            transcript.entries[4]
                .text
                .contains(r#""persist_to_settings":true"#)
        );
        assert!(encoded.contains("input=3;output=5"));
        assert_eq!(
            transcript.recovery_summary(),
            "messages=1;tools=1;permissions=2;usage=1;resumed=0;markers=0"
        );
    }

    #[test]
    fn trace_context_is_persisted_in_query_transcript() {
        let transcript = Transcript::from_query_events(&[QueryEvent::TraceStarted {
            trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_string(),
            span_id: "00f067aa0ba902b7".to_string(),
            traceparent: "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_string(),
            tracestate: "vendor=value".to_string(),
        }]);

        assert_eq!(transcript.entries.len(), 1);
        assert_eq!(transcript.entries[0].kind, "trace_started");
        assert!(
            transcript.entries[0]
                .text
                .contains(r#""trace_id":"4bf92f3577b34da6a3ce929d0e0e4736""#)
        );
        assert!(
            transcript.entries[0]
                .text
                .contains(r#""tracestate":"vendor=value""#)
        );
    }

    /// 校验 meta 消息以独立 kind 持久化，避免恢复后污染可见 transcript。
    #[test]
    fn meta_messages_convert_to_message_meta_entries() {
        let session_id = SessionId::new("session-meta-events").unwrap();
        let events = vec![
            QueryEvent::Started {
                session_id: session_id.clone(),
            },
            QueryEvent::Message {
                message: Message::text(MessageRole::User, "visible prompt"),
            },
            QueryEvent::Message {
                message: Message::new(
                    MessageRole::User,
                    vec![ContentBlock::Text {
                        text: "[Image: source: shot.png]".to_string(),
                    }],
                )
                .with_meta(true),
            },
            QueryEvent::Finished { session_id },
        ];

        let transcript = Transcript::from_query_events(&events);

        assert_eq!(transcript.entries[1].kind, "message_record");
        assert_eq!(transcript.entries[2].kind, "message_record");
        let restored = transcript.restored_messages().unwrap();
        assert!(!restored[0].is_meta);
        assert!(restored[1].is_meta);
        assert_eq!(
            transcript.recovery_summary(),
            "messages=2;tools=0;permissions=0;usage=0;resumed=0;markers=0"
        );
    }
    #[test]
    fn skill_context_query_events_and_history_survive_disk_roundtrip() {
        let mut message =
            Message::text(MessageRole::User, "expanded Skill instructions").with_meta(true);
        message
            .skill_context
            .push(poem_protocol::SkillContextBinding {
                schema_version: 1,
                name: "review".into(),
                catalog_revision: "a".repeat(64),
                expanded_content_revision: Some("b".repeat(64)),
            });
        let events = vec![QueryEvent::Message {
            message: message.clone(),
        }];
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("transcript.jsonl");
        std::fs::write(&path, Transcript::from_query_events(&events).encode_jsonl()).unwrap();
        let restored = Transcript::decode_jsonl(&std::fs::read_to_string(&path).unwrap())
            .unwrap()
            .restored_messages()
            .unwrap();
        assert_eq!(restored, vec![message.clone()]);
        let mut history =
            crate::SessionHistory::new(SessionId::new("skill-source-history").unwrap());
        history.push(crate::HistoryEvent::Message(message.clone()));
        let transcript = Transcript::from_history(&history);
        assert_eq!(
            Transcript::decode_text(&transcript.encode_text())
                .unwrap()
                .restored_messages()
                .unwrap(),
            vec![message]
        );
    }
    #[test]
    fn legacy_skill_context_keeps_invalid_bindings_for_strict_recovery() {
        let source = serde_json::json!({"type":"user","message":{"role":"user","content":"instructions","isMeta":true,"skill_context":[{"schema_version":"invalid"}]}}).to_string();
        let transcript = Transcript::decode_jsonl(&source).unwrap();
        assert_eq!(transcript.entries[0].kind, "message_json");
        assert!(transcript.restored_messages().is_err());
    }

    #[test]
    fn compact_checkpoint_restores_model_context_without_rewriting_audit_history() {
        let old = Message::text(MessageRole::User, "old instructions");
        let mut summary = Message::text(MessageRole::System, "compressed context").with_meta(true);
        summary
            .skill_context
            .push(poem_protocol::SkillContextBinding {
                schema_version: 1,
                name: "review".into(),
                catalog_revision: "a".repeat(64),
                expanded_content_revision: None,
            });
        let tail = Message::text(MessageRole::Assistant, "after compact");
        let transcript = Transcript::from_query_events(&[
            QueryEvent::Message {
                message: old.clone(),
            },
            QueryEvent::ContextCompacted {
                messages: vec![summary.clone()],
                reason: "budget".into(),
            },
            QueryEvent::Message {
                message: tail.clone(),
            },
        ]);
        let restored = Transcript::decode_jsonl(&transcript.encode_jsonl()).unwrap();
        assert_eq!(
            restored.restored_model_messages().unwrap(),
            vec![summary, tail.clone()]
        );
        assert_eq!(
            restored.restored_messages().unwrap(),
            vec![old.clone(), tail.clone()]
        );
        let mut legacy = restored.clone();
        legacy.entries[1].text = r#"{"reason":"legacy","message_count":1}"#.into();
        assert_eq!(legacy.restored_model_messages().unwrap(), vec![old, tail]);
        let mut malformed = restored;
        malformed.entries[1].text = r#"{"message_count":1,"messages":[]}"#.into();
        assert!(malformed.restored_model_messages().is_err());
    }

    /// 校验 JSONL 格式可以往返。
    #[test]
    fn transcript_jsonl_roundtrips() {
        let transcript = Transcript {
            entries: vec![
                TranscriptEntry {
                    kind: "message".to_string(),
                    text: "assistant:你好".to_string(),
                },
                TranscriptEntry {
                    kind: "marker".to_string(),
                    text: "done".to_string(),
                },
            ],
        };
        let jsonl = transcript.encode_jsonl();
        let decoded = Transcript::decode_jsonl(&jsonl).unwrap();
        assert_eq!(decoded, transcript);
    }

    /// 校验 JSONL 格式处理空 transcript。
    #[test]
    fn transcript_jsonl_empty() {
        let transcript = Transcript { entries: vec![] };
        let jsonl = transcript.encode_jsonl();
        assert!(jsonl.is_empty());
        let decoded = Transcript::decode_jsonl(&jsonl).unwrap();
        assert!(decoded.entries.is_empty());
    }

    /// 校验 JSONL 格式跳过空行。
    #[test]
    fn transcript_jsonl_skips_blank_lines() {
        let source = "{\"kind\":\"message\",\"text\":\"hello\"}\n\n{\"kind\":\"marker\",\"text\":\"done\"}\n";
        let decoded = Transcript::decode_jsonl(source).unwrap();
        assert_eq!(decoded.entries.len(), 2);
    }

    /// 校验 JSONL 格式处理大 transcript 性能。
    #[test]
    fn transcript_jsonl_large() {
        let entries: Vec<TranscriptEntry> = (0..1000)
            .map(|i| TranscriptEntry {
                kind: "message".to_string(),
                text: format!("消息 {i}"),
            })
            .collect();
        let transcript = Transcript { entries };
        let jsonl = transcript.encode_jsonl();
        let decoded = Transcript::decode_jsonl(&jsonl).unwrap();
        assert_eq!(decoded.entries.len(), 1000);
        assert_eq!(decoded.entries[999].text, "消息 999");
    }

    /// 校验 JSONL 容错解码跳过损坏行。
    #[test]
    fn decode_jsonl_tolerant_skips_corrupted_lines() {
        let source = "{\"kind\":\"message\",\"text\":\"hello\"}\nCORRUPTED\n{\"kind\":\"marker\",\"text\":\"done\"}\n";
        let (decoded, skipped) = Transcript::decode_jsonl_tolerant(source);
        assert_eq!(decoded.entries.len(), 2);
        assert_eq!(skipped, 1);
        assert_eq!(decoded.entries[0].kind, "message");
        assert_eq!(decoded.entries[1].kind, "marker");
    }

    /// 校验 JSONL 容错解码处理全部损坏。
    #[test]
    fn decode_jsonl_tolerant_all_corrupted() {
        let source = "bad1\nbad2\nbad3\n";
        let (decoded, skipped) = Transcript::decode_jsonl_tolerant(source);
        assert!(decoded.entries.is_empty());
        assert_eq!(skipped, 3);
    }

    /// 校验 repair 移除无效条目。
    #[test]
    fn repair_removes_invalid_entries() {
        let transcript = Transcript {
            entries: vec![
                TranscriptEntry {
                    kind: "message".to_string(),
                    text: "hello".to_string(),
                },
                TranscriptEntry {
                    kind: String::new(),
                    text: "invalid".to_string(),
                },
                TranscriptEntry {
                    kind: "marker".to_string(),
                    text: String::new(),
                },
                TranscriptEntry {
                    kind: "usage".to_string(),
                    text: "input=1;output=2".to_string(),
                },
            ],
        };
        let repaired = transcript.repair();
        assert_eq!(repaired.entries.len(), 2);
        assert_eq!(repaired.entries[0].kind, "message");
        assert_eq!(repaired.entries[1].kind, "usage");
    }

    /// 校验 repair 保留全部有效条目。
    #[test]
    fn repair_keeps_valid_entries() {
        let transcript = Transcript {
            entries: vec![
                TranscriptEntry {
                    kind: "message".to_string(),
                    text: "hello".to_string(),
                },
                TranscriptEntry {
                    kind: "marker".to_string(),
                    text: "done".to_string(),
                },
            ],
        };
        let repaired = transcript.repair();
        assert_eq!(repaired, transcript);
    }

    /// 校验 transcript 可以恢复协议消息。
    #[test]
    fn transcript_restores_messages() {
        let tool_id = ToolUseId::new("tool-restored").unwrap();
        let transcript = Transcript {
            entries: vec![
                TranscriptEntry {
                    kind: "message".to_string(),
                    text: "user:你好".to_string(),
                },
                TranscriptEntry {
                    kind: "usage".to_string(),
                    text: "input=1;output=2".to_string(),
                },
                TranscriptEntry {
                    kind: "message".to_string(),
                    text: "assistant:收到".to_string(),
                },
                TranscriptEntry {
                    kind: "tool_finished".to_string(),
                    text: format!("{}:false:工具结果:含冒号", tool_id.as_str()),
                },
            ],
        };
        let messages = transcript.restored_messages().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].role, MessageRole::User);
        assert_eq!(messages[1].role, MessageRole::Assistant);
        assert!(matches!(
            &messages[2].content[0],
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error
            } if tool_use_id == &tool_id && content == "工具结果:含冒号" && !is_error
        ));
    }

    /// 校验新旧 message kind 恢复时分别保留普通/meta 标记。
    #[test]
    fn transcript_restores_meta_messages() {
        let transcript = Transcript {
            entries: vec![
                TranscriptEntry {
                    kind: "message".to_string(),
                    text: "user:visible prompt".to_string(),
                },
                TranscriptEntry {
                    kind: "message_meta".to_string(),
                    text: "user:[Image: source: shot.png]".to_string(),
                },
            ],
        };

        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, MessageRole::User);
        assert!(!messages[0].is_meta);
        assert_eq!(messages[1].role, MessageRole::User);
        assert!(messages[1].is_meta);
        assert_eq!(
            messages[1].content,
            vec![ContentBlock::Text {
                text: "[Image: source: shot.png]".to_string()
            }]
        );
    }

    #[test]
    fn transcript_decodes_legacy_ts_jsonl_message_and_metadata_entries() {
        let source = r#"
{"type":"user","sessionId":"legacy-session","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}
{"type":"assistant","sessionId":"legacy-session","message":{"role":"assistant","content":"hi"}}
{"type":"summary","sessionId":"legacy-session","summary":"old metadata"}
"#;

        let transcript = Transcript::decode_jsonl(source).unwrap();

        assert_eq!(transcript.entries.len(), 3);
        assert_eq!(transcript.entries[0].kind, "message");
        assert_eq!(transcript.entries[0].text, "user:hello");
        assert_eq!(transcript.entries[1].kind, "message");
        assert_eq!(transcript.entries[1].text, "assistant:hi");
        assert_eq!(transcript.entries[2].kind, "legacy_summary");
        assert!(transcript.entries[2].text.contains("legacy-session"));
        let restored = transcript.restored_messages().unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[0].role, MessageRole::User);
        assert_eq!(restored[1].role, MessageRole::Assistant);
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_chooses_newest_non_sidechain_leaf() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"assistant","uuid":"old-leaf","parentUuid":"root","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"old answer"}}
{"type":"assistant","uuid":"new-leaf","parentUuid":"root","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"assistant","content":"new answer"}}
{"type":"assistant","uuid":"side-leaf","parentUuid":"root","isSidechain":true,"timestamp":"2026-06-05T00:03:00.000Z","message":{"role":"assistant","content":"hidden sidechain"}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();

        assert_eq!(transcript.entries.len(), 2);
        assert_eq!(transcript.entries[0].text, "user:root prompt");
        assert_eq!(transcript.entries[1].text, "assistant:new answer");
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_stops_on_parent_cycle_like_ts() {
        let source = r#"
{"type":"user","uuid":"a","parentUuid":"b","timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"a"}}
{"type":"assistant","uuid":"b","parentUuid":"a","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"b"}}
{"type":"user","uuid":"tip","parentUuid":"b","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":"tip"}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();

        assert_eq!(transcript.entries.len(), 3);
        assert_eq!(transcript.entries[0].text, "user:a");
        assert_eq!(transcript.entries[1].text, "assistant:b");
        assert_eq!(transcript.entries[2].text, "user:tip");
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_bridges_legacy_progress_parent_links() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"progress","uuid":"p1","parentUuid":"root"}
{"type":"progress","uuid":"p2","parentUuid":"p1"}
{"type":"assistant","uuid":"answer","parentUuid":"p2","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();

        assert_eq!(transcript.entries.len(), 2);
        assert_eq!(transcript.entries[0].text, "user:root prompt");
        assert_eq!(transcript.entries[1].text, "assistant:done");
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_skips_malformed_lines_like_ts_parse_jsonl() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
bad-uuid-fragment"}
{"type":"assistant","uuid":"answer","parentUuid":"root","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"done"}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();

        assert_eq!(transcript.entries.len(), 2);
        assert_eq!(transcript.entries[0].text, "user:root prompt");
        assert_eq!(transcript.entries[1].text, "assistant:done");
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_keeps_attachment_leaf_like_ts() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"assistant","uuid":"old-leaf","parentUuid":"root","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":"old branch"}}
{"type":"attachment","uuid":"attachment-leaf","parentUuid":"root","timestamp":"2026-06-05T00:02:00.000Z","attachment":{"type":"new_file","filename":"D:/repo/src/lib.rs"}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();
        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text_content(), "root prompt");
        assert_eq!(
            messages[1].text_content(),
            "[legacy_attachment:file] D:/repo/src/lib.rs"
        );
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_uses_existing_attachment_display_path_like_ts() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"attachment","uuid":"attachment-leaf","parentUuid":"root","timestamp":"2026-06-05T00:02:00.000Z","attachment":{"type":"file","filename":"D:/repo/src/lib.rs","displayPath":"src/lib.rs"}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();
        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[1].text_content(),
            "[legacy_attachment:file] src/lib.rs"
        );
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_preserves_invoked_skill_names_like_ts() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"attachment","uuid":"skills-leaf","parentUuid":"root","timestamp":"2026-06-05T00:02:00.000Z","attachment":{"type":"invoked_skills","skills":[{"name":"planner","path":"D:/repo/.poem/skills/planner","content":"Use planning notes"},{"name":"missing-content","path":"D:/repo/.poem/skills/bad"},{"name":"reviewer","path":"D:/repo/.poem/skills/reviewer","content":"Review code"}]}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();
        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[1].text_content(),
            "[legacy_attachment:invoked_skills] planner@D:/repo/.poem/skills/planner, reviewer@D:/repo/.poem/skills/reviewer"
        );
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_restores_structured_tool_blocks_like_ts() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"assistant","uuid":"brief-tool","parentUuid":"root","timestamp":"2026-06-05T00:01:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_brief","name":"Brief","input":{"prompt":"Summarize"}},{"type":"text","text":"after tool"}]}}
{"type":"user","uuid":"brief-result","parentUuid":"brief-tool","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_brief","content":"sent","is_error":false}]}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();
        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 3);
        assert!(matches!(
            &messages[1].content[0],
            ContentBlock::ToolUse {
                id,
                name,
                input_json
            } if id.as_str() == "toolu_brief"
                && name == "Brief"
                && input_json == r#"{"prompt":"Summarize"}"#
        ));
        assert_eq!(
            messages[1].content[1],
            ContentBlock::Text {
                text: "after tool".to_string()
            }
        );
        assert!(matches!(
            &messages[2].content[0],
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error
            } if tool_use_id.as_str() == "toolu_brief" && content == "sent" && !is_error
        ));
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_recovers_parallel_tool_result_siblings_like_ts() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"assistant","uuid":"asst-a","parentUuid":"root","timestamp":"2026-06-05T00:01:00.000Z","message":{"id":"msg_parallel","role":"assistant","content":[{"type":"tool_use","id":"toolu_a","name":"Read","input":{"file":"a.txt"}}]}}
{"type":"assistant","uuid":"asst-b","parentUuid":"asst-a","timestamp":"2026-06-05T00:01:01.000Z","message":{"id":"msg_parallel","role":"assistant","content":[{"type":"tool_use","id":"toolu_b","name":"Read","input":{"file":"b.txt"}}]}}
{"type":"user","uuid":"result-a","parentUuid":"asst-a","timestamp":"2026-06-05T00:02:00.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_a","content":"A","is_error":false}]}}
{"type":"user","uuid":"result-b","parentUuid":"asst-b","timestamp":"2026-06-05T00:02:01.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_b","content":"B","is_error":false}]}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();
        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 5);
        assert_eq!(messages[0].text_content(), "root prompt");
        assert!(matches!(
            &messages[1].content[0],
            ContentBlock::ToolUse { id, name, .. }
                if id.as_str() == "toolu_a" && name == "Read"
        ));
        assert!(matches!(
            &messages[2].content[0],
            ContentBlock::ToolUse { id, name, .. }
                if id.as_str() == "toolu_b" && name == "Read"
        ));
        assert!(matches!(
            &messages[3].content[0],
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error
            } if tool_use_id.as_str() == "toolu_a" && content == "A" && !is_error
        ));
        assert!(matches!(
            &messages[4].content[0],
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error
            } if tool_use_id.as_str() == "toolu_b" && content == "B" && !is_error
        ));
    }

    #[test]
    fn legacy_ts_jsonl_merges_thinking_sibling_with_same_message_id_like_ts_normalize() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":"root prompt"}}
{"type":"assistant","uuid":"thinking","parentUuid":"root","timestamp":"2026-06-05T00:01:00.000Z","message":{"id":"msg_think","role":"assistant","content":[{"type":"thinking","thinking":"private chain of thought"}]}}
{"type":"assistant","uuid":"answer","parentUuid":"thinking","timestamp":"2026-06-05T00:01:01.000Z","message":{"id":"msg_think","role":"assistant","content":[{"type":"text","text":"final answer"}]}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();
        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text_content(), "root prompt");
        assert_eq!(messages[1].role, MessageRole::Assistant);
        assert_eq!(
            messages[1].content[0],
            ContentBlock::Thinking {
                thinking: "private chain of thought".to_string(),
                state: None
            }
        );
        assert_eq!(
            messages[1].content[1],
            ContentBlock::Text {
                text: "final answer".to_string()
            }
        );
    }

    #[test]
    fn legacy_ts_jsonl_main_chain_restores_image_and_document_blocks_like_ts() {
        let source = r#"
{"type":"user","uuid":"root","parentUuid":null,"timestamp":"2026-06-05T00:00:00.000Z","message":{"role":"user","content":[{"type":"text","text":"inspect these"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}},{"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0x"}},{"type":"image","mediaType":"image/jpeg","data":"/9j/"}]}}
"#;

        let transcript = Transcript::decode_legacy_ts_jsonl_main_chain(source).unwrap();
        let messages = transcript.restored_messages().unwrap();

        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].content[0],
            ContentBlock::Text {
                text: "inspect these".to_string()
            }
        );
        assert_eq!(
            messages[0].content[1],
            ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: "iVBORw0KGgo=".to_string(),
                detail: None,
            }
        );
        assert_eq!(
            messages[0].content[2],
            ContentBlock::Document {
                media_type: "application/pdf".to_string(),
                data: "JVBERi0x".to_string()
            }
        );
        assert_eq!(
            messages[0].content[3],
            ContentBlock::Image {
                media_type: "image/jpeg".to_string(),
                data: "/9j/".to_string(),
                detail: None,
            }
        );
    }
    #[test]
    fn debug_unicode_escapes_preserve_tool_result_json() {
        let message = Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("unicode-result").unwrap(),
                content: "nonbreaking\u{a0}zero-width\u{200b}control\u{1b} literal \\u{a0}".into(),
                is_error: false,
            }],
        );
        let transcript = Transcript::from_messages(&[message.clone()]).unwrap();
        let encoded = transcript.encode_text();
        assert!(encoded.contains("\\u{a0}"));
        assert_eq!(
            Transcript::decode_text(&encoded)
                .unwrap()
                .restored_messages()
                .unwrap(),
            vec![message]
        );
    }

    #[test]
    fn debug_unicode_escapes_reject_invalid_scalar_or_unclosed_escape() {
        assert!(super::decode_debug_string(r#""\u{d800}""#).is_none());
        assert!(super::decode_debug_string(r#""\u{110000}""#).is_none());
        assert!(super::decode_debug_string(r#""\u{abc""#).is_none());
    }
}
