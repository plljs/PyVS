//! MCP 设置和管理组件。
//!
//! 提供 MCP 服务器设置、重连、工具列表等功能。

use crate::{TextStyle, TuiColor, UiNode};

/// MCP 服务器类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServerType {
    /// Stdio 模式。
    Stdio,
    /// 远程模式。
    Remote,
    /// Agent 模式。
    Agent,
}

impl McpServerType {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            McpServerType::Stdio => "Stdio",
            McpServerType::Remote => "Remote",
            McpServerType::Agent => "Agent",
        }
    }
}

/// MCP 能力。
#[derive(Debug, Clone, PartialEq)]
pub struct McpCapability {
    /// 能力名称。
    pub name: String,
    /// 是否支持。
    pub supported: bool,
    /// 描述。
    pub description: String,
}

impl McpCapability {
    /// 创建。
    pub fn new(name: impl Into<String>, supported: bool, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            supported,
            description: description.into(),
        }
    }
}

/// MCP 能力展示状态。
#[derive(Debug, Clone, PartialEq)]
pub struct McpCapabilitiesState {
    /// 服务器名称。
    pub server_name: String,
    /// 能力列表。
    pub capabilities: Vec<McpCapability>,
}

impl McpCapabilitiesState {
    /// 创建。
    pub fn new(server_name: impl Into<String>) -> Self {
        Self {
            server_name: server_name.into(),
            capabilities: Vec::new(),
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                poem_i18n::t("tui.permission.detail.mcp.server"),
                TextStyle::bold(),
            ),
            UiNode::styled_text(&self.server_name, TextStyle::color(TuiColor::Suggestion)),
        ]));
        rows.push(UiNode::EmptyLine);

        for cap in &self.capabilities {
            let icon = if cap.supported { "✓" } else { "✗" };
            let color = if cap.supported {
                TuiColor::Success
            } else {
                TuiColor::Error
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(format!("{} ", icon), TextStyle::color(color)),
                UiNode::styled_text(&cap.name, TextStyle::default()),
                UiNode::styled_text(format!(" - {}", cap.description), TextStyle::dim()),
            ]));
        }

        UiNode::column(rows)
    }
}

/// MCP 重连状态。
#[derive(Debug, Clone, PartialEq)]
pub struct McpReconnectState {
    /// 服务器名称。
    pub server_name: String,
    /// 是否正在重连。
    pub reconnecting: bool,
    /// 重试次数。
    pub attempts: u32,
    /// 最大重试次数。
    pub max_attempts: u32,
    /// 错误消息。
    pub error: Option<String>,
}

impl McpReconnectState {
    /// 创建。
    pub fn new(server_name: impl Into<String>, max_attempts: u32) -> Self {
        Self {
            server_name: server_name.into(),
            reconnecting: false,
            attempts: 0,
            max_attempts,
            error: None,
        }
    }

    /// 开始重连。
    pub fn start_reconnect(&mut self) {
        self.reconnecting = true;
        self.attempts += 1;
        self.error = None;
    }

    /// 记录失败。
    pub fn record_failure(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
        if self.attempts >= self.max_attempts {
            self.reconnecting = false;
        }
    }

    /// 是否可以重试。
    pub fn can_retry(&self) -> bool {
        self.attempts < self.max_attempts
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        if self.reconnecting {
            rows.push(UiNode::row(vec![
                UiNode::styled_text("⟳ ", TextStyle::color(TuiColor::Warning)),
                UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.c00ab18629a3",
                        &[("p0", &format!("{}", self.server_name))],
                    ),
                    TextStyle::default(),
                ),
                UiNode::styled_text(
                    format!(" ({}/{})", self.attempts, self.max_attempts),
                    TextStyle::dim(),
                ),
            ]));
        } else if let Some(ref err) = self.error {
            rows.push(UiNode::row(vec![
                UiNode::styled_text("✗ ", TextStyle::color(TuiColor::Error)),
                UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.f9b1a54a491b",
                        &[("p0", &format!("{}", err))],
                    ),
                    TextStyle::default(),
                ),
            ]));
        }

        UiNode::column(rows)
    }
}

/// MCP 解析警告。
#[derive(Debug, Clone, PartialEq)]
pub struct McpParsingWarning {
    /// 警告消息。
    pub message: String,
    /// 服务器名称。
    pub server_name: String,
}

impl McpParsingWarning {
    /// 创建。
    pub fn new(server: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            server_name: server.into(),
        }
    }
}

/// MCP 解析警告状态。
#[derive(Debug, Clone, PartialEq)]
pub struct McpParsingWarningsState {
    /// 警告列表。
    pub warnings: Vec<McpParsingWarning>,
}

impl McpParsingWarningsState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            warnings: Vec::new(),
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if self.warnings.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        for warning in &self.warnings {
            rows.push(UiNode::row(vec![
                UiNode::styled_text("⚠ ", TextStyle::color(TuiColor::Warning)),
                UiNode::styled_text(format!("[{}] ", warning.server_name), TextStyle::dim()),
                UiNode::styled_text(&warning.message, TextStyle::default()),
            ]));
        }
        UiNode::column(rows)
    }
}

impl Default for McpParsingWarningsState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_capabilities() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = McpCapabilitiesState::new("test-server");
        state
            .capabilities
            .push(McpCapability::new("tools", true, "Tool support"));
        state
            .capabilities
            .push(McpCapability::new("resources", false, "Resource support"));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("test-server"));
        assert!(output.contains("tools"));
    }

    #[test]
    fn mcp_reconnect() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = McpReconnectState::new("server", 3);
        state.start_reconnect();
        assert!(state.reconnecting);
        state.record_failure("timeout");
        assert!(state.error.is_some());
    }

    #[test]
    fn mcp_parsing_warnings() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = McpParsingWarningsState::new();
        state
            .warnings
            .push(McpParsingWarning::new("server1", "Invalid schema"));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Invalid schema"));
    }

    #[test]
    fn mcp_server_type() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(McpServerType::Stdio.label(), "Stdio");
        assert_eq!(McpServerType::Remote.label(), "Remote");
    }
}
