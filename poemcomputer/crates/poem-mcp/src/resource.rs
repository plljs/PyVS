/// 资源模板参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceTemplate {
    /// URI 模板（RFC 6570）。
    pub uri_template: String,
    /// 资源名称。
    pub name: String,
    /// 说明。
    pub description: String,
    /// MIME 类型。
    pub mime_type: Option<String>,
}

/// 资源内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceContent {
    /// 资源 URI。
    pub uri: String,
    /// MIME 类型。
    pub mime_type: Option<String>,
    /// 文本内容（如果有）。
    pub text: Option<String>,
    /// Blob 内容（base64，如果有）。
    pub blob: Option<String>,
}

/// MCP 资源描述。
///
/// 资源描述包含 URI、名称和 MIME 类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpResource {
    /// 资源 URI。
    pub uri: String,
    /// 资源名称。
    pub name: String,
    /// MIME 类型。
    pub mime_type: Option<String>,
    /// 资源文本内容。
    pub content: String,
    /// 说明。
    pub description: Option<String>,
    /// 是否可订阅。
    pub subscribable: bool,
}

impl McpResource {
    /// 创建 MCP 资源。
    ///
    /// `uri` 是资源 URI；`name` 是展示名；`mime_type` 是 MIME 类型；`content` 是资源文本。
    pub fn new(
        uri: impl Into<String>,
        name: impl Into<String>,
        mime_type: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            uri: uri.into(),
            name: name.into(),
            mime_type: Some(mime_type.into()),
            content: content.into(),
            description: None,
            subscribable: false,
        }
    }

    /// 设置说明。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置可订阅。
    pub fn with_subscribable(mut self) -> Self {
        self.subscribable = true;
        self
    }

    /// 转换为 ResourceContent。
    pub fn to_content(&self) -> ResourceContent {
        ResourceContent {
            uri: self.uri.clone(),
            mime_type: self.mime_type.clone(),
            text: Some(self.content.clone()),
            blob: None,
        }
    }
}
