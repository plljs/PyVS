//! MCP 管理屏幕。
//!
//! 本模块对齐 TS MCP 管理页面，提供 MCP 服务器和工具管理。

use crate::mcp::{McpServer, McpViewState};
use crate::{KeyCode, KeyEvent, UiNode};

/// MCP 管理屏幕状态。
///
/// 包装 `McpViewState` 并添加屏幕级元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpManagementState {
    /// MCP 视图状态。
    pub view: McpViewState,
    /// 是否显示详情面板。
    pub show_detail_panel: bool,
}

impl McpManagementState {
    /// 创建 MCP 管理屏幕。
    pub fn new(servers: Vec<McpServer>) -> Self {
        Self {
            view: McpViewState::new(servers),
            show_detail_panel: false,
        }
    }

    /// 示例数据。
    pub fn sample() -> Self {
        Self::new(vec![
            McpServer::new("filesystem", crate::mcp::McpServerStatus::Connected)
                .with_command("npx mcp-filesystem")
                .with_tools(vec![
                    crate::mcp::McpTool::new("read_file", "Read a file", "filesystem")
                        .with_parameters(vec![
                            crate::mcp::McpToolParam::new("path", "string", true)
                                .with_description("File path"),
                        ]),
                    crate::mcp::McpTool::new("write_file", "Write a file", "filesystem"),
                ]),
            McpServer::new("github", crate::mcp::McpServerStatus::Connected).with_tools(vec![
                crate::mcp::McpTool::new("create_issue", "Create an issue", "github"),
            ]),
            McpServer::new("broken", crate::mcp::McpServerStatus::Error),
        ])
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Up => self.view.move_up(),
            KeyCode::Down => self.view.move_down(),
            KeyCode::Enter | KeyCode::Right => {
                if self.view.selected_tool.is_some() {
                    // 已经在工具层，不做事
                } else {
                    self.view.enter_tools();
                }
            }
            KeyCode::Left | KeyCode::Escape => {
                if self.view.selected_tool.is_some() {
                    self.view.exit_tools();
                }
            }
            KeyCode::Char('d') => {
                self.show_detail_panel = !self.show_detail_panel;
                self.view.show_detail = self.show_detail_panel;
            }
            _ => {}
        }
    }

    /// 渲染 MCP 管理屏幕。
    pub fn render(&self) -> UiNode {
        self.view.render()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_management_render() {
        let state = McpManagementState::sample();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.view.render_for_locale(poem_i18n::Locale::En));
        assert!(output.contains("MCP Servers"));
        assert!(output.contains("filesystem"));
        assert!(output.contains("github"));
    }

    #[test]
    fn mcp_management_navigation() {
        let mut state = McpManagementState::sample();
        assert_eq!(state.view.selected_server, 0);

        state.apply_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(state.view.selected_server, 1);

        state.apply_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(state.view.selected_tool, Some(0));

        state.apply_key(&KeyEvent::plain(KeyCode::Left));
        assert_eq!(state.view.selected_tool, None);
    }

    #[test]
    fn mcp_management_detail_toggle() {
        let mut state = McpManagementState::sample();
        assert!(!state.show_detail_panel);
        state.apply_key(&KeyEvent::char('d'));
        assert!(state.show_detail_panel);
    }
}
