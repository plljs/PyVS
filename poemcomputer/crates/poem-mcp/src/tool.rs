/// 工具注解。
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolAnnotations {
    /// 是否只读。
    pub read_only: bool,
    /// 是否幂等。
    pub idempotent: bool,
    /// 是否破坏性操作。
    pub destructive: bool,
    /// 是否需要确认。
    pub requires_confirmation: bool,
    /// 开放世界提示（工具可能访问外部资源）。
    pub open_world: bool,
}

/// 工具结果内容类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolResultContent {
    /// 文本内容。
    Text(String),
    /// 图片内容（base64）。
    Image {
        /// base64 编码数据。
        data: String,
        /// MIME 类型。
        mime_type: String,
    },
    /// 资源引用。
    Resource {
        /// 资源 URI。
        uri: String,
        /// 资源文本。
        text: Option<String>,
    },
}

/// 工具调用结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallResult {
    /// 结果内容列表。
    pub content: Vec<ToolResultContent>,
    /// 是否为错误。
    pub is_error: bool,
    /// MCP `tools/call` result `_meta` 扩展元数据。
    pub meta: Option<serde_json::Map<String, serde_json::Value>>,
    /// Original bounded tools/call result, including multimodal blocks and structuredContent.
    pub raw_result: Option<serde_json::Value>,
}

impl ToolCallResult {
    /// Validate successful structured output without exposing returned values in errors.
    pub fn validate_output_schema(
        &self,
        schema: Option<&serde_json::Value>,
    ) -> Result<(), crate::McpError> {
        if !self.is_error {
            if let Some(schema) = schema {
                let output = self
                    .raw_result
                    .as_ref()
                    .and_then(|value| value.get("structuredContent"))
                    .ok_or_else(|| crate::McpError::Parse {
                        reason: "MCP tool declared outputSchema but returned no structuredContent"
                            .into(),
                    })?;
                crate::validate_json_schema_instance(output, schema).map_err(|_| {
                    crate::McpError::Parse {
                        reason: "MCP structuredContent does not match declared outputSchema".into(),
                    }
                })?;
            }
        }
        Ok(())
    }
    /// 创建文本结果。
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolResultContent::Text(text.into())],
            is_error: false,
            meta: None,
            raw_result: None,
        }
    }

    /// 创建错误结果。
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![ToolResultContent::Text(message.into())],
            is_error: true,
            meta: None,
            raw_result: None,
        }
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    /// 设置服务端返回的 `_meta`。
    pub fn with_meta(mut self, meta: Option<serde_json::Map<String, serde_json::Value>>) -> Self {
        self.meta = meta;
        self
    }

    /// 将结构化内容折叠为与旧 provider API 兼容的用户可见文本。
    pub fn visible_text(&self) -> String {
        self.content
            .iter()
            .filter_map(|content| match content {
                ToolResultContent::Text(text) => Some(text.as_str()),
                ToolResultContent::Resource {
                    text: Some(text), ..
                } => Some(text.as_str()),
                ToolResultContent::Image { .. }
                | ToolResultContent::Resource { text: None, .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// MCP 工具描述。
///
/// 工具描述包含名称、说明和输入 schema 文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    /// 工具名称。
    pub name: String,
    /// Optional human-readable display title.
    pub title: Option<String>,
    /// 工具说明。
    pub description: String,
    /// 输入 schema 文本。
    pub input_schema: String,
    /// Optional declared schema for successful structured output.
    pub output_schema: Option<serde_json::Value>,
    /// 工具注解。
    pub annotations: Option<ToolAnnotations>,
    /// MCP `_meta` 扩展元数据。
    pub meta: Option<serde_json::Map<String, serde_json::Value>>,
}

impl McpTool {
    /// 创建工具描述。
    ///
    /// `name` 是工具名；`description` 是说明；`input_schema` 是 schema 文本。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            title: None,
            description: description.into(),
            input_schema: input_schema.into(),
            output_schema: None,
            annotations: None,
            meta: None,
        }
    }

    /// 设置工具注解。
    pub fn with_annotations(mut self, annotations: ToolAnnotations) -> Self {
        self.annotations = Some(annotations);
        self
    }

    /// 设置 MCP `_meta` 扩展元数据。
    pub fn with_meta(mut self, meta: serde_json::Map<String, serde_json::Value>) -> Self {
        self.meta = Some(meta);
        self
    }
}
