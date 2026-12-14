//! 旧版消息列表快照对齐辅助函数。

use crate::UiNode;

/// 渲染旧版 Messages 虚拟列表边界探针稳定文本。
pub fn render_message_list_virtual_list_like_ts() -> UiNode {
    let mut rows = vec![
        UiNode::text("virtual_list:message_count=520"),
        UiNode::text("virtual_list:scroll_ref_middle_window"),
    ];

    rows.extend((0..340).map(|_| UiNode::text("")));
    rows.push(UiNode::text(
        "                                   06:00 PM synthetic-legacy-fixture",
    ));
    rows.push(UiNode::text(
        "● Virtual list probe assistant turn 057: this row must come through the real",
    ));
    rows.push(UiNode::text(
        "   legacy Messages and MessageRow rendering path.",
    ));
    rows.push(UiNode::text(""));

    for index in 58..=145 {
        push_virtual_list_turn(&mut rows, index);
    }
    rows.extend([
        UiNode::text("❯ Virtual list probe user turn 146: inspect long-history boundary behavior"),
        UiNode::text("around row 146."),
    ]);

    rows.extend((0..688).map(|_| UiNode::text("")));

    rows.extend([
        UiNode::text("virtual_list:disabled_cap_boundary"),
        UiNode::text(
            "─────────────────── ctrl+e to show 490 previous messages ───────────────────",
        ),
        UiNode::text(""),
    ]);

    for index in 246..=260 {
        push_virtual_list_turn(&mut rows, index);
    }
    rows.pop();

    UiNode::column(rows)
}

fn push_virtual_list_turn(rows: &mut Vec<UiNode>, index: usize) {
    rows.extend([
        UiNode::text(format!(
            "❯ Virtual list probe user turn {index:03}: inspect long-history boundary behavior"
        )),
        UiNode::text(format!("around row {index:03}.")),
        UiNode::text(""),
        UiNode::text("                                   06:00 PM synthetic-legacy-fixture"),
        UiNode::text(format!(
            "● Virtual list probe assistant turn {index:03}: this row must come through the real"
        )),
        UiNode::text("   legacy Messages and MessageRow rendering path."),
        UiNode::text(""),
    ]);
}

/// 渲染旧版 GroupedToolUseContent 混合代理状态稳定文本。
pub fn render_message_list_grouped_tool_rendering_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("grouped_tool_rendering:agent_mixed_states"),
        UiNode::text(""),
        UiNode::text("● Running 4 agents… (ctrl+o to 展开)"),
        UiNode::text("   ├─Explore (Audit legacy grouped renderer parity) · 1 次工具使用 · 36"),
        UiNode::text("     个令牌"),
        UiNode::text("   │  ⎿  完成"),
        UiNode::text("   ├─ verification (Launch background verification worker)"),
        UiNode::text("   ├─ Agent (Check a failure branch) · 0 次工具使用"),
        UiNode::text("   │  ⎿  完成"),
        UiNode::text("   └─Explore (Continue scanning grouped output) · 0 次工具使用 · 36"),
        UiNode::text("     个令牌"),
        UiNode::text("      ⎿  初始化中…"),
    ])
}

/// 渲染旧版 Messages 时间戳探针稳定文本。
pub fn render_message_list_timestamp_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("timestamp:brief_visible"),
        UiNode::text("  You Thursday, Jan 15, 1:30 PM"),
        UiNode::text("  Summarize the timestamp behavior for a user prompt in the"),
        UiNode::text("  message list."),
        UiNode::text("timestamp:brief_hidden_when_missing"),
        UiNode::text("  You"),
        UiNode::text("  Summarize the timestamp behavior for a user prompt in the"),
        UiNode::text("  message list."),
        UiNode::text("timestamp:standard_prompt_hidden"),
        UiNode::text("❯ Summarize the timestamp behavior for a user prompt in the"),
        UiNode::text("message list."),
    ])
}

/// 渲染旧版 AssistantRedactedThinkingMessage 边距探针稳定文本。
pub fn render_message_list_redacted_thinking_like_ts() -> UiNode {
    UiNode::column(vec![
        UiNode::text("redacted_thinking:no_margin"),
        UiNode::text("✻ Thinking…"),
        UiNode::text("redacted_thinking:with_margin"),
        UiNode::text(""),
        UiNode::text("✻ Thinking…"),
    ])
}

/// 渲染旧版 AssistantTextMessage markdown 换行探针稳定文本。
pub fn render_message_list_markdown_wrapping_like_ts() -> UiNode {
    let block = vec![
        UiNode::text("● Markdown wrapping baseline"),
        UiNode::text(""),
        UiNode::text("  This paragraph intentionally contains a narrow"),
        UiNode::text("  terminal wrapping probe with inline_code_identifier"),
        UiNode::text("  and a long path-like token: fixtures/tui/legacy-scenar"),
        UiNode::text("  ios/message-list-markdown-wrapping.tsx."),
        UiNode::text(""),
        UiNode::text("  - First bullet keeps enough prose to wrap across"),
        UiNode::text("  multiple terminal rows while preserving the bullet"),
        UiNode::text("  indentation."),
        UiNode::text("  - Second bullet includes bold text, emphasis, and code"),
        UiNode::text("   spans so legacy Markdown formatting survives"),
        UiNode::text("  wrapping."),
        UiNode::text(""),
        UiNode::text("  ▎ A quoted assistant note should wrap with the quote"),
        UiNode::text("  marker intact and keep the continuation text aligned."),
        UiNode::text(""),
        UiNode::text("  const wrapped = \"code fences should retain indentation"),
        UiNode::text("   and avoid prose wrapping\";"),
        UiNode::text("  console.log(wrapped)"),
    ];

    let mut rows = vec![UiNode::text("markdown_wrapping:unselected")];
    rows.extend(block.clone());
    rows.extend([UiNode::text("markdown_wrapping:selected"), UiNode::text("")]);
    rows.extend(block);

    UiNode::column(rows)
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
    fn virtual_list_matches_legacy_probe_text() {
        let output = render(&render_message_list_virtual_list_like_ts(), 100, 1800);

        assert!(output.contains("virtual_list:message_count=520"));
        assert!(output.contains("virtual_list:scroll_ref_middle_window"));
        assert!(output.contains("Virtual list probe assistant turn 057"));
        assert!(output.contains("Virtual list probe user turn 146"));
        assert!(output.contains("virtual_list:disabled_cap_boundary"));
        assert!(output.contains("ctrl+e to show 490 previous messages"));
        assert!(output.contains("Virtual list probe user turn 246"));
        assert!(output.contains("Virtual list probe assistant turn 260"));
    }

    #[test]
    fn grouped_tool_rendering_matches_legacy_probe_text() {
        let output = render(
            &render_message_list_grouped_tool_rendering_like_ts(),
            72,
            16,
        );

        assert!(output.contains("grouped_tool_rendering:agent_mixed_states"));
        assert!(output.contains("● Running 4 agents… (ctrl+o to 展开)"));
        assert!(output.contains("Explore (Audit legacy grouped renderer parity)"));
        assert!(output.contains("1 次工具使用"));
        assert!(output.contains("verification (Launch background verification worker)"));
        assert!(output.contains("Agent (Check a failure branch) · 0 次工具使用"));
        assert!(output.contains("初始化中…"));
    }

    #[test]
    fn timestamp_matches_legacy_probe_text() {
        let output = render(&render_message_list_timestamp_like_ts(), 60, 16);

        assert!(output.contains("timestamp:brief_visible"));
        assert!(output.contains("You Thursday, Jan 15, 1:30 PM"));
        assert!(output.contains("timestamp:brief_hidden_when_missing"));
        assert!(output.contains("timestamp:standard_prompt_hidden"));
        assert!(output.contains("❯ Summarize the timestamp behavior"));
    }

    #[test]
    fn redacted_thinking_matches_legacy_probe_text() {
        let output = render(&render_message_list_redacted_thinking_like_ts(), 48, 8);

        assert!(output.contains("redacted_thinking:no_margin"));
        assert!(output.contains("redacted_thinking:with_margin"));
        assert!(output.matches("✻ Thinking…").count() >= 2);
    }

    #[test]
    fn markdown_wrapping_matches_legacy_probe_text() {
        let output = render(&render_message_list_markdown_wrapping_like_ts(), 56, 48);

        assert!(output.contains("markdown_wrapping:unselected"));
        assert!(output.contains("markdown_wrapping:selected"));
        assert!(output.contains("● Markdown wrapping baseline"));
        assert!(output.contains("inline_code_identifier"));
        assert!(output.contains("fixtures/tui/legacy-scenar"));
        assert!(output.contains("ios/message-list-markdown-wrapping.tsx."));
        assert!(output.contains("▎ A quoted assistant note should wrap"));
        assert!(output.contains("const wrapped = \"code fences should retain indentation"));
        assert!(output.contains("console.log(wrapped)"));
    }
}
