//! PoemAI 协议工具类型定义模块。
//!
//! 本模块定义工具调用和工具结果的协议类型。
//!
//! 文件名称：tool.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::ids::{ProtocolError, ToolUseId};

/// 工具调用协议对象。
///
/// 该结构对应旧实现中的 `tool_use` 内容块，第一阶段只保存可跨进程序列化的稳定字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUse {
    /// 工具调用 ID，用于和工具结果配对。
    pub id: ToolUseId,
    /// 工具名称，必须保持与旧实现 tool 名称兼容。
    pub name: String,
    /// 原始 JSON 输入文本；协议层不猜测具体工具 schema。
    pub input_json: String,
}

impl ToolUse {
    /// Identify both advertised tools and routed calls without relying on UI naming.
    pub fn is_mcp_call_for(&self, server: &str) -> bool {
        self.name.starts_with(&format!("mcp__{server}__"))
            || (self.name == "McpCall"
                && serde_json::from_str::<serde_json::Value>(&self.input_json)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("server")
                            .and_then(|s| s.as_str())
                            .map(str::to_owned)
                    })
                    .is_some_and(|target| target == server))
    }

    pub fn is_mcp_call(&self) -> bool {
        self.name.starts_with("mcp__") || self.name == "McpCall"
    }
    /// 构造工具调用协议对象。
    ///
    /// # 参数
    /// - `id`: 已经校验过的工具调用 ID
    /// - `name`: 工具名称
    /// - `input_json`: 原始输入 JSON 文本
    ///
    /// # 返回值
    /// 成功返回Ok(ToolUse)，失败返回ProtocolError::EmptyToolName
    ///
    /// # 功能说明
    /// 返回值只保存协议字段，不执行工具、不解析 schema、不做权限判断。
    pub fn new(
        id: ToolUseId,
        name: impl Into<String>,
        input_json: impl Into<String>,
    ) -> Result<Self, ProtocolError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(ProtocolError::EmptyToolName);
        }
        Ok(Self {
            id,
            name,
            input_json: input_json.into(),
        })
    }
}

/// 工具结果协议对象。
///
/// 该结构对应旧实现中的 `tool_result` 内容块，用于和 `ToolUse` 通过 ID 配对。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    /// 对应的工具调用 ID。
    pub tool_use_id: ToolUseId,
    /// 工具结果文本。
    pub content: String,
    /// 是否表示错误结果；旧实现可选布尔在 Rust 内部使用明确 bool。
    pub is_error: bool,
    /// Original structured output when a tool provides one; text remains the summary.
    pub structured_output: Option<serde_json::Value>,
}

impl ToolResult {
    pub fn with_structured_output(mut self, value: Option<serde_json::Value>) -> Self {
        self.structured_output = value;
        self
    }
    /// 构造工具结果协议对象。
    ///
    /// # 参数
    /// - `tool_use_id`: 待配对的工具调用 ID
    /// - `content`: 结果文本
    /// - `is_error`: 是否为错误结果
    ///
    /// # 返回值
    /// 返回ToolResult实例
    ///
    /// # 功能说明
    /// 返回值不写 transcript、不触发 UI，也不执行任何工具。
    /// 当前函数不失败；工具结果配对完整性会由后续消息规范化模块检查。
    pub fn new(tool_use_id: ToolUseId, content: impl Into<String>, is_error: bool) -> Self {
        Self {
            tool_use_id,
            content: content.into(),
            is_error,
            structured_output: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ToolResult, ToolUse};
    use crate::{ProtocolError, ToolUseId};

    #[test]
    fn routed_mcp_calls_preserve_server_identity() {
        let call = ToolUse::new(
            ToolUseId::new("mcp-route").unwrap(),
            "McpCall",
            r#"{"server":"cad","name":"draw"}"#,
        )
        .unwrap();
        assert!(call.is_mcp_call());
        assert!(call.is_mcp_call_for("cad"));
        assert!(!call.is_mcp_call_for("other"));
        let discovery = ToolUse::new(
            ToolUseId::new("mcp-list").unwrap(),
            "McpListTools",
            r#"{"server":"cad"}"#,
        )
        .unwrap();
        assert!(!discovery.is_mcp_call());
        assert!(!discovery.is_mcp_call_for("cad"));
    }

    /// 校验工具调用对象可以构造。
    ///
    /// 输入是合法工具 ID、名称和 JSON 文本；返回值必须保留原始字段。
    /// 测试不执行工具，也不解析 JSON。
    #[test]
    fn tool_use_accepts_valid_fields() {
        let id = ToolUseId::new("tool-1").unwrap();
        let tool_use = ToolUse::new(id, "Read", "{\"file_path\":\"a.txt\"}").unwrap();
        assert_eq!(tool_use.name, "Read");
        assert!(tool_use.input_json.contains("file_path"));
    }

    /// 校验空工具名会被拒绝。
    ///
    /// 输入是空白工具名称；返回值必须是协议错误。
    /// 测试没有副作用。
    #[test]
    fn tool_use_rejects_empty_name() {
        let id = ToolUseId::new("tool-1").unwrap();
        assert_eq!(
            ToolUse::new(id, " ", "{}").unwrap_err(),
            ProtocolError::EmptyToolName
        );
    }

    /// 校验工具结果对象可以构造。
    ///
    /// 输入是合法工具调用 ID、结果文本和错误标记；返回值必须保留配对 ID。
    /// 测试不写 transcript。
    #[test]
    fn tool_result_keeps_pairing_id() {
        let id = ToolUseId::new("tool-1").unwrap();
        let result = ToolResult::new(id.clone(), "ok", false);
        assert_eq!(result.tool_use_id, id);
        assert!(!result.is_error);
    }
}
