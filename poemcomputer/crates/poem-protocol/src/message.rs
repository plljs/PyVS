//! PoemAI 协议消息类型定义模块。
//!
//! 本模块定义消息、内容块、附件和查询事件等核心协议类型。
//!
//! 文件名称：message.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::ids::{SessionId, ToolUseId};
use crate::permission::{
    PermissionRequest, PermissionResponse, SandboxPermissionRequest, SandboxPermissionResponse,
};
use crate::tool::{ToolResult, ToolUse};
use poem_i18n::t_with_params;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// 消息角色。
///
/// 该枚举对应旧实现中进入模型和 transcript 的主要 role。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    /// 用户消息。
    User,
    /// 助手消息。
    Assistant,
    /// 系统消息。
    System,
}

impl MessageRole {
    /// 返回协议中的 role 字符串。
    ///
    /// # 参数
    /// - `self`: 消息角色枚举值
    ///
    /// # 返回值
    /// 返回对应的role字符串标识符
    ///
    /// # 功能说明
    /// 该函数将消息角色转换为协议中使用的字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System => "system",
        }
    }

    /// 从字符串解析角色。
    ///
    /// # 参数
    /// - `s`: 输入字符串
    ///
    /// # 返回值
    /// 成功返回Some(MessageRole)，失败返回None
    ///
    /// # 功能说明
    /// 该函数从字符串解析消息角色，不区分大小写。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "user" => Some(MessageRole::User),
            "assistant" => Some(MessageRole::Assistant),
            "system" => Some(MessageRole::System),
            _ => None,
        }
    }
}

/// OpenAI image processing detail, retained across protocol conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageDetail {
    Auto,
    Low,
    High,
}

/// 消息内容块。
///
/// 覆盖模型协议的全部内容块类型：文本、工具调用、工具结果、图片和思考。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    /// 普通文本内容。
    Text {
        /// 文本内容，必须按旧实现原样进入协议输出。
        text: String,
    },
    /// 工具调用块。
    ToolUse {
        /// 工具调用 ID，用于和工具结果配对。
        id: ToolUseId,
        /// 工具名称。
        name: String,
        /// 原始 JSON 输入文本。
        input_json: String,
    },
    /// 工具结果块。
    ToolResult {
        /// 对应的工具调用 ID。
        tool_use_id: ToolUseId,
        /// 工具返回文本。
        content: String,
        /// 是否为错误结果。
        is_error: bool,
    },
    /// 工具结果块，内容为结构化 content block 数组。
    ToolResultBlocks {
        /// 对应的工具调用 ID。
        tool_use_id: ToolUseId,
        /// 工具结果内容块。
        content: Vec<ToolResultContentBlock>,
        /// 是否为错误结果。
        is_error: bool,
    },
    /// 图片块。
    Image {
        /// 图片媒体类型（如 image/png, image/jpeg）。
        media_type: String,
        /// Base64 编码的图片数据。
        data: String,
        /// Optional processing detail; absent uses the provider default.
        detail: Option<ImageDetail>,
    },
    /// 思考块（extended thinking）。
    Thinking {
        /// 思考内容文本。
        thinking: String,
        /// Opaque provider-owned state, persisted verbatim and never shown as text.
        state: Option<ProviderReasoningState>,
    },
    /// 原始音频附件，使用独立类型持久化，禁止当作文本或 PDF 发送。
    Audio { media_type: String, data: String },
    /// 文档块（PDF 等）。
    Document {
        /// 文档媒体类型。
        media_type: String,
        /// Base64 编码的文档数据。
        data: String,
    },
}

/// Provider-specific reasoning is replayable only within its original transport scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderReasoningState {
    pub format: String,
    pub scope: String,
    pub value: serde_json::Value,
}

impl ContentBlock {
    /// 返回内容块类型名称。
    pub fn type_name(&self) -> &'static str {
        match self {
            ContentBlock::Text { .. } => "text",
            ContentBlock::ToolUse { .. } => "tool_use",
            ContentBlock::ToolResult { .. } | ContentBlock::ToolResultBlocks { .. } => {
                "tool_result"
            }
            ContentBlock::Image { .. } => "image",
            ContentBlock::Thinking { .. } => "thinking",
            ContentBlock::Audio { .. } => "audio",
            ContentBlock::Document { .. } => "document",
        }
    }

    /// 判断是否为工具调用块。
    pub fn is_tool_use(&self) -> bool {
        matches!(self, ContentBlock::ToolUse { .. })
    }

    /// 判断是否为工具结果块。
    pub fn is_tool_result(&self) -> bool {
        matches!(
            self,
            ContentBlock::ToolResult { .. } | ContentBlock::ToolResultBlocks { .. }
        )
    }

    /// 判断是否为文本块。
    pub fn is_text(&self) -> bool {
        matches!(self, ContentBlock::Text { .. })
    }

    /// 提取文本内容（如果存在）。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            ContentBlock::Text { text } => Some(text),
            _ => None,
        }
    }
}

/// 工具结果内部的结构化内容块。
///
/// TS `tool_result.content` 可以是字符串，也可以是 content block 数组。该枚举承载
/// Rust 当前已迁移且能稳定序列化的结构化块，后续可继续扩展 search_result。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolResultContentBlock {
    /// 文本块，对齐 TS `tool_result.content` 数组里的 text block。
    Text {
        /// 文本内容。
        text: String,
    },
    /// 延迟工具引用块，对齐 TS `ToolSearchTool` 的 `tool_reference`。
    ToolReference {
        /// 被引用的工具名称。
        tool_name: String,
    },
    /// 图片块，对齐 TS `FileReadTool` 的 image content block。
    Image {
        /// 图片媒体类型（如 image/png, image/jpeg）。
        media_type: String,
        /// Base64 编码的图片数据。
        data: String,
    },
}

impl ToolResultContentBlock {
    /// 返回结构化工具结果块类型名称。
    pub fn type_name(&self) -> &'static str {
        match self {
            ToolResultContentBlock::Text { .. } => "text",
            ToolResultContentBlock::ToolReference { .. } => "tool_reference",
            ToolResultContentBlock::Image { .. } => "image",
        }
    }
}

impl Serialize for ContentBlock {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let value = match self {
            ContentBlock::Text { text } => serde_json::json!({
                "type": "text",
                "text": text
            }),
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                let input = serde_json::from_str::<serde_json::Value>(input_json)
                    .unwrap_or_else(|_| serde_json::Value::String(input_json.clone()));
                serde_json::json!({
                    "type": "tool_use",
                    "id": id.as_str(),
                    "name": name,
                    "input": input
                })
            }
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => serde_json::json!({
                "type": "tool_result",
                "tool_use_id": tool_use_id.as_str(),
                "content": content,
                "is_error": is_error
            }),
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error,
            } => serde_json::json!({
                "type": "tool_result",
                "tool_use_id": tool_use_id.as_str(),
                "content": content,
                "is_error": is_error
            }),
            ContentBlock::Image {
                media_type,
                data,
                detail,
            } => {
                let mut value = serde_json::json!({
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": media_type,
                        "data": data
                    }
                });
                if let Some(detail) = detail {
                    value["detail"] =
                        serde_json::to_value(detail).map_err(serde::ser::Error::custom)?;
                }
                value
            }
            ContentBlock::Thinking { thinking, state } => {
                let mut value = serde_json::json!({"type":"thinking", "thinking":thinking});
                if let Some(state) = state {
                    value["provider_state"] =
                        serde_json::to_value(state).map_err(serde::ser::Error::custom)?;
                }
                value
            }
            ContentBlock::Audio { media_type, data } => {
                serde_json::json!({"type":"audio", "source":{"type":"base64", "media_type":media_type, "data":data}})
            }
            ContentBlock::Document { media_type, data } => serde_json::json!({
                "type": "document",
                "source": {
                    "type": "base64",
                    "media_type": media_type,
                    "data": data
                }
            }),
        };
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContentBlock {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let block_type = value.get("type").and_then(|value| value.as_str());
        let Some(block_type) = block_type else {
            return Ok(ContentBlock::Text {
                text: unknown_content_block_text("<missing>", &value),
            });
        };
        match block_type {
            "text" => Ok(ContentBlock::Text {
                text: required_string::<D::Error>(&value, "text")?,
            }),
            "tool_use" => {
                let id = ToolUseId::new(required_string::<D::Error>(&value, "id")?)
                    .map_err(de::Error::custom)?;
                let name = required_string::<D::Error>(&value, "name")?;
                let input = value
                    .get("input")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                Ok(ContentBlock::ToolUse {
                    id,
                    name,
                    input_json: stable_json_string::<D::Error>(&input)?,
                })
            }
            "tool_result" => {
                let tool_use_id =
                    ToolUseId::new(required_string::<D::Error>(&value, "tool_use_id")?)
                        .map_err(de::Error::custom)?;
                let is_error = value
                    .get("is_error")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                let content = value
                    .get("content")
                    .cloned()
                    .unwrap_or_else(|| serde_json::Value::String(String::new()));
                match content {
                    serde_json::Value::String(content) => Ok(ContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    }),
                    serde_json::Value::Array(_) => Ok(ContentBlock::ToolResultBlocks {
                        tool_use_id,
                        content: serde_json::from_value(content).map_err(de::Error::custom)?,
                        is_error,
                    }),
                    other => Ok(ContentBlock::ToolResult {
                        tool_use_id,
                        content: stable_json_string::<D::Error>(&other)?,
                        is_error,
                    }),
                }
            }
            "image" => {
                let (media_type, data) = media_source_fields::<D::Error>(&value)?;
                let detail = value
                    .get("detail")
                    .filter(|value| !value.is_null())
                    .map(|value| serde_json::from_value(value.clone()).map_err(de::Error::custom))
                    .transpose()?;
                Ok(ContentBlock::Image {
                    media_type,
                    data,
                    detail,
                })
            }
            "thinking" => Ok(ContentBlock::Thinking {
                thinking: required_string::<D::Error>(&value, "thinking")?,
                state: value
                    .get("provider_state")
                    .filter(|v| !v.is_null())
                    .map(|v| serde_json::from_value(v.clone()).map_err(de::Error::custom))
                    .transpose()?,
            }),
            "audio" => {
                let (media_type, data) = media_source_fields::<D::Error>(&value)?;
                Ok(ContentBlock::Audio { media_type, data })
            }
            "document" => {
                let (media_type, data) = media_source_fields::<D::Error>(&value)?;
                Ok(ContentBlock::Document { media_type, data })
            }
            other => Ok(ContentBlock::Text {
                text: unknown_content_block_text(other, &value),
            }),
        }
    }
}

impl Serialize for ToolResultContentBlock {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let value = match self {
            ToolResultContentBlock::Text { text } => serde_json::json!({
                "type": "text",
                "text": text
            }),
            ToolResultContentBlock::ToolReference { tool_name } => serde_json::json!({
                "type": "tool_reference",
                "tool_name": tool_name
            }),
            ToolResultContentBlock::Image { media_type, data } => serde_json::json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": media_type,
                    "data": data
                }
            }),
        };
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ToolResultContentBlock {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let block_type = value.get("type").and_then(|value| value.as_str());
        let Some(block_type) = block_type else {
            return Ok(ToolResultContentBlock::Text {
                text: unknown_content_block_text("<missing>", &value),
            });
        };
        match block_type {
            "text" => Ok(ToolResultContentBlock::Text {
                text: required_string::<D::Error>(&value, "text")?,
            }),
            "tool_reference" => Ok(ToolResultContentBlock::ToolReference {
                tool_name: required_string::<D::Error>(&value, "tool_name")?,
            }),
            "image" => {
                let (media_type, data) = media_source_fields::<D::Error>(&value)?;
                Ok(ToolResultContentBlock::Image { media_type, data })
            }
            other => Ok(ToolResultContentBlock::Text {
                text: unknown_content_block_text(other, &value),
            }),
        }
    }
}

fn required_string<E>(value: &serde_json::Value, field: &str) -> Result<String, E>
where
    E: de::Error,
{
    value
        .get(field)
        .and_then(|value| value.as_str())
        .map(ToString::to_string)
        .ok_or_else(|| de::Error::custom(format!("{field} is missing or not a string")))
}

/// 保留未知 provider 内容块的原始 JSON，但将其降级为不可执行文本。
///
/// 这保证 transcript 导入、GUI 展示和后续人工审计不会因第三方扩展块而整段失败；
/// 未知块不会被重新解释为工具调用，因此不会扩大执行权限。
fn unknown_content_block_text(block_type: &str, value: &serde_json::Value) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    format!("[unsupported content block type: {block_type}] {raw}")
}

fn stable_json_string<E>(value: &serde_json::Value) -> Result<String, E>
where
    E: de::Error,
{
    serde_json::to_string(value).map_err(de::Error::custom)
}

fn media_source_fields<E>(value: &serde_json::Value) -> Result<(String, String), E>
where
    E: de::Error,
{
    let source = value
        .get("source")
        .ok_or_else(|| de::Error::custom("media source is missing"))?;
    let media_type = source
        .get("media_type")
        .or_else(|| value.get("media_type"))
        .and_then(|value| value.as_str())
        .ok_or_else(|| de::Error::custom("media_type is missing or not a string"))?
        .to_string();
    let data = source
        .get("data")
        .or_else(|| value.get("data"))
        .and_then(|value| value.as_str())
        .ok_or_else(|| de::Error::custom("data is missing or not a string"))?
        .to_string();
    Ok((media_type, data))
}

/// 协议消息。
///
/// Host-generated Skill source binding retained with contextual instructions.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillContextBinding {
    pub schema_version: u32,
    pub name: String,
    pub catalog_revision: String,
    /// None denotes an inherited dependency on summarized Skill instructions.
    pub expanded_content_revision: Option<String>,
}

/// Base message shape shared by queries, persisted sessions and fixtures.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Message {
    /// 消息角色。
    pub role: MessageRole,
    /// 消息内容块，顺序必须与旧实现保持一致。
    pub content: Vec<ContentBlock>,
    /// 是否为旧实现中的 isMeta 消息。
    ///
    /// meta 消息对模型可见，但不作为普通用户可见消息进入 TUI transcript。
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_meta: bool,
    /// Prompt caching 控制。
    ///
    /// 对齐 TS API `cache_control`：在稳定前缀消息末尾添加
    /// `{"type":"ephemeral"}` 标记以启用 Anthropic prompt caching。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<MessageCacheControl>,
    /// Host Skill provenance retained across transcript and compaction boundaries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_context: Vec<SkillContextBinding>,
}

/// 消息级 prompt caching 控制。
///
/// 对齐 Anthropic API `cache_control` 字段。
/// 用于标记消息为可缓存的稳定前缀，减少重复 token 计费。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageCacheControl {
    /// 缓存类型。当前仅支持 `"ephemeral"`。
    #[serde(rename = "type")]
    pub cache_type: String,
}

impl MessageCacheControl {
    /// 创建 ephemeral 缓存控制（最常用的默认形式）。
    pub fn ephemeral() -> Self {
        Self {
            cache_type: "ephemeral".to_string(),
        }
    }
}

impl Message {
    /// 构造协议消息。
    ///
    /// `role` 是消息角色；`content` 是已按旧顺序排列的内容块。
    /// 返回值不做内容变换，不访问磁盘，也不写入 transcript。
    /// 当前函数不失败；更严格的 tool_use/tool_result 配对校验会在后续步骤加入。
    pub fn new(role: MessageRole, content: Vec<ContentBlock>) -> Self {
        Self {
            role,
            content,
            is_meta: false,
            cache_control: None,
            skill_context: Vec::new(),
        }
    }

    /// 构造单文本消息。
    ///
    /// `role` 是消息角色；`text` 是文本内容。
    /// 返回值包含一个 `Text` 内容块，用于 mock core 和 fixture 的最小对照。
    /// 该函数没有副作用，也不会失败。
    pub fn text(role: MessageRole, text: impl Into<String>) -> Self {
        Self {
            role,
            content: vec![ContentBlock::Text { text: text.into() }],
            is_meta: false,
            cache_control: None,
            skill_context: Vec::new(),
        }
    }

    /// 标记为旧实现中的 isMeta 消息。
    pub fn with_meta(mut self, is_meta: bool) -> Self {
        self.is_meta = is_meta;
        self
    }

    /// 设置 prompt caching 控制。
    ///
    /// 对齐 TS API：在消息末尾添加 `cache_control` 以启用 prompt caching。
    pub fn with_cache_control(mut self, cache_control: Option<MessageCacheControl>) -> Self {
        self.cache_control = cache_control;
        self
    }

    /// 构造带工具调用的消息。
    pub fn with_tool_use(
        role: MessageRole,
        id: ToolUseId,
        name: impl Into<String>,
        input_json: impl Into<String>,
    ) -> Self {
        Self {
            role,
            content: vec![ContentBlock::ToolUse {
                id,
                name: name.into(),
                input_json: input_json.into(),
            }],
            is_meta: false,
            cache_control: None,
            skill_context: Vec::new(),
        }
    }

    /// 判断消息是否包含工具调用。
    pub fn has_tool_use(&self) -> bool {
        self.content.iter().any(|block| block.is_tool_use())
    }

    /// 判断消息是否包含工具结果。
    pub fn has_tool_result(&self) -> bool {
        self.content.iter().any(|block| block.is_tool_result())
    }

    /// 提取消息中的所有文本内容。
    pub fn text_content(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| block.as_text())
            .collect::<Vec<_>>()
            .join("")
    }

    /// 返回角色标签（用于摘要等场景）。
    pub fn role_label(&self) -> &'static str {
        self.role.as_str()
    }

    /// 提取消息中的所有工具调用。
    pub fn tool_uses(&self) -> Vec<&ToolUseId> {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolUse { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    /// 提取消息中的所有工具结果 ID。
    pub fn tool_result_ids(&self) -> Vec<&ToolUseId> {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolResult { tool_use_id, .. }
                | ContentBlock::ToolResultBlocks { tool_use_id, .. } => Some(tool_use_id),
                _ => None,
            })
            .collect()
    }
}

/// TS 旧版 transcript 附件 payload。
///
/// 这里只承载 Rust 读侧已经稳定支持并可 roundtrip 验证的附件类型。其它
/// TS attachment 类型后续应逐个扩展，避免在 JSONL writer 中以裸 JSON 猜测
/// 字段语义。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LegacyAttachment {
    /// TS `file` 附件。
    File {
        /// 文件路径，对齐 TS 字段 `filename`。
        filename: String,
        /// TS `FileReadToolOutput` 原始 JSON，对齐 TS 字段 `content`。
        content: serde_json::Value,
        /// 是否因大小限制截断，对齐 TS 可选字段 `truncated`。
        #[serde(skip_serializing_if = "Option::is_none")]
        truncated: Option<bool>,
        /// 创建附件时相对 CWD 的显示路径，对齐 TS 字段 `displayPath`。
        display_path: String,
    },
    /// TS `new_file` 附件。
    NewFile {
        /// 绝对或原始文件路径，对齐 TS 字段 `filename`。
        filename: String,
    },
    /// TS `new_directory` 附件。
    NewDirectory {
        /// 绝对或原始目录路径，对齐 TS 字段 `path`。
        path: String,
    },
    /// TS `directory` 附件。
    Directory {
        /// 绝对或原始目录路径，对齐 TS 字段 `path`。
        path: String,
        /// 目录条目文本，对齐 TS 字段 `content`。
        content: String,
        /// 创建附件时相对 CWD 的显示路径，对齐 TS 字段 `displayPath`。
        display_path: String,
    },
    /// TS `compact_file_reference` 附件。
    CompactFileReference {
        /// 文件路径，对齐 TS 字段 `filename`。
        filename: String,
        /// 创建附件时相对 CWD 的显示路径，对齐 TS 字段 `displayPath`。
        display_path: String,
    },
    /// TS `pdf_reference` 附件。
    PdfReference {
        /// PDF 文件路径，对齐 TS 字段 `filename`。
        filename: String,
        /// PDF 页数，对齐 TS 字段 `pageCount`。
        page_count: u32,
        /// PDF 文件大小，对齐 TS 字段 `fileSize`。
        file_size: u64,
        /// 创建附件时相对 CWD 的显示路径，对齐 TS 字段 `displayPath`。
        display_path: String,
    },
    /// TS `already_read_file` 附件。
    AlreadyReadFile {
        /// 文件路径，对齐 TS 字段 `filename`。
        filename: String,
        /// TS `FileReadToolOutput` 原始 JSON，对齐 TS 字段 `content`。
        content: serde_json::Value,
        /// 创建附件时相对 CWD 的显示路径，对齐 TS 字段 `displayPath`。
        display_path: String,
    },
    /// TS `edited_text_file` 附件。
    EditedTextFile {
        /// 被修改的文件路径，对齐 TS 字段 `filename`。
        filename: String,
        /// 两版本差异片段，对齐 TS 字段 `snippet`。
        snippet: String,
    },
    /// TS `edited_image_file` 附件。
    EditedImageFile {
        /// 被修改的图片路径，对齐 TS 字段 `filename`。
        filename: String,
        /// TS `FileReadToolOutput` 原始 JSON，对齐 TS 字段 `content`。
        content: serde_json::Value,
    },
    /// TS `opened_file_in_ide` 附件。
    OpenedFileInIde {
        /// IDE 当前打开文件路径，对齐 TS 字段 `filename`。
        filename: String,
    },
    /// TS `selected_lines_in_ide` 附件。
    SelectedLinesInIde {
        /// IDE 名称，对齐 TS 字段 `ideName`。
        ide_name: String,
        /// 选区起始行号，对齐 TS 字段 `lineStart`。
        line_start: u32,
        /// 选区结束行号，对齐 TS 字段 `lineEnd`。
        line_end: u32,
        /// 文件路径，对齐 TS 字段 `filename`。
        filename: String,
        /// 选区文本，对齐 TS 字段 `content`。
        content: String,
        /// 创建附件时相对 CWD 的显示路径，对齐 TS 字段 `displayPath`。
        display_path: String,
    },
}

impl LegacyAttachment {
    /// 从 TS attachment JSON payload 解析当前已迁移的 typed attachment。
    ///
    /// 该函数只接受字段语义已经在 Rust 侧显式建模的 attachment 类型；
    /// 未迁移或字段缺失的 payload 返回 `None`，避免 JSONL writer 猜测。
    pub fn from_ts_json_value(value: &serde_json::Value) -> Option<Self> {
        let object = value.as_object()?;
        let attachment_type = object.get("type")?.as_str()?;
        match attachment_type {
            "file" => Some(LegacyAttachment::File {
                filename: string_field(object, "filename")?,
                content: object.get("content")?.clone(),
                truncated: object.get("truncated").and_then(serde_json::Value::as_bool),
                display_path: string_field(object, "displayPath")?,
            }),
            "new_file" => Some(LegacyAttachment::NewFile {
                filename: string_field(object, "filename")?,
            }),
            "new_directory" => Some(LegacyAttachment::NewDirectory {
                path: string_field(object, "path")?,
            }),
            "directory" => Some(LegacyAttachment::Directory {
                path: string_field(object, "path")?,
                content: string_field(object, "content")?,
                display_path: string_field(object, "displayPath")?,
            }),
            "compact_file_reference" => Some(LegacyAttachment::CompactFileReference {
                filename: string_field(object, "filename")?,
                display_path: string_field(object, "displayPath")?,
            }),
            "pdf_reference" => Some(LegacyAttachment::PdfReference {
                filename: string_field(object, "filename")?,
                page_count: u32_field(object, "pageCount")?,
                file_size: u64_field(object, "fileSize")?,
                display_path: string_field(object, "displayPath")?,
            }),
            "already_read_file" => Some(LegacyAttachment::AlreadyReadFile {
                filename: string_field(object, "filename")?,
                content: object.get("content")?.clone(),
                display_path: string_field(object, "displayPath")?,
            }),
            "edited_text_file" => Some(LegacyAttachment::EditedTextFile {
                filename: string_field(object, "filename")?,
                snippet: string_field(object, "snippet")?,
            }),
            "edited_image_file" => Some(LegacyAttachment::EditedImageFile {
                filename: string_field(object, "filename")?,
                content: object.get("content")?.clone(),
            }),
            "opened_file_in_ide" => Some(LegacyAttachment::OpenedFileInIde {
                filename: string_field(object, "filename")?,
            }),
            "selected_lines_in_ide" => Some(LegacyAttachment::SelectedLinesInIde {
                ide_name: string_field(object, "ideName")?,
                line_start: u32_field(object, "lineStart")?,
                line_end: u32_field(object, "lineEnd")?,
                filename: string_field(object, "filename")?,
                content: string_field(object, "content")?,
                display_path: string_field(object, "displayPath")?,
            }),
            _ => None,
        }
    }

    /// 返回 TS attachment `type` 字符串。
    pub fn type_name(&self) -> &'static str {
        match self {
            LegacyAttachment::File { .. } => "file",
            LegacyAttachment::NewFile { .. } => "new_file",
            LegacyAttachment::NewDirectory { .. } => "new_directory",
            LegacyAttachment::Directory { .. } => "directory",
            LegacyAttachment::CompactFileReference { .. } => "compact_file_reference",
            LegacyAttachment::PdfReference { .. } => "pdf_reference",
            LegacyAttachment::AlreadyReadFile { .. } => "already_read_file",
            LegacyAttachment::EditedTextFile { .. } => "edited_text_file",
            LegacyAttachment::EditedImageFile { .. } => "edited_image_file",
            LegacyAttachment::OpenedFileInIde { .. } => "opened_file_in_ide",
            LegacyAttachment::SelectedLinesInIde { .. } => "selected_lines_in_ide",
        }
    }
}

/// 将 TS attachment JSON payload 列表转换为已迁移的 legacy attachment 事件。
///
/// 该函数是 `poem-tools` 中 TS-style attachment planner 和 runtime JSONL writer
/// 之间的共享边界。未迁移或字段不合法的 attachment 会被跳过，避免写侧猜测。
pub fn legacy_attachment_events_from_ts_json(attachments: &[serde_json::Value]) -> Vec<QueryEvent> {
    attachments
        .iter()
        .filter_map(LegacyAttachment::from_ts_json_value)
        .map(|attachment| QueryEvent::LegacyAttachment { attachment })
        .collect()
}

fn string_field(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    object.get(key)?.as_str().map(ToOwned::to_owned)
}

fn u64_field(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<u64> {
    object.get(key)?.as_u64()
}

fn u32_field(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<u32> {
    u64_field(object, key)?.try_into().ok()
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 校验 transcript 中 tool_result 是否都有先前 tool_use 配对。
pub fn validate_tool_pairing(messages: &[Message]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for message in messages {
        for id in message.tool_uses() {
            seen.insert(id.as_str().to_string());
        }
        for id in message.tool_result_ids() {
            if !seen.contains(id.as_str()) {
                return Err(t_with_params(
                    "protocol.error.toolResultMissingToolUse",
                    &[("id", id.as_str())],
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod validation_tests {
    use super::*;
    use crate::ToolUseId;

    #[test]
    fn role_parse_is_case_insensitive() {
        assert_eq!(MessageRole::from_str(" User "), Some(MessageRole::User));
    }

    #[test]
    fn validate_tool_pairing_rejects_orphan_result() {
        let id = ToolUseId::new("tool-1").unwrap();
        let messages = vec![Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: id,
                content: "orphan".to_string(),
                is_error: false,
            }],
        )];
        assert!(validate_tool_pairing(&messages).is_err());
    }

    #[test]
    fn validate_tool_pairing_accepts_prior_use() {
        let id = ToolUseId::new("tool-1").unwrap();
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
                    content: "ok".to_string(),
                    is_error: false,
                }],
            ),
        ];
        assert!(validate_tool_pairing(&messages).is_ok());
    }

    #[test]
    fn message_json_matches_legacy_ts_shape() {
        let id = ToolUseId::new("tool-1").unwrap();
        let message = Message::new(
            MessageRole::Assistant,
            vec![
                ContentBlock::Text {
                    text: "checking".to_string(),
                },
                ContentBlock::ToolUse {
                    id,
                    name: "Read".to_string(),
                    input_json: r#"{"file_path":"README.md"}"#.to_string(),
                },
            ],
        );

        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["role"], "assistant");
        assert_eq!(value["content"][0]["type"], "text");
        assert_eq!(value["content"][0]["text"], "checking");
        assert_eq!(value["content"][1]["type"], "tool_use");
        assert_eq!(value["content"][1]["id"], "tool-1");
        assert_eq!(value["content"][1]["name"], "Read");
        assert_eq!(value["content"][1]["input"]["file_path"], "README.md");
    }

    #[test]
    fn content_block_reads_legacy_tool_use_fixture_shape() {
        let block: ContentBlock = serde_json::from_str(
            r#"{"type":"tool_use","id":"tool-1","name":"Read","input":{"file_path":"README.md"}}"#,
        )
        .unwrap();

        match block {
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                assert_eq!(id.as_str(), "tool-1");
                assert_eq!(name, "Read");
                let input: serde_json::Value = serde_json::from_str(&input_json).unwrap();
                assert_eq!(input["file_path"], "README.md");
            }
            other => panic!("expected tool_use, got {other:?}"),
        }
    }

    #[test]
    fn content_block_reads_legacy_tool_result_fixture_shape() {
        let block: ContentBlock = serde_json::from_str(
            r#"{"type":"tool_result","tool_use_id":"tool-1","content":"ok","is_error":false}"#,
        )
        .unwrap();

        assert_eq!(
            block,
            ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("tool-1").unwrap(),
                content: "ok".to_string(),
                is_error: false,
            }
        );
    }

    #[test]
    fn unknown_provider_content_block_degrades_to_text() {
        let block: ContentBlock = serde_json::from_str(
            r#"{"type":"server_tool_use","id":"server-1","name":"search","input":{"q":"rust"}}"#,
        )
        .unwrap();

        match block {
            ContentBlock::Text { text } => {
                assert!(text.contains("server_tool_use"));
                assert!(text.contains("search"));
            }
            other => panic!("expected text fallback, got {other:?}"),
        }
    }

    #[test]
    fn unknown_tool_result_content_block_degrades_to_text() {
        let block: ToolResultContentBlock =
            serde_json::from_str(r#"{"type":"search_result","result":{"title":"Rust"}}"#).unwrap();

        match block {
            ToolResultContentBlock::Text { text } => {
                assert!(text.contains("search_result"));
                assert!(text.contains("Rust"));
            }
            other => panic!("expected text fallback, got {other:?}"),
        }
    }

    #[test]
    fn structured_tool_result_roundtrips_legacy_content_array() {
        let source = serde_json::json!({
            "type": "tool_result",
            "tool_use_id": "tool-1",
            "content": [
                {"type": "text", "text": "see image"},
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": "image/png",
                        "data": "abc"
                    }
                }
            ],
            "is_error": false
        });

        let block: ContentBlock = serde_json::from_value(source).unwrap();
        let value = serde_json::to_value(block).unwrap();
        assert_eq!(value["type"], "tool_result");
        assert_eq!(value["content"][0]["type"], "text");
        assert_eq!(value["content"][1]["type"], "image");
        assert_eq!(value["content"][1]["source"]["media_type"], "image/png");
    }

    #[test]
    fn legacy_attachment_parses_changed_file_planner_payloads() {
        let text_payload = serde_json::json!({
            "type": "edited_text_file",
            "filename": "/repo/src/main.rs",
            "snippet": "1\tnew line"
        });
        assert_eq!(
            LegacyAttachment::from_ts_json_value(&text_payload),
            Some(LegacyAttachment::EditedTextFile {
                filename: "/repo/src/main.rs".to_string(),
                snippet: "1\tnew line".to_string(),
            })
        );

        let image_payload = serde_json::json!({
            "type": "edited_image_file",
            "filename": "/repo/logo.png",
            "content": {
                "type": "image",
                "file": {
                    "base64": "abc",
                    "type": "image/png",
                    "originalSize": 3
                }
            }
        });
        assert_eq!(
            LegacyAttachment::from_ts_json_value(&image_payload),
            Some(LegacyAttachment::EditedImageFile {
                filename: "/repo/logo.png".to_string(),
                content: serde_json::json!({
                    "type": "image",
                    "file": {
                        "base64": "abc",
                        "type": "image/png",
                        "originalSize": 3
                    }
                }),
            })
        );
    }

    #[test]
    fn legacy_attachment_parser_preserves_file_content_and_rejects_unknown_shapes() {
        let file_payload = serde_json::json!({
            "type": "file",
            "filename": "/repo/src/lib.rs",
            "content": {
                "type": "text",
                "file": {
                    "filePath": "src/lib.rs",
                    "content": "hello",
                    "numLines": 1,
                    "startLine": 1,
                    "totalLines": 1
                }
            },
            "truncated": true,
            "displayPath": "src/lib.rs"
        });
        assert_eq!(
            LegacyAttachment::from_ts_json_value(&file_payload),
            Some(LegacyAttachment::File {
                filename: "/repo/src/lib.rs".to_string(),
                content: serde_json::json!({
                    "type": "text",
                    "file": {
                        "filePath": "src/lib.rs",
                        "content": "hello",
                        "numLines": 1,
                        "startLine": 1,
                        "totalLines": 1
                    }
                }),
                truncated: Some(true),
                display_path: "src/lib.rs".to_string(),
            })
        );

        assert_eq!(
            LegacyAttachment::from_ts_json_value(&serde_json::json!({
                "type": "unknown_attachment",
                "filename": "x"
            })),
            None
        );
        assert_eq!(
            LegacyAttachment::from_ts_json_value(&serde_json::json!({
                "type": "edited_text_file",
                "filename": "/repo/src/main.rs"
            })),
            None
        );
    }
}

/// 查询事件。
///
/// 该枚举表达 Rust core 向旧 UI 或测试工具推送的完整事件集。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryEvent {
    /// 当前 turn 的 W3C TraceContext 根信息。
    TraceStarted {
        /// 全链路 Trace ID。
        trace_id: String,
        /// 当前根 Span ID。
        span_id: String,
        /// 可跨进程传播的 W3C traceparent。
        traceparent: String,
        /// 可选 W3C tracestate。
        tracestate: String,
    },
    /// 查询开始。
    Started {
        /// 当前会话 ID。
        session_id: SessionId,
    },
    /// 助手文本增量。
    AssistantDelta {
        /// 增量文本。
        text: String,
    },
    /// 思考增量（extended thinking）。
    ThinkingDelta {
        /// 增量思考文本。
        thinking: String,
    },
    /// 完整消息。
    Message {
        /// 已完成的协议消息。
        message: Message,
    },
    /// 工具调用开始。
    ToolStarted {
        /// 工具调用协议对象。
        tool_use: ToolUse,
    },
    /// 工具执行进度。
    ToolProgress {
        /// 工具调用 ID。
        tool_use_id: ToolUseId,
        /// 进度文本。
        message: String,
    },
    /// 工具调用完成。
    ToolFinished {
        /// 工具结果协议对象。
        result: ToolResult,
    },
    /// 工具调用失败。
    ToolFailed {
        /// 工具调用 ID。
        tool_use_id: ToolUseId,
        /// 错误文本。
        error: String,
    },
    /// 权限请求。
    PermissionRequested {
        /// 权限请求协议对象。
        request: PermissionRequest,
    },
    /// 权限响应。
    PermissionResolved {
        /// 权限响应协议对象。
        response: PermissionResponse,
    },
    /// 沙箱权限请求。
    SandboxPermissionRequested {
        /// 沙箱权限请求协议对象。
        request: SandboxPermissionRequest,
    },
    /// 沙箱权限响应。
    SandboxPermissionResolved {
        /// 沙箱权限响应协议对象。
        response: SandboxPermissionResponse,
    },
    /// token 使用量。
    Usage {
        /// 输入 token 数。
        input_tokens: u64,
        /// 输出 token 数。
        output_tokens: u64,
    },
    /// 查询状态转移。
    ///
    /// 用于表达旧 TS `State.transition.reason` 这类正常控制流事件。它不是错误，也不是
    /// 终态；UI 默认可以不渲染，但 transcript/调试层可以保留该状态。
    Transition {
        /// 状态转移原因。
        reason: String,
        /// 状态转移尝试次数。
        ///
        /// TS 的部分 transition 会携带 `attempt`，例如
        /// `max_output_tokens_recovery`。没有尝试次数的 transition 保持 `None`。
        attempt: Option<u32>,
    },
    /// Core 内部的上下文压缩检查点。
    ///
    /// 该事件必须按事件顺序应用到会话 history，后续消息和工具结果再追加到
    /// `messages`。传输和 transcript 层只能记录 `reason` 与消息数量，不能把完整
    /// 上下文当作普通事件正文输出。
    ContextCompacted {
        /// 压缩后、下一次模型调用实际使用的完整消息列表。
        messages: Vec<Message>,
        /// 触发压缩的稳定原因标识。
        reason: String,
    },
    /// TS transcript compact boundary。
    ///
    /// 旧 TS 将 compact boundary 作为 `type:"system"` transcript message 写入
    /// JSONL，并用 `logicalParentUuid` 保留压缩前的链路父节点。该事件给 Rust
    /// 写侧一个明确输入，避免在 legacy JSONL append writer 中猜测普通 system
    /// message 是否是 compact boundary。
    CompactBoundary {
        /// 边界消息内容。
        content: String,
        /// TS `compactMetadata` 原始 JSON 文本。为空时不写该字段。
        compact_metadata_json: Option<String>,
    },
    /// TS transcript 附件消息。
    LegacyAttachment {
        /// 附件 payload。
        attachment: LegacyAttachment,
    },
    /// Ping 心跳。
    Ping,
    /// 错误事件。
    Error {
        /// 错误类型。
        error_type: String,
        /// 错误消息。
        message: String,
    },
    /// 查询结束。
    Finished {
        /// 当前会话 ID。
        session_id: SessionId,
    },
}

impl QueryEvent {
    /// 返回事件类型名称。
    pub fn event_type(&self) -> &'static str {
        match self {
            QueryEvent::TraceStarted { .. } => "trace_started",
            QueryEvent::Started { .. } => "started",
            QueryEvent::AssistantDelta { .. } => "assistant_delta",
            QueryEvent::ThinkingDelta { .. } => "thinking_delta",
            QueryEvent::Message { .. } => "message",
            QueryEvent::ToolStarted { .. } => "tool_started",
            QueryEvent::ToolProgress { .. } => "tool_progress",
            QueryEvent::ToolFinished { .. } => "tool_finished",
            QueryEvent::ToolFailed { .. } => "tool_failed",
            QueryEvent::PermissionRequested { .. } => "permission_requested",
            QueryEvent::PermissionResolved { .. } => "permission_resolved",
            QueryEvent::SandboxPermissionRequested { .. } => "sandbox_permission_requested",
            QueryEvent::SandboxPermissionResolved { .. } => "sandbox_permission_resolved",
            QueryEvent::Usage { .. } => "usage",
            QueryEvent::Transition { .. } => "transition",
            QueryEvent::ContextCompacted { .. } => "context_compacted",
            QueryEvent::CompactBoundary { .. } => "compact_boundary",
            QueryEvent::LegacyAttachment { .. } => "legacy_attachment",
            QueryEvent::Ping => "ping",
            QueryEvent::Error { .. } => "error",
            QueryEvent::Finished { .. } => "finished",
        }
    }

    /// 判断是否为终态事件。
    pub fn is_terminal(&self) -> bool {
        matches!(self, QueryEvent::Finished { .. } | QueryEvent::Error { .. })
    }
}

#[cfg(test)]
mod query_event_tests {
    use super::*;
    #[test]
    fn skill_context_binding_roundtrips_and_old_messages_default_empty() {
        let old = Message::text(MessageRole::User, "ordinary");
        let bytes = serde_json::to_vec(&old).unwrap();
        assert!(
            !String::from_utf8(bytes.clone())
                .unwrap()
                .contains("skill_context")
        );
        assert!(
            serde_json::from_slice::<Message>(&bytes)
                .unwrap()
                .skill_context
                .is_empty()
        );
        let mut bound = Message::text(MessageRole::User, "expanded instructions").with_meta(true);
        bound.skill_context.push(SkillContextBinding {
            schema_version: 1,
            name: "review".into(),
            catalog_revision: "a".repeat(64),
            expanded_content_revision: Some("b".repeat(64)),
        });
        assert_eq!(
            serde_json::from_slice::<Message>(&serde_json::to_vec(&bound).unwrap()).unwrap(),
            bound
        );
        bound.skill_context[0].expanded_content_revision = None;
        assert_eq!(
            serde_json::from_slice::<Message>(&serde_json::to_vec(&bound).unwrap()).unwrap(),
            bound
        );
    }

    /// 校验状态转移事件不是错误或终态。
    #[test]
    fn transition_event_is_non_terminal_control_flow() {
        let event = QueryEvent::Transition {
            reason: "token_budget_continuation".to_string(),
            attempt: None,
        };
        assert_eq!(event.event_type(), "transition");
        assert!(!event.is_terminal());
    }
}
