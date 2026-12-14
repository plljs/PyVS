//! MCP 服务器菜单组件。
//!
//! 提供 MCP 服务器管理的各类菜单和对话框。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// MCP 服务器类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServerType {
    /// Stdio 类型。
    Stdio,
    /// 远程类型。
    Remote,
    /// Agent 类型。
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

    /// 返回指定语言的标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            McpServerType::Stdio => "tui.mcp.type.stdio",
            McpServerType::Remote => "tui.mcp.type.remote",
            McpServerType::Agent => "tui.mcp.type.agent",
        };
        I18nCatalog::builtin().t(locale, key)
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            McpServerType::Stdio => "⌨",
            McpServerType::Remote => "🌐",
            McpServerType::Agent => "🤖",
        }
    }
}

/// MCP 服务器连接状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpConnectionStatus {
    /// 已连接。
    Connected,
    /// 连接中。
    Connecting,
    /// 需要认证。
    NeedsAuth,
    /// 断开连接。
    Disconnected,
    /// 错误。
    Error,
    /// 禁用。
    Disabled,
}

impl McpConnectionStatus {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            McpConnectionStatus::Connected => TuiColor::Success,
            McpConnectionStatus::Connecting => TuiColor::Suggestion,
            McpConnectionStatus::NeedsAuth => TuiColor::Warning,
            McpConnectionStatus::Disconnected => TuiColor::Dim,
            McpConnectionStatus::Error => TuiColor::Error,
            McpConnectionStatus::Disabled => TuiColor::Dim,
        }
    }

    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            McpConnectionStatus::Connected => "Connected",
            McpConnectionStatus::Connecting => "Connecting...",
            McpConnectionStatus::NeedsAuth => "Needs Auth",
            McpConnectionStatus::Disconnected => "Disconnected",
            McpConnectionStatus::Error => "Error",
            McpConnectionStatus::Disabled => "Disabled",
        }
    }

    /// 返回指定语言的标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            McpConnectionStatus::Connected => "tui.mcp.status.connected",
            McpConnectionStatus::Connecting => "tui.mcp.status.connecting",
            McpConnectionStatus::NeedsAuth => "tui.mcp.status.needsAuth",
            McpConnectionStatus::Disconnected => "tui.mcp.status.disconnected",
            McpConnectionStatus::Error => "tui.mcp.status.error",
            McpConnectionStatus::Disabled => "tui.mcp.status.disabled",
        };
        I18nCatalog::builtin().t(locale, key)
    }
}

/// MCP 服务器信息。
#[derive(Debug, Clone, PartialEq)]
pub struct McpServerInfo {
    /// 服务器名称。
    pub name: String,
    /// 服务器类型。
    pub server_type: McpServerType,
    /// 连接状态。
    pub status: McpConnectionStatus,
    /// 工具数量。
    pub tools_count: usize,
    /// 命令数量。
    pub commands_count: usize,
    /// 是否启用。
    pub enabled: bool,
    /// 错误消息。
    pub error: Option<String>,
}

impl McpServerInfo {
    /// 创建。
    pub fn new(name: impl Into<String>, server_type: McpServerType) -> Self {
        Self {
            name: name.into(),
            server_type,
            status: McpConnectionStatus::Disconnected,
            tools_count: 0,
            commands_count: 0,
            enabled: true,
            error: None,
        }
    }
}

/// MCP 服务器菜单操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServerMenuAction {
    /// 查看工具。
    ViewTools,
    /// 重新连接。
    Reconnect,
    /// 切换启用状态。
    ToggleEnabled,
    /// 查看提示。
    ViewPrompts,
    /// 查看详情。
    ViewDetails,
    /// 返回。
    Back,
}

impl McpServerMenuAction {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            McpServerMenuAction::ViewTools => "View Tools",
            McpServerMenuAction::Reconnect => "Reconnect",
            McpServerMenuAction::ToggleEnabled => "Toggle Enabled",
            McpServerMenuAction::ViewPrompts => "View Prompts",
            McpServerMenuAction::ViewDetails => "View Details",
            McpServerMenuAction::Back => "Back",
        }
    }

    /// 返回指定语言的标签。
    pub fn label_for_locale(self, locale: Locale) -> String {
        let key = match self {
            McpServerMenuAction::ViewTools => "tui.mcp.action.viewTools",
            McpServerMenuAction::Reconnect => "tui.mcp.action.reconnect",
            McpServerMenuAction::ToggleEnabled => "tui.mcp.action.toggleEnabled",
            McpServerMenuAction::ViewPrompts => "tui.mcp.action.viewPrompts",
            McpServerMenuAction::ViewDetails => "tui.mcp.action.viewDetails",
            McpServerMenuAction::Back => "tui.mcp.action.back",
        };
        I18nCatalog::builtin().t(locale, key)
    }
}

/// Stdio 服务器菜单状态。
#[derive(Debug, Clone, PartialEq)]
pub struct StdioServerMenuState {
    /// 服务器信息。
    pub server: McpServerInfo,
    /// 可用操作。
    pub actions: Vec<McpServerMenuAction>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
    /// 是否正在重连。
    pub reconnecting: bool,
}

impl StdioServerMenuState {
    /// 创建。
    pub fn new(server: McpServerInfo) -> Self {
        let mut actions = Vec::new();
        if server.enabled && server.tools_count > 0 {
            actions.push(McpServerMenuAction::ViewTools);
        }
        if server.enabled {
            actions.push(McpServerMenuAction::Reconnect);
        }
        actions.push(McpServerMenuAction::ToggleEnabled);
        actions.push(McpServerMenuAction::Back);

        Self {
            server,
            actions,
            cursor: 0,
            open: false,
            reconnecting: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                format!("{} ", self.server.server_type.icon()),
                TextStyle::default(),
            ),
            UiNode::styled_text(&self.server.name, TextStyle::bold()),
            UiNode::styled_text(
                format!(" [{}]", self.server.status.label_for_locale(locale)),
                TextStyle::color(self.server.status.color()),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        if self.reconnecting {
            rows.push(UiNode::styled_text(
                I18nCatalog::builtin().t(locale, "tui.mcp.reconnect.inline"),
                TextStyle::color(TuiColor::Suggestion),
            ));
            return UiNode::column(rows);
        }

        for (i, action) in self.actions.iter().enumerate() {
            let selected = i == self.cursor;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(action.label_for_locale(locale), style),
            ]));
        }

        if let Some(ref err) = self.server.error {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                I18nCatalog::builtin().t_with_params(
                    locale,
                    "tui.mcp.errorLine",
                    &[("error", err.as_str())],
                ),
                TextStyle::color(TuiColor::Error),
            ));
        }

        UiNode::column(rows)
    }
}

/// 远程服务器菜单状态。
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteServerMenuState {
    /// 服务器信息。
    pub server: McpServerInfo,
    /// URL。
    pub url: String,
    /// 可用操作。
    pub actions: Vec<McpServerMenuAction>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

impl RemoteServerMenuState {
    /// 创建。
    pub fn new(server: McpServerInfo, url: impl Into<String>) -> Self {
        let mut actions = vec![
            McpServerMenuAction::ViewTools,
            McpServerMenuAction::Reconnect,
            McpServerMenuAction::ToggleEnabled,
            McpServerMenuAction::Back,
        ];
        if !server.enabled {
            actions.retain(|a| {
                *a != McpServerMenuAction::ViewTools && *a != McpServerMenuAction::Reconnect
            });
        }

        Self {
            server,
            url: url.into(),
            actions,
            cursor: 0,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::row(vec![
            UiNode::styled_text("🌐 ", TextStyle::default()),
            UiNode::styled_text(&self.server.name, TextStyle::bold()),
            UiNode::styled_text(
                format!(" [{}]", self.server.status.label_for_locale(locale)),
                TextStyle::color(self.server.status.color()),
            ),
        ]));
        rows.push(UiNode::styled_text(
            I18nCatalog::builtin().t_with_params(
                locale,
                "tui.mcp.urlLine",
                &[("url", self.url.as_str())],
            ),
            TextStyle::dim(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, action) in self.actions.iter().enumerate() {
            let selected = i == self.cursor;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(action.label_for_locale(locale), style),
            ]));
        }

        UiNode::column(rows)
    }
}

/// Agent 服务器菜单状态。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentServerMenuState {
    /// 服务器信息。
    pub server: McpServerInfo,
    /// Agent 描述。
    pub description: Option<String>,
    /// 可用操作。
    pub actions: Vec<McpServerMenuAction>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

impl AgentServerMenuState {
    /// 创建。
    pub fn new(server: McpServerInfo) -> Self {
        Self {
            server,
            description: None,
            actions: vec![
                McpServerMenuAction::ViewTools,
                McpServerMenuAction::ViewPrompts,
                McpServerMenuAction::ToggleEnabled,
                McpServerMenuAction::Back,
            ],
            cursor: 0,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::row(vec![
            UiNode::styled_text("🤖 ", TextStyle::default()),
            UiNode::styled_text(&self.server.name, TextStyle::bold()),
            UiNode::styled_text(
                format!(" [{}]", self.server.status.label_for_locale(locale)),
                TextStyle::color(self.server.status.color()),
            ),
        ]));

        if let Some(ref desc) = self.description {
            rows.push(UiNode::styled_text(format!("  {desc}"), TextStyle::dim()));
        }

        rows.push(UiNode::styled_text(
            I18nCatalog::builtin().t_with_params(
                locale,
                "tui.mcp.toolsCommandsLine",
                &[
                    ("tools", &self.server.tools_count.to_string()),
                    ("commands", &self.server.commands_count.to_string()),
                ],
            ),
            TextStyle::dim(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, action) in self.actions.iter().enumerate() {
            let selected = i == self.cursor;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(action.label_for_locale(locale), style),
            ]));
        }

        UiNode::column(rows)
    }
}

/// MCP 服务器审批对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ServerApprovalDialogState {
    /// 服务器名称。
    pub server_name: String,
    /// 服务器类型。
    pub server_type: McpServerType,
    /// 是否打开。
    pub open: bool,
    /// 选中的选项（0=允许，1=拒绝）。
    pub cursor: usize,
}

impl ServerApprovalDialogState {
    /// 创建。
    pub fn new(server_name: impl Into<String>, server_type: McpServerType) -> Self {
        Self {
            server_name: server_name.into(),
            server_type,
            open: false,
            cursor: 0,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let catalog = I18nCatalog::builtin();
        UiNode::column(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.mcp.approval.title"),
                TextStyle::bold(),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(
                catalog.t_with_params(
                    locale,
                    "tui.mcp.approval.prompt",
                    &[
                        ("name", self.server_name.as_str()),
                        ("type", &self.server_type.label_for_locale(locale)),
                    ],
                ),
                TextStyle::default(),
            ),
            UiNode::EmptyLine,
            UiNode::row(vec![
                UiNode::styled_text(
                    if self.cursor == 0 { "> " } else { "  " },
                    if self.cursor == 0 {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    },
                ),
                UiNode::styled_text(
                    catalog.t(locale, "tui.mcp.approval.allow"),
                    if self.cursor == 0 {
                        TextStyle::color(TuiColor::Success)
                    } else {
                        TextStyle::default()
                    },
                ),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(
                    if self.cursor == 1 { "> " } else { "  " },
                    if self.cursor == 1 {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    },
                ),
                UiNode::styled_text(
                    catalog.t(locale, "tui.mcp.approval.deny"),
                    if self.cursor == 1 {
                        TextStyle::color(TuiColor::Error)
                    } else {
                        TextStyle::default()
                    },
                ),
            ]),
        ])
    }
}

/// MCP 服务器多选对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ServerMultiselectDialogState {
    /// 服务器列表。
    pub servers: Vec<McpServerInfo>,
    /// 选中状态。
    pub selected: Vec<bool>,
    /// 当前光标。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

impl ServerMultiselectDialogState {
    /// 创建。
    pub fn new(servers: Vec<McpServerInfo>) -> Self {
        let len = servers.len();
        Self {
            servers,
            selected: vec![false; len],
            cursor: 0,
            open: false,
        }
    }

    /// 切换选中。
    pub fn toggle(&mut self) {
        if self.cursor < self.selected.len() {
            self.selected[self.cursor] = !self.selected[self.cursor];
        }
    }

    /// 获取选中的服务器名称。
    pub fn chosen(&self) -> Vec<&str> {
        self.servers
            .iter()
            .zip(self.selected.iter())
            .filter(|(_, s)| **s)
            .map(|(srv, _)| srv.name.as_str())
            .collect()
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            I18nCatalog::builtin().t(locale, "tui.mcp.multiselect.title"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, server) in self.servers.iter().enumerate() {
            let selected = i == self.cursor;
            let checked = self.selected[i];
            let prefix = if selected { "> " } else { "  " };
            let checkbox = if checked { "[x]" } else { "[ ]" };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(
                    checkbox,
                    if checked {
                        TextStyle::color(TuiColor::Success)
                    } else {
                        TextStyle::dim()
                    },
                ),
                UiNode::styled_text(" ", TextStyle::default()),
                UiNode::styled_text(
                    format!("{} ", server.server_type.icon()),
                    TextStyle::default(),
                ),
                UiNode::styled_text(&server.name, style),
                UiNode::styled_text(
                    format!(" [{}]", server.status.label_for_locale(locale)),
                    TextStyle::color(server.status.color()),
                ),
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
    /// 错误消息。
    pub error: Option<String>,
    /// 是否打开。
    pub open: bool,
}

impl McpReconnectState {
    /// 创建。
    pub fn new(server_name: impl Into<String>) -> Self {
        Self {
            server_name: server_name.into(),
            reconnecting: true,
            error: None,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            catalog.t_with_params(
                locale,
                "tui.mcp.reconnect.title",
                &[("name", self.server_name.as_str())],
            ),
            TextStyle::bold(),
        ));

        if self.reconnecting {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.mcp.reconnect.pleaseWait"),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        if let Some(ref err) = self.error {
            rows.push(UiNode::styled_text(
                catalog.t_with_params(locale, "tui.mcp.errorLine", &[("error", err.as_str())]),
                TextStyle::color(TuiColor::Error),
            ));
        }

        UiNode::column(rows)
    }
}

/// MCP 工具列表视图状态。
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolListViewState {
    /// 工具列表。
    pub tools: Vec<McpToolInfo>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
    /// 服务器名称。
    pub server_name: String,
}

/// MCP 工具信息。
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolInfo {
    /// 工具名称。
    pub name: String,
    /// 描述。
    pub description: Option<String>,
    /// 是否启用。
    pub enabled: bool,
}

impl McpToolInfo {
    /// 创建。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            enabled: true,
        }
    }
}

impl McpToolListViewState {
    /// 创建。
    pub fn new(server_name: impl Into<String>) -> Self {
        Self {
            tools: Vec::new(),
            cursor: 0,
            open: false,
            server_name: server_name.into(),
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.mcp.toolList.title"),
                TextStyle::bold(),
            ),
            UiNode::styled_text(&self.server_name, TextStyle::default()),
            UiNode::styled_text(
                catalog.t_with_params(
                    locale,
                    "tui.mcp.toolList.count",
                    &[("count", &self.tools.len().to_string())],
                ),
                TextStyle::dim(),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        if self.tools.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.mcp.toolList.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, tool) in self.tools.iter().enumerate() {
                let selected = i == self.cursor;
                let prefix = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };
                let status = if tool.enabled { "●" } else { "○" };
                let status_color = if tool.enabled {
                    TuiColor::Success
                } else {
                    TuiColor::Dim
                };

                rows.push(UiNode::row(vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(status, TextStyle::color(status_color)),
                    UiNode::styled_text(" ", TextStyle::default()),
                    UiNode::styled_text(&tool.name, style),
                ]));

                if let Some(ref desc) = tool.description {
                    rows.push(UiNode::styled_text(format!("    {desc}"), TextStyle::dim()));
                }
            }
        }

        UiNode::column(rows)
    }
}

/// MCP 工具详情视图状态。
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolDetailViewState {
    /// 工具信息。
    pub tool: Option<McpToolInfo>,
    /// 参数列表。
    pub params: Vec<McpToolParamInfo>,
    /// 是否打开。
    pub open: bool,
}

/// MCP 工具参数信息。
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolParamInfo {
    /// 参数名称。
    pub name: String,
    /// 参数类型。
    pub param_type: String,
    /// 是否必需。
    pub required: bool,
    /// 描述。
    pub description: Option<String>,
}

impl McpToolDetailViewState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            tool: None,
            params: Vec::new(),
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let catalog = I18nCatalog::builtin();
        let tool = match &self.tool {
            Some(t) => t,
            None => {
                return UiNode::styled_text(
                    catalog.t(locale, "tui.mcp.toolDetail.none"),
                    TextStyle::dim(),
                );
            }
        };

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(&tool.name, TextStyle::bold()));

        if let Some(ref desc) = tool.description {
            rows.push(UiNode::styled_text(desc, TextStyle::default()));
        }
        rows.push(UiNode::EmptyLine);

        if !self.params.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.mcp.toolDetail.parameters"),
                TextStyle::bold(),
            ));
            for param in &self.params {
                let required = if param.required {
                    catalog.t(locale, "tui.mcp.toolDetail.required")
                } else {
                    String::new()
                };
                rows.push(UiNode::row(vec![
                    UiNode::styled_text("  ", TextStyle::default()),
                    UiNode::styled_text(&param.name, TextStyle::color(TuiColor::Suggestion)),
                    UiNode::styled_text(
                        format!(": {}{required}", param.param_type),
                        TextStyle::dim(),
                    ),
                ]));
                if let Some(ref desc) = param.description {
                    rows.push(UiNode::styled_text(format!("    {desc}"), TextStyle::dim()));
                }
            }
        }

        UiNode::column(rows)
    }
}

impl Default for McpToolDetailViewState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_type_display() {
        assert_eq!(McpServerType::Stdio.label(), "Stdio");
        assert_eq!(McpServerType::Remote.icon(), "🌐");
    }

    #[test]
    fn connection_status() {
        assert_eq!(McpConnectionStatus::Connected.label(), "Connected");
        assert_eq!(McpConnectionStatus::Error.color(), TuiColor::Error);
    }

    #[test]
    fn stdio_server_menu() {
        let server = McpServerInfo::new("test-server", McpServerType::Stdio);
        let state = StdioServerMenuState::new(server);
        assert!(!state.actions.is_empty());
    }

    #[test]
    fn server_approval_dialog() {
        let state = ServerApprovalDialogState::new("my-server", McpServerType::Remote);
        assert_eq!(state.server_name, "my-server");
    }

    #[test]
    fn multiselect_dialog() {
        let servers = vec![
            McpServerInfo::new("s1", McpServerType::Stdio),
            McpServerInfo::new("s2", McpServerType::Remote),
        ];
        let mut state = ServerMultiselectDialogState::new(servers);
        state.toggle();
        assert_eq!(state.chosen(), vec!["s1"]);
    }

    #[test]
    fn tool_list_view() {
        let mut state = McpToolListViewState::new("test-server");
        state.tools.push(McpToolInfo::new("tool1"));
        state.tools.push(McpToolInfo::new("tool2"));
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("tool1"));
    }

    #[test]
    fn reconnect_state() {
        let mut state = McpReconnectState::new("test-server");
        state.open = true;
        assert!(state.reconnecting);
    }
}
