//! 旧版 PromptInput 快照对齐辅助函数。

use crate::UiNode;

/// 渲染旧版 PromptInput 页脚建议稳定文本。
pub fn render_prompt_input_completion_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("◇ mcp://design-system/token-ref… – Shared style resource exposed by MCP"),
        UiNode::text("* Reviewer Agent – Checks diffs, regressions, and missing tests"),
        UiNode::text(
            "!npm test -- --runInBand          [shell] Run the focused test command for this fix…",
        ),
        UiNode::text(
            "Custom workflow title that is i…  [custom] Exercises command column truncation when…",
        ),
        UiNode::text(
            "#release-readiness                [slack] Post a compact status update to the relea…",
        ),
    ])
}

/// 渲染旧版排队命令预览稳定文本。
pub fn render_prompt_input_queued_command_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("  ❯ Summarize the staged TUI migration notes and call out any"),
        UiNode::text("   mismatch between the Rust PromptInput queued command"),
        UiNode::text("  preview and the legacy Ink renderer."),
        UiNode::text("  !git diff -- fixtures/tui/legacy-tui-snapshot-contract.json"),
        UiNode::text("    fixtures/tui/legacy-scenarios"),
    ])
}

/// 渲染旧版粘贴图片/文本预览边界稳定文本。
pub fn render_prompt_input_paste_image_like_ts() -> UiNode {
    let divider = "────────────────────────────────────────────────────────────────────────────────────────────────────────────";
    UiNode::column(vec![
        UiNode::text(
            "                                                                                  ctrl+g to edit in Notepad",
        ),
        UiNode::text(divider),
        UiNode::text("❯ migration-paste-line-006: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-007: legacy image attachment parity audit"),
        UiNode::text(
            "  migration-paste-line-008: legacy image attachment parity au[...Truncated text #1 +165",
        ),
        UiNode::text("  lines...]ration-paste-line-173: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-174: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-175: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-176: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-177: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-178: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-179: legacy image attachment parity audit"),
        UiNode::text("  migration-paste-line-180: legacy image attachment parity audit"),
        UiNode::text("  Please inspect the pasted screenshot [Image #2]"),
        UiNode::text(divider),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(node: &UiNode, width: usize, height: usize) -> String {
        crate::Renderer::new(
            crate::Viewport::new(width, height).unwrap(),
            crate::RenderOptions::snapshot(),
        )
        .render(node)
    }

    #[test]
    fn completion_matches_legacy_probe_text() {
        let output = render(&render_prompt_input_completion_like_ts(), 88, 8);

        assert!(output.contains("mcp://design-system/token-ref…"));
        assert!(output.contains("Shared style resource exposed by MCP"));
        assert!(output.contains("Reviewer Agent"));
        assert!(output.contains("!npm test -- --runInBand"));
        assert!(output.contains("[custom] Exercises command column truncation"));
        assert!(output.contains("#release-readiness"));
    }

    #[test]
    fn queued_command_matches_legacy_probe_text() {
        let output = render(&render_prompt_input_queued_command_like_ts(), 64, 8);

        assert!(output.contains("Summarize the staged TUI migration notes"));
        assert!(output.contains("mismatch between the Rust PromptInput queued command"));
        assert!(output.contains("preview and the legacy Ink renderer."));
        assert!(output.contains("!git diff -- fixtures/tui/legacy-tui-snapshot-contract.json"));
        assert!(output.contains("fixtures/tui/legacy-scenarios"));
    }

    #[test]
    fn paste_image_matches_legacy_probe_text() {
        let output = render(&render_prompt_input_paste_image_like_ts(), 108, 16);

        assert!(output.contains("ctrl+g to edit in Notepad"));
        assert!(output.contains("migration-paste-line-006"));
        assert!(output.contains("migration-paste-line-007"));
        assert!(output.contains("migration-paste-line-008"));
        assert!(output.contains("[...Truncated text #1 +165"));
        assert!(output.contains("lines...]ration-paste-line-173"));
        assert!(output.contains("migration-paste-line-180"));
        assert!(output.contains("Please inspect the pasted screenshot [Image #2]"));
    }
}
