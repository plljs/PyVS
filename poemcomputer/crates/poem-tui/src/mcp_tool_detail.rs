//! MCP 工具详情视图。
//!
//! 提供 MCP 工具的详细参数和执行结果展示。

use crate::{TextStyle, TuiColor, UiNode};

/// MCP 工具参数定义。
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolParamDetail {
    /// 参数名。
    pub name: String,
    /// 参数类型。
    pub param_type: String,
    /// 是否必需。
    pub required: bool,
    /// 描述。
    pub description: Option<String>,
    /// 默认值。
    pub default: Option<String>,
}

impl McpToolParamDetail {
    /// 创建参数。
    pub fn new(name: impl Into<String>, param_type: impl Into<String>, required: bool) -> Self {
        Self {
            name: name.into(),
            param_type: param_type.into(),
            required,
            description: None,
            default: None,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置默认值。
    pub fn with_default(mut self, default: impl Into<String>) -> Self {
        self.default = Some(default.into());
        self
    }
}

/// MCP 工具执行结果。
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolResult {
    /// 是否成功。
    pub success: bool,
    /// 输出内容。
    pub output: String,
    /// 执行时长（毫秒）。
    pub duration_ms: u64,
    /// 错误信息。
    pub error: Option<String>,
}

impl McpToolResult {
    /// 创建成功结果。
    pub fn success(output: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            success: true,
            output: output.into(),
            duration_ms,
            error: None,
        }
    }

    /// 创建失败结果。
    pub fn error(error: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            success: false,
            output: String::new(),
            duration_ms,
            error: Some(error.into()),
        }
    }
}

/// MCP 工具详情状态。
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolDetailState {
    /// 工具名称。
    pub tool_name: String,
    /// 工具描述。
    pub description: String,
    /// 服务器名称。
    pub server_name: String,
    /// 参数列表。
    pub params: Vec<McpToolParamDetail>,
    /// 执行结果。
    pub result: Option<McpToolResult>,
    /// 是否展开参数。
    pub params_expanded: bool,
    /// 是否展开结果。
    pub result_expanded: bool,
}

impl McpToolDetailState {
    /// 创建工具详情。
    pub fn new(
        tool_name: impl Into<String>,
        description: impl Into<String>,
        server_name: impl Into<String>,
    ) -> Self {
        Self {
            tool_name: tool_name.into(),
            description: description.into(),
            server_name: server_name.into(),
            params: Vec::new(),
            result: None,
            params_expanded: true,
            result_expanded: true,
        }
    }

    /// 添加参数。
    pub fn add_param(&mut self, param: McpToolParamDetail) {
        self.params.push(param);
    }

    /// 设置结果。
    pub fn set_result(&mut self, result: McpToolResult) {
        self.result = Some(result);
    }

    /// 切换参数展开。
    pub fn toggle_params(&mut self) {
        self.params_expanded = !self.params_expanded;
    }

    /// 切换结果展开。
    pub fn toggle_result(&mut self) {
        self.result_expanded = !self.result_expanded;
    }

    /// 渲染详情。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::row(vec![
            UiNode::styled_text("🔧 ", TextStyle::default()),
            UiNode::styled_text(&self.tool_name, TextStyle::bold()),
            UiNode::styled_text(format!(" ({})", self.server_name), TextStyle::dim()),
        ]));
        rows.push(UiNode::styled_text(&self.description, TextStyle::default()));
        rows.push(UiNode::EmptyLine);

        // 参数
        if !self.params.is_empty() {
            let toggle = if self.params_expanded { "▼" } else { "▶" };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(format!("{} Parameters", toggle), TextStyle::bold()),
                UiNode::styled_text(format!(" ({})", self.params.len()), TextStyle::dim()),
            ]));

            if self.params_expanded {
                for param in &self.params {
                    let required = if param.required {
                        UiNode::styled_text(" *", TextStyle::color(TuiColor::Error))
                    } else {
                        UiNode::text("")
                    };

                    rows.push(UiNode::row(vec![
                        UiNode::styled_text("  ", TextStyle::default()),
                        UiNode::styled_text(&param.name, TextStyle::color(TuiColor::AnsiCyan)),
                        UiNode::styled_text(format!(": {}", param.param_type), TextStyle::dim()),
                        required,
                    ]));

                    if let Some(ref desc) = param.description {
                        rows.push(UiNode::styled_text(
                            format!("    {}", desc),
                            TextStyle::dim(),
                        ));
                    }

                    if let Some(ref default) = param.default {
                        rows.push(UiNode::styled_text(
                            format!("    default: {}", default),
                            TextStyle::dim(),
                        ));
                    }
                }
            }
            rows.push(UiNode::EmptyLine);
        }

        // 执行结果
        if let Some(ref result) = self.result {
            let toggle = if self.result_expanded { "▼" } else { "▶" };
            let status = if result.success {
                UiNode::styled_text(" ✓", TextStyle::color(TuiColor::Success))
            } else {
                UiNode::styled_text(" ✗", TextStyle::color(TuiColor::Error))
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(format!("{} Result", toggle), TextStyle::bold()),
                status,
                UiNode::styled_text(format!(" ({}ms)", result.duration_ms), TextStyle::dim()),
            ]));

            if self.result_expanded {
                if result.success {
                    // 截断长输出
                    let output = if result.output.len() > 500 {
                        format!("{}...", &result.output[..500])
                    } else {
                        result.output.clone()
                    };
                    for line in output.lines() {
                        rows.push(UiNode::styled_text(
                            format!("  {}", line),
                            TextStyle::default(),
                        ));
                    }
                } else if let Some(ref err) = result.error {
                    rows.push(UiNode::styled_text(
                        format!("  Error: {}", err),
                        TextStyle::color(TuiColor::Error),
                    ));
                }
            }
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tool() -> McpToolDetailState {
        let mut tool =
            McpToolDetailState::new("read_file", "Read a file from the filesystem", "filesystem");
        tool.add_param(
            McpToolParamDetail::new("path", "string", true).with_description("Path to the file"),
        );
        tool.add_param(
            McpToolParamDetail::new("encoding", "string", false)
                .with_description("File encoding")
                .with_default("utf-8"),
        );
        tool
    }

    #[test]
    fn mcp_tool_detail_new() {
        let tool = sample_tool();
        assert_eq!(tool.tool_name, "read_file");
        assert_eq!(tool.params.len(), 2);
    }

    #[test]
    fn mcp_tool_detail_result() {
        let mut tool = sample_tool();
        tool.set_result(McpToolResult::success("file contents", 150));
        assert!(tool.result.is_some());
        assert!(tool.result.as_ref().unwrap().success);
    }

    #[test]
    fn mcp_tool_detail_error_result() {
        let mut tool = sample_tool();
        tool.set_result(McpToolResult::error("File not found", 50));
        assert!(!tool.result.as_ref().unwrap().success);
    }

    #[test]
    fn mcp_tool_detail_toggle() {
        let mut tool = sample_tool();
        assert!(tool.params_expanded);
        tool.toggle_params();
        assert!(!tool.params_expanded);
    }

    #[test]
    fn mcp_tool_detail_render() {
        let tool = sample_tool();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 25).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&tool.render());
        assert!(output.contains("read_file"));
        assert!(output.contains("filesystem"));
        assert!(output.contains("path"));
        assert!(output.contains("encoding"));
    }

    #[test]
    fn mcp_tool_detail_render_with_result() {
        let mut tool = sample_tool();
        tool.set_result(McpToolResult::success("Hello, world!", 42));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 30).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&tool.render());
        assert!(output.contains("Hello, world!"));
        assert!(output.contains("42ms"));
    }

    #[test]
    fn mcp_tool_param_with_default() {
        let param = McpToolParamDetail::new("timeout", "number", false)
            .with_description("Timeout in seconds")
            .with_default("30");
        assert_eq!(param.default.as_deref(), Some("30"));
    }
}
