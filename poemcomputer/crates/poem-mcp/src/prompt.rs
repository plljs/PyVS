/// Prompt 参数定义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptArgument {
    /// 参数名称。
    pub name: String,
    /// 参数说明。
    pub description: String,
    /// 是否必需。
    pub required: bool,
}

/// Prompt 消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptMessage {
    /// 角色（user/assistant）。
    pub role: String,
    /// 消息文本。
    pub text: String,
}

/// MCP Prompt 描述。
///
/// Prompt 描述包含名称、说明和模板文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPrompt {
    /// Prompt 名称。
    pub name: String,
    /// Prompt 说明。
    pub description: String,
    /// Prompt 模板。
    pub template: String,
    /// 参数定义。
    pub arguments: Vec<PromptArgument>,
}

impl McpPrompt {
    /// 创建 MCP Prompt。
    ///
    /// `name` 是 prompt 名称；`description` 是说明；`template` 是模板文本。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        template: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            template: template.into(),
            arguments: Vec::new(),
        }
    }

    /// 添加参数。
    pub fn with_argument(
        mut self,
        name: impl Into<String>,
        desc: impl Into<String>,
        required: bool,
    ) -> Self {
        self.arguments.push(PromptArgument {
            name: name.into(),
            description: desc.into(),
            required,
        });
        self
    }

    /// 渲染 prompt（替换参数占位符）。
    pub fn render(&self, args: &std::collections::HashMap<String, String>) -> String {
        let mut result = self.template.clone();
        for (key, value) in args {
            result = result.replace(&format!("{{{}}}", key), value);
        }
        result
    }

    /// 转换为消息列表。
    pub fn to_messages(
        &self,
        args: &std::collections::HashMap<String, String>,
    ) -> Vec<PromptMessage> {
        let rendered = self.render(args);
        vec![PromptMessage {
            role: "user".to_string(),
            text: rendered,
        }]
    }
}
