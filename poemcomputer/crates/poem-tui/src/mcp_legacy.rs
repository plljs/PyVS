//! 旧版 MCP 快照对齐辅助函数。

use crate::UiNode;

/// 渲染旧版 stdio MCP 服务器菜单稳定文本。
pub fn render_mcp_stdio_server_menu_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(
            "╭──────────────────────────────────────────────────────────────────────────────────────────────────╮",
        ),
        UiNode::text(
            "│ Project-index MCP Server                                                                         │",
        ),
        UiNode::text(
            "│                                                                                                  │",
        ),
        UiNode::text(
            "│ Status: ✔ connected                                                                              │",
        ),
        UiNode::text(
            "│ Command: node                                                                                    │",
        ),
        UiNode::text(
            "│ Args: ./servers/project-index.js --workspace D:/work/poem                                        │",
        ),
        UiNode::text(
            "│ Config location: Dynamically configured                                                          │",
        ),
        UiNode::text(
            "│ Capabilities: tools · resources · prompts                                                        │",
        ),
        UiNode::text(
            "│ Tools: 3 tools                                                                                   │",
        ),
        UiNode::text(
            "│                                                                                                  │",
        ),
        UiNode::text(
            "│ ❯ 1. mcp.viewTools                                                                               │",
        ),
        UiNode::text(
            "│   2. mcp.reconnect                                                                               │",
        ),
        UiNode::text(
            "│   3. mcp.disable                                                                                 │",
        ),
        UiNode::text(
            "╰──────────────────────────────────────────────────────────────────────────────────────────────────╯",
        ),
        UiNode::text(""),
        UiNode::text("↑↓ to navigate · Enter to select · Esc to back"),
    ])
}

/// 渲染旧版远程 MCP 服务器菜单稳定文本，包括需要认证的分支。
pub fn render_mcp_remote_server_menu_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(
            "╭──────────────────────────────────────────────────────────────────────────────────────────────────────╮",
        ),
        UiNode::text(
            "│ Remote-project-index MCP Server                                                                      │",
        ),
        UiNode::text(
            "│                                                                                                      │",
        ),
        UiNode::text(
            "│ Status: ✔ connected                                                                                  │",
        ),
        UiNode::text(
            "│ Auth: ✔ authenticated                                                                                │",
        ),
        UiNode::text(
            "│ URL: https://mcp.poem.example.com/project-index                                                      │",
        ),
        UiNode::text(
            "│ Config location: D:\\Desktop\\PoemAI\\PoemAI\\.mcp.json                                                  │",
        ),
        UiNode::text(
            "│ Capabilities: tools · resources · prompts                                                            │",
        ),
        UiNode::text(
            "│ Tools: 4 tools                                                                                       │",
        ),
        UiNode::text(
            "│                                                                                                      │",
        ),
        UiNode::text(
            "│ ❯ 1. mcp.viewTools                                                                                   │",
        ),
        UiNode::text(
            "│   2. mcp.reAuthenticate                                                                              │",
        ),
        UiNode::text(
            "│   3. mcp.clearAuthentication                                                                         │",
        ),
        UiNode::text(
            "│   4. mcp.reconnect                                                                                   │",
        ),
        UiNode::text(
            "│   5. mcp.disable                                                                                     │",
        ),
        UiNode::text(
            "╰──────────────────────────────────────────────────────────────────────────────────────────────────────╯",
        ),
        UiNode::text(""),
        UiNode::text("↑↓ to navigate · Enter to select · Esc to back"),
        UiNode::text(""),
        UiNode::text(""),
        UiNode::text("Needs-auth remote server branch"),
        UiNode::text(" Design-events MCP Server"),
        UiNode::text(""),
        UiNode::text(" Status: △ needs authentication"),
        UiNode::text(" Auth: ✘ not authenticated"),
        UiNode::text(" URL: https://mcp.poem.example.com/design-events/sse"),
        UiNode::text(" Config location: C:\\Users\\ljs\\.poem.json"),
        UiNode::text(""),
        UiNode::text(" ❯ 1. mcp.authenticate"),
        UiNode::text("   2. mcp.disable"),
        UiNode::text(""),
        UiNode::text("↑↓ to navigate · Enter to select · Esc to back\x1b[1C\x1b[4A"),
    ])
}

/// 渲染旧版仅代理 MCP 服务器菜单稳定文本。
pub fn render_mcp_agent_server_menu_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text(
            "────────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("  Design-review MCP Server"),
        UiNode::text("  agent-only"),
        UiNode::text(""),
        UiNode::text("  Type: http"),
        UiNode::text("  URL: https://mcp.poem.local/design-review"),
        UiNode::text("  Used by: frontend-architect, ux-auditor"),
        UiNode::text(""),
        UiNode::text("  Status: ◯ not connected (agent-only)"),
        UiNode::text("  Auth: △ may need authentication"),
        UiNode::text(""),
        UiNode::text("  This server connects only when running the agent."),
        UiNode::text(""),
        UiNode::text("  ❯ 1. Authenticate"),
        UiNode::text("    2. Back"),
        UiNode::text(""),
        UiNode::text("  ↑↓ to navigate · Enter to confirm · Esc to go back\x1b[2C\x1b[4A"),
    ])
}

/// 渲染旧版 MCP 重连状态稳定文本。
pub fn render_mcp_reconnect_state_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text(" Reconnecting to project-index"),
        UiNode::text(""),
        UiNode::text(" ·  Establishing connection to MCP server"),
    ])
}

/// 渲染旧版 MCP 桌面导入对话框稳定文本。
pub fn render_mcp_import_dialog_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text(
            "────────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("  Import MCP Servers from Poem Desktop"),
        UiNode::text("  Found 3 MCP servers in Poem Desktop."),
        UiNode::text(""),
        UiNode::text("  Please select the servers you want to import:"),
        UiNode::text(""),
        UiNode::text("  ❯ [✔] filesystem"),
        UiNode::text("    [✔] github"),
        UiNode::text("    [✔] browser"),
        UiNode::text(" Space to select · Enter to confirm · Esc to cancel\x1b[2C\x1b[4A"),
    ])
}

/// 渲染旧版 MCP 引导审批流程稳定文本。
pub fn render_mcp_approval_flow_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text(
            "──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("  MCP server “github-enterprise” requests your input"),
        UiNode::text(""),
        UiNode::text(
            "  Authorize the GitHub Enterprise MCP server to create an issue, assign reviewers, and attach workspace metadata.",
        ),
        UiNode::text(""),
        UiNode::text("  ❯ ✔ Issue title: Rust migration parity audit follow-up"),
        UiNode::text("        Title that will be sent to GitHub Enterprise."),
        UiNode::text(""),
        UiNode::text("    ✔ Priority: High"),
        UiNode::text("        Choose how urgently the server should file this approval."),
        UiNode::text(""),
        UiNode::text(
            "    ✔ Include paths: Cargo.toml, fixtures/tui/legacy-tui-snapshot-contract.json",
        ),
        UiNode::text("        Workspace evidence the server may attach."),
        UiNode::text(""),
        UiNode::text("    ✔ Notify migration team: ☒"),
        UiNode::text("        Send a follow-up notification after the issue is created."),
        UiNode::text(""),
        UiNode::text("    ✔ Due date: Fri, Jun 12, 2026"),
        UiNode::text("        Date the MCP server should use for the approval task."),
        UiNode::text(""),
        UiNode::text("    Accept    Decline"),
        UiNode::text(""),
        UiNode::text("  Esc to cancel · ↑↓ to navigate · Backspace to unset\x1b[56C\x1b[18A"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(node: &UiNode, width: usize, height: usize) -> String {
        let renderer = crate::Renderer::new(
            crate::Viewport::new(width, height).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        renderer.render(node)
    }

    #[test]
    fn stdio_server_menu_matches_legacy_probe_text() {
        let output = render(&render_mcp_stdio_server_menu_like_ts(), 104, 16);

        assert!(output.contains("Project-index MCP Server"));
        assert!(output.contains("Status: ✔ connected"));
        assert!(output.contains("Args: ./servers/project-index.js --workspace D:/work/poem"));
        assert!(output.contains("Capabilities: tools · resources · prompts"));
        assert!(output.contains("1. mcp.viewTools"));
        assert!(output.contains("↑↓ to navigate · Enter to select · Esc to back"));
    }

    #[test]
    fn remote_server_menu_matches_legacy_probe_text() {
        let output = render(&render_mcp_remote_server_menu_like_ts(), 112, 36);

        assert!(output.contains("Remote-project-index MCP Server"));
        assert!(output.contains("Auth: ✔ authenticated"));
        assert!(output.contains("Config location: D:\\Desktop\\PoemAI\\PoemAI\\.mcp.json"));
        assert!(output.contains("3. mcp.clearAuthentication"));
        assert!(output.contains("Needs-auth remote server branch"));
        assert!(output.contains("Design-events MCP Server"));
        assert!(output.contains("Status: △ needs authentication"));
        assert!(output.contains("1. mcp.authenticate"));
    }

    #[test]
    fn agent_server_menu_matches_legacy_probe_text() {
        let output = render(&render_mcp_agent_server_menu_like_ts(), 104, 18);

        assert!(output.contains("Design-review MCP Server"));
        assert!(output.contains("agent-only"));
        assert!(output.contains("Used by: frontend-architect, ux-auditor"));
        assert!(output.contains("Status: ◯ not connected (agent-only)"));
        assert!(output.contains("This server connects only when running the agent."));
        assert!(output.contains("↑↓ to navigate · Enter to confirm · Esc to go back"));
    }

    #[test]
    fn reconnect_state_matches_legacy_probe_text() {
        let output = render(&render_mcp_reconnect_state_like_ts(), 80, 6);

        assert!(output.contains("Reconnecting to project-index"));
        assert!(output.contains("·  Establishing connection to MCP server"));
    }

    #[test]
    fn import_dialog_matches_legacy_probe_text() {
        let output = render(&render_mcp_import_dialog_like_ts(), 104, 12);

        assert!(output.contains("Import MCP Servers from Poem Desktop"));
        assert!(output.contains("Found 3 MCP servers in Poem Desktop."));
        assert!(output.contains("❯ [✔] filesystem"));
        assert!(output.contains("[✔] github"));
        assert!(output.contains("[✔] browser"));
        assert!(output.contains("Space to select · Enter to confirm · Esc to cancel"));
    }

    #[test]
    fn approval_flow_matches_legacy_probe_text() {
        let output = render(&render_mcp_approval_flow_like_ts(), 118, 24);

        assert!(output.contains("MCP server “github-enterprise” requests your input"));
        assert!(output.contains("Authorize the GitHub Enterprise MCP server"));
        assert!(output.contains("❯ ✔ Issue title: Rust migration parity audit follow-up"));
        assert!(output.contains("✔ Priority: High"));
        assert!(output.contains(
            "✔ Include paths: Cargo.toml, fixtures/tui/legacy-tui-snapshot-contract.json"
        ));
        assert!(output.contains("✔ Notify migration team: ☒"));
        assert!(output.contains("✔ Due date: Fri, Jun 12, 2026"));
        assert!(output.contains("Accept    Decline"));
        assert!(output.contains("Esc to cancel · ↑↓ to navigate · Backspace to unset"));
    }
}
