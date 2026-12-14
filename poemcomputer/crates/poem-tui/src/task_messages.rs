//! 任务相关的旧版消息渲染辅助函数。

use crate::{TextStyle, UiNode};

/// 渲染旧版 `ShutdownMessage.tsx` 稳定文本。
pub fn render_shutdown_message_like_ts(from: &str, reason: &str) -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text(
            "╭──────────────────────────────────────────────────────────────────────────────╮",
        ),
        UiNode::text(
            "│                                                                              │",
        ),
        UiNode::text(format!("│ Shutdown request from {from:<55}│")),
        UiNode::text(
            "│                                                                              │",
        ),
        UiNode::text(format!("│ Reason: {reason:<69}│")),
        UiNode::text(
            "│                                                                              │",
        ),
        UiNode::text(
            "╰──────────────────────────────────────────────────────────────────────────────╯",
        ),
    ])
}

/// 渲染旧版 `SystemAPIErrorMessage.tsx` 重试文本。
pub fn render_system_api_error_retry_like_ts(
    error_key: &str,
    retry_seconds: u64,
    retry_attempt: u64,
    max_retries: u64,
) -> UiNode {
    UiNode::column(vec![
        UiNode::row(vec![UiNode::text("  ⎿ \u{a0}"), UiNode::text(error_key)]),
        UiNode::styled_text(
            format!(
                "     Retrying in {retry_seconds} seconds… (attempt {retry_attempt}/{max_retries})"
            ),
            TextStyle::dim(),
        ),
    ])
}

/// 渲染旧版 TaskListV2 加 BackgroundTasksDialog 恢复详情探针。
pub fn render_task_resume_probe_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text("  3 tasks (1 done, 1 in progress, 1 open)"),
        UiNode::text("  ◼ Collect legacy resume task evidence"),
        UiNode::text("  ◻ Compare Rust task resume parity › blocked by #1"),
        UiNode::text("  ✔ Archive approved snapshot"),
        UiNode::text(""),
        UiNode::text(
            "────────────────────────────────────────────────────────────────────────────────────────────────────",
        ),
        UiNode::text("  Shell details"),
        UiNode::text(""),
        UiNode::text("  Status: running"),
        UiNode::text("  Runtime: 3m 7s"),
        UiNode::text("  Command: powershell.exe -NoProfile -ExecutionPolicy Bypass -File"),
        UiNode::text("  scripts/tui/collect-legacy-tui-snapshots.ps1 -RunLegacyHarness"),
        UiNode::text(""),
        UiNode::text("  Output:"),
        UiNode::text("  Loading output…"),
        UiNode::text(""),
        UiNode::text("  ← to go back · Esc/Enter/Space to close · x to stop"),
    ])
}

/// 渲染旧版 PromptInputFooter 后台任务摘要探针。
pub fn render_task_background_footer_like_ts(shell_count: usize, monitor_count: usize) -> UiNode {
    UiNode::text(format!(
        "  {shell_count} shell, {monitor_count} monitor · Enter to view tasks"
    ))
}

/// 渲染旧版 TaskListV2 所有者活动加 TeamStatus 探针。
pub fn render_task_agent_team_status_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text(""),
        UiNode::text("  3 tasks (1 done, 1 in progress, 1 open)"),
        UiNode::text("  ◼ Research agent-team status parity (@researcher)"),
        UiNode::text("    reading TaskListV2 owner activity state…"),
        UiNode::text("  ◻ Review owner and blocker rendering (@reviewer) › blocked by #1"),
        UiNode::text("  ✔ Document team status footer evidence"),
        UiNode::text("2 teammates"),
        UiNode::text(" · Enter to view"),
    ])
}

/// 渲染旧版 Task 关闭状态测试数据。
pub fn render_task_shutdown_state_like_ts() -> UiNode {
    render_shutdown_message_like_ts(
        "Migration Auditor",
        "Stop background task after collecting TUI parity evidence.",
    )
}

/// 渲染旧版 Task 错误状态测试数据。
pub fn render_task_error_state_like_ts() -> UiNode {
    render_system_api_error_retry_like_ts("errors.connectionTimeout", 5, 4, 5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_message_matches_legacy_probe_text() {
        let node = render_shutdown_message_like_ts(
            "Migration Auditor",
            "Stop background task after collecting TUI parity evidence.",
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("Shutdown request from Migration Auditor"));
        assert!(
            output.contains("Reason: Stop background task after collecting TUI parity evidence.")
        );
        assert!(output.contains("╭"));
        assert!(output.contains("╰"));
    }

    #[test]
    fn system_api_error_retry_matches_legacy_probe_text() {
        let node = render_system_api_error_retry_like_ts("errors.connectionTimeout", 5, 4, 5);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("⎿ \u{a0}errors.connectionTimeout"));
        assert!(output.contains("Retrying in 5 seconds… (attempt 4/5)"));
    }

    #[test]
    fn task_resume_probe_matches_legacy_text() {
        let node = render_task_resume_probe_like_ts();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 24).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("3 tasks (1 done, 1 in progress, 1 open)"));
        assert!(output.contains("◼ Collect legacy resume task evidence"));
        assert!(output.contains("◻ Compare Rust task resume parity › blocked by #1"));
        assert!(output.contains("Shell details"));
        assert!(output.contains("Status: running"));
        assert!(output.contains("Runtime: 3m 7s"));
        assert!(output.contains("scripts/tui/collect-legacy-tui-snapshots.ps1 -RunLegacyHarness"));
        assert!(output.contains("← to go back · Esc/Enter/Space to close · x to stop"));
    }

    #[test]
    fn task_background_footer_matches_legacy_text() {
        let node = render_task_background_footer_like_ts(1, 1);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("1 shell, 1 monitor · Enter to view tasks"));
    }

    #[test]
    fn task_agent_team_status_matches_legacy_text() {
        let node = render_task_agent_team_status_like_ts();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("◼ Research agent-team status parity (@researcher)"));
        assert!(output.contains("reading TaskListV2 owner activity state…"));
        assert!(
            output.contains("◻ Review owner and blocker rendering (@reviewer) › blocked by #1")
        );
        assert!(output.contains("2 teammates"));
        assert!(output.contains("· Enter to view"));
    }
}
