use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// MCP 服务器状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServerStatus {
    /// 已连接。
    Connected,
    /// 连接中。
    Connecting,
    /// 断开。
    Disconnected,
    /// 错误。
    Error,
}

impl McpServerStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            McpServerStatus::Connected => "connected",
            McpServerStatus::Connecting => "connecting",
            McpServerStatus::Disconnected => "disconnected",
            McpServerStatus::Error => "error",
        }
    }

    /// 返回指定语言的状态标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            McpServerStatus::Connected => "tui.mcp.status.connected",
            McpServerStatus::Connecting => "tui.mcp.status.connecting",
            McpServerStatus::Disconnected => "tui.mcp.status.disconnected",
            McpServerStatus::Error => "tui.mcp.status.error",
        };
        I18nCatalog::builtin().t(locale, key)
    }

    pub fn icon(self) -> &'static str {
        match self {
            McpServerStatus::Connected => "●",
            McpServerStatus::Connecting => "◌",
            McpServerStatus::Disconnected => "○",
            McpServerStatus::Error => "✗",
        }
    }

    pub fn color(self) -> TuiColor {
        match self {
            McpServerStatus::Connected => TuiColor::Success,
            McpServerStatus::Connecting => TuiColor::Warning,
            McpServerStatus::Disconnected => TuiColor::Dim,
            McpServerStatus::Error => TuiColor::Error,
        }
    }
}

/// MCP 工具参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolParam {
    /// 参数名。
    pub name: String,
    /// 参数类型。
    pub param_type: String,
    /// 是否必需。
    pub required: bool,
    /// 说明。
    pub description: Option<String>,
}

impl McpToolParam {
    /// 创建参数。
    pub fn new(name: impl Into<String>, param_type: impl Into<String>, required: bool) -> Self {
        Self {
            name: name.into(),
            param_type: param_type.into(),
            required,
            description: None,
        }
    }

    /// 设置说明。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }
}

/// MCP 工具。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    /// 工具名。
    pub name: String,
    /// 说明。
    pub description: String,
    /// 参数列表。
    pub parameters: Vec<McpToolParam>,
    /// 服务器名。
    pub server_name: String,
}

impl McpTool {
    /// 创建工具。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        server_name: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters: Vec::new(),
            server_name: server_name.into(),
        }
    }

    /// 设置参数。
    pub fn with_parameters(mut self, params: Vec<McpToolParam>) -> Self {
        self.parameters = params;
        self
    }

    /// 渲染工具列表项。
    pub fn render_list_item(&self, selected: bool) -> UiNode {
        self.render_list_item_for_locale(selected, get_language())
    }

    /// 按指定语言渲染工具列表项。
    pub fn render_list_item_for_locale(&self, selected: bool, _locale: Locale) -> UiNode {
        let pointer = if selected { "> " } else { "  " };
        let style = if selected {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::default()
        };
        UiNode::styled_text(
            format!("{pointer}{}: {}", self.name, self.description),
            style,
        )
    }

    /// 渲染工具详情。
    pub fn render_detail(&self) -> UiNode {
        self.render_detail_for_locale(get_language())
    }

    /// 按指定语言渲染工具详情。
    pub fn render_detail_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(&self.name, TextStyle::bold()));
        rows.push(UiNode::styled_text(&self.description, TextStyle::dim()));
        rows.push(UiNode::text(catalog.t_with_params(
            locale,
            "tui.mcp.tool.server",
            &[("server", self.server_name.as_str())],
        )));

        if !self.parameters.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.mcp.tool.parameters"),
                TextStyle::bold(),
            ));
            for param in &self.parameters {
                let required = if param.required { "*" } else { "" };
                let desc = param
                    .description
                    .as_deref()
                    .map(|d| format!(" - {d}"))
                    .unwrap_or_default();
                rows.push(UiNode::text(format!(
                    "  {}{} ({}){}{}",
                    param.name, required, param.param_type, desc, ""
                )));
            }
        }

        UiNode::column(rows)
    }
}

/// MCP 服务器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    /// 服务器名。
    pub name: String,
    /// 状态。
    pub status: McpServerStatus,
    /// 工具列表。
    pub tools: Vec<McpTool>,
    /// 错误信息。
    pub error: Option<String>,
    /// 命令。
    pub command: Option<String>,
}

impl McpServer {
    /// 创建服务器。
    pub fn new(name: impl Into<String>, status: McpServerStatus) -> Self {
        Self {
            name: name.into(),
            status,
            tools: Vec::new(),
            error: None,
            command: None,
        }
    }

    /// 设置工具。
    pub fn with_tools(mut self, tools: Vec<McpTool>) -> Self {
        self.tools = tools;
        self
    }

    /// 设置命令。
    pub fn with_command(mut self, command: impl Into<String>) -> Self {
        self.command = Some(command.into());
        self
    }

    /// 渲染服务器列表项。
    pub fn render_list_item(&self, selected: bool) -> UiNode {
        self.render_list_item_for_locale(selected, get_language())
    }

    /// 按指定语言渲染服务器列表项。
    pub fn render_list_item_for_locale(&self, selected: bool, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let pointer = if selected { "> " } else { "  " };
        let style = TextStyle::color(self.status.color());
        let tools = self.tools.len().to_string();
        UiNode::styled_text(
            format!(
                "{pointer}{} [{}] {}",
                self.name,
                self.status.label_for_locale(locale),
                catalog
                    .t_with_params(locale, "tui.mcp.server.tools", &[("count", tools.as_str())],),
            ),
            style,
        )
    }

    /// 渲染服务器详情。
    pub fn render_detail(&self) -> UiNode {
        self.render_detail_for_locale(get_language())
    }

    /// 按指定语言渲染服务器详情。
    pub fn render_detail_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.name, TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("[{}]", self.status.label_for_locale(locale)),
                TextStyle::color(self.status.color()),
            ),
        ]));

        if let Some(cmd) = &self.command {
            rows.push(UiNode::text(format!(
                "{} {cmd}",
                catalog.t(locale, "tui.mcp.server.command")
            )));
        }

        if let Some(err) = &self.error {
            rows.push(UiNode::styled_text(
                format!("{} {err}", catalog.t(locale, "tui.mcp.server.error")),
                TextStyle::color(TuiColor::Error),
            ));
        }

        if !self.tools.is_empty() {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.mcp.server.tools_title"),
                TextStyle::bold(),
            ));
            for tool in &self.tools {
                rows.push(tool.render_list_item_for_locale(false, locale));
            }
        }

        UiNode::column(rows)
    }
}

/// MCP 视图状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpViewState {
    /// 服务器列表。
    pub servers: Vec<McpServer>,
    /// 选中的服务器索引。
    pub selected_server: usize,
    /// 选中的工具索引。
    pub selected_tool: Option<usize>,
    /// 是否显示详情。
    pub show_detail: bool,
}

impl McpViewState {
    /// 创建 MCP 视图。
    pub fn new(servers: Vec<McpServer>) -> Self {
        Self {
            servers,
            selected_server: 0,
            selected_tool: None,
            show_detail: false,
        }
    }

    /// 返回当前服务器。
    pub fn current_server(&self) -> Option<&McpServer> {
        self.servers.get(self.selected_server)
    }

    /// 返回当前工具。
    pub fn current_tool(&self) -> Option<&McpTool> {
        let server = self.current_server()?;
        let tool_idx = self.selected_tool?;
        server.tools.get(tool_idx)
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if let Some(tool_idx) = self.selected_tool {
            let server = &self.servers[self.selected_server];
            if tool_idx + 1 < server.tools.len() {
                self.selected_tool = Some(tool_idx + 1);
            }
        } else if self.selected_server + 1 < self.servers.len() {
            self.selected_server += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if let Some(tool_idx) = self.selected_tool {
            if tool_idx > 0 {
                self.selected_tool = Some(tool_idx - 1);
            } else {
                self.selected_tool = None;
            }
        } else if self.selected_server > 0 {
            self.selected_server -= 1;
        }
    }

    /// 进入工具列表。
    pub fn enter_tools(&mut self) {
        if let Some(server) = self.current_server()
            && !server.tools.is_empty()
        {
            self.selected_tool = Some(0);
        }
    }

    /// 退出工具列表。
    pub fn exit_tools(&mut self) {
        self.selected_tool = None;
    }

    /// 渲染 MCP 视图。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染 MCP 视图。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::styled_text(
            catalog.t(locale, "tui.mcp.title"),
            TextStyle::bold(),
        )];
        rows.push(UiNode::EmptyLine);

        for (i, server) in self.servers.iter().enumerate() {
            let is_selected = i == self.selected_server && self.selected_tool.is_none();
            rows.push(server.render_list_item_for_locale(is_selected, locale));

            if i == self.selected_server {
                for (j, tool) in server.tools.iter().enumerate() {
                    let tool_selected = i == self.selected_server && self.selected_tool == Some(j);
                    rows.push(
                        UiNode::row(vec![
                            UiNode::text("  "),
                            tool.render_list_item_for_locale(tool_selected, locale),
                        ])
                        .with_padding_left(2),
                    );
                }
            }
        }

        if self.selected_tool.is_some() {
            if let Some(tool) = self.current_tool() {
                rows.push(UiNode::EmptyLine);
                rows.push(tool.render_detail_for_locale(locale));
            }
        } else if self.show_detail
            && let Some(server) = self.current_server()
        {
            rows.push(UiNode::EmptyLine);
            rows.push(server.render_detail_for_locale(locale));
        }

        UiNode::column(rows)
    }
}

/// 渲染 MCP 服务器摘要。
pub fn mcp_summary(servers: &[McpServer]) -> UiNode {
    mcp_summary_for_locale(servers, get_language())
}

/// 按指定语言渲染 MCP 服务器摘要。
pub fn mcp_summary_for_locale(servers: &[McpServer], locale: Locale) -> UiNode {
    let catalog = I18nCatalog::builtin();
    let total = servers.len().to_string();
    let connected = servers
        .iter()
        .filter(|s| s.status == McpServerStatus::Connected)
        .count()
        .to_string();
    let total_tools = servers
        .iter()
        .map(|s| s.tools.len())
        .sum::<usize>()
        .to_string();

    UiNode::row(vec![
        UiNode::styled_text(
            catalog.t(locale, "tui.mcp.summary.title"),
            TextStyle::bold(),
        ),
        UiNode::text(catalog.t_with_params(
            locale,
            "tui.mcp.summary.servers",
            &[("connected", connected.as_str()), ("total", total.as_str())],
        )),
        UiNode::styled_text(
            catalog.t_with_params(
                locale,
                "tui.mcp.summary.tools",
                &[("count", total_tools.as_str())],
            ),
            TextStyle::dim(),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_servers() -> Vec<McpServer> {
        let mut broken = McpServer::new("broken", McpServerStatus::Error)
            .with_command("npx broken-server")
            .with_tools(vec![McpTool::new(
                "repair",
                "Repair a connection",
                "broken",
            )]);
        broken.error = Some("Connection failed".to_string());

        vec![
            McpServer::new("filesystem", McpServerStatus::Connected)
                .with_command("npx mcp-filesystem")
                .with_tools(vec![
                    McpTool::new("read_file", "Read a file", "filesystem").with_parameters(vec![
                        McpToolParam::new("path", "string", true).with_description("File path"),
                    ]),
                    McpTool::new("write_file", "Write a file", "filesystem"),
                ]),
            McpServer::new("github", McpServerStatus::Connected).with_tools(vec![McpTool::new(
                "create_issue",
                "Create an issue",
                "github",
            )]),
            broken,
        ]
    }

    #[test]
    fn mcp_server_status_display() {
        assert_eq!(McpServerStatus::Connected.as_str(), "connected");
        assert_eq!(McpServerStatus::Connected.icon(), "●");
        assert_eq!(
            McpServerStatus::Connected.label_for_locale(Locale::En),
            "connected"
        );
        assert_eq!(
            McpServerStatus::Connected.label_for_locale(Locale::Zh),
            "已连接"
        );
    }

    #[test]
    fn mcp_tool_list_item_preserves_data() {
        let tool = McpTool::new("read_file", "Read a file from disk", "fs");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&tool.render_list_item_for_locale(false, Locale::En));
        assert!(english.contains("read_file"));
        assert!(english.contains("Read a file from disk"));

        let chinese = renderer.render(&tool.render_list_item_for_locale(false, Locale::Zh));
        assert!(chinese.contains("read_file"));
        assert!(chinese.contains("Read a file from disk"));
    }

    #[test]
    fn mcp_tool_detail_localizes_labels() {
        let tool = McpTool::new("read_file", "Read a file", "fs").with_parameters(vec![
            McpToolParam::new("path", "string", true).with_description("File path"),
            McpToolParam::new("encoding", "string", false),
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&tool.render_detail_for_locale(Locale::En));
        assert!(english.contains("read_file"));
        assert!(english.contains("Read a file"));
        assert!(english.contains("server: fs"));
        assert!(english.contains("Parameters"));
        assert!(english.contains("path*"));

        let chinese = renderer.render(&tool.render_detail_for_locale(Locale::Zh));
        assert!(chinese.contains("read_file"));
        assert!(chinese.contains("Read a file"));
        assert!(chinese.contains("服务器：fs"));
        assert!(chinese.contains("参数"));
        assert!(chinese.contains("path*"));
    }

    #[test]
    fn mcp_server_list_item_localizes_status_and_count() {
        let server = McpServer::new("fs", McpServerStatus::Connected)
            .with_tools(vec![McpTool::new("read_file", "Read a file", "fs")]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&server.render_list_item_for_locale(false, Locale::En));
        assert!(english.contains("fs"));
        assert!(english.contains("[connected]"));
        assert!(english.contains("tools: 1"));

        let chinese = renderer.render(&server.render_list_item_for_locale(false, Locale::Zh));
        assert!(chinese.contains("fs"));
        assert!(chinese.contains("[已连接]"));
        assert!(chinese.contains("工具：1"));
    }

    #[test]
    fn mcp_server_detail_localizes_chrome() {
        let mut server = McpServer::new("broken", McpServerStatus::Error)
            .with_command("npx broken-server")
            .with_tools(vec![McpTool::new(
                "repair",
                "Repair a connection",
                "broken",
            )]);
        server.error = Some("Connection failed".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&server.render_detail_for_locale(Locale::En));
        assert!(english.contains("broken"));
        assert!(english.contains("[error]"));
        assert!(english.contains("command: npx broken-server"));
        assert!(english.contains("error: Connection failed"));
        assert!(english.contains("Tools"));
        assert!(english.contains("repair"));

        let chinese = renderer.render(&server.render_detail_for_locale(Locale::Zh));
        assert!(chinese.contains("broken"));
        assert!(chinese.contains("[错误]"));
        assert!(chinese.contains("命令： npx broken-server"));
        assert!(chinese.contains("错误： Connection failed"));
        assert!(chinese.contains("工具"));
        assert!(chinese.contains("repair"));
    }

    #[test]
    fn mcp_view_navigation() {
        let mut view = McpViewState::new(sample_servers());
        assert_eq!(view.selected_server, 0);
        view.move_down();
        assert_eq!(view.selected_server, 1);
        view.enter_tools();
        assert_eq!(view.selected_tool, Some(0));
        view.exit_tools();
        assert_eq!(view.selected_tool, None);
    }

    #[test]
    fn mcp_view_render_localized() {
        let view = McpViewState::new(sample_servers());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&view.render_for_locale(Locale::En));
        assert!(english.contains("MCP Servers"));
        assert!(english.contains("filesystem"));
        assert!(english.contains("github"));
        assert!(english.contains("[connected]"));

        let chinese = renderer.render(&view.render_for_locale(Locale::Zh));
        assert!(chinese.contains("MCP 服务器"));
        assert!(chinese.contains("filesystem"));
        assert!(chinese.contains("github"));
        assert!(chinese.contains("[已连接]"));
    }

    #[test]
    fn mcp_summary_localized() {
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&mcp_summary_for_locale(&sample_servers(), Locale::En));
        assert!(english.contains("MCP:"));
        assert!(english.contains("2/3 servers"));
        assert!(english.contains("4 tools"));

        let chinese = renderer.render(&mcp_summary_for_locale(&sample_servers(), Locale::Zh));
        assert!(chinese.contains("MCP："));
        assert!(chinese.contains("2/3 个服务器"));
        assert!(chinese.contains("4 个工具"));
    }
}
