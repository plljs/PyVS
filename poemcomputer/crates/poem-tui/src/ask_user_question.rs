//! AskUserQuestion 旧版结果消息渲染。

use crate::{TextStyle, TuiColor, UiNode};

/// 渲染旧版 `AskUserQuestionTool.renderToolResultMessage` 的稳定终端文本。
pub fn render_ask_user_question_result_message_like_ts(
    answers: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>,
) -> UiNode {
    let mut rows = Vec::new();
    rows.push(UiNode::row(vec![
        UiNode::styled_text("●\u{00a0}", TextStyle::color(TuiColor::Suggestion)),
        UiNode::text("User answered Poem's questions:"),
    ]));
    rows.push(UiNode::row(vec![
        UiNode::text("  ⎿ "),
        UiNode::styled_text("\u{00a0}· ", TextStyle::dim()),
        UiNode::text(
            answers
                .into_iter()
                .map(|(question, answer)| format!("{} → {}", question.as_ref(), answer.as_ref()))
                .collect::<Vec<_>>()
                .join("; "),
        ),
    ]));
    UiNode::column(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_user_question_result_message_matches_legacy_probe_text() {
        let node = render_ask_user_question_result_message_like_ts([(
            "Which migration gap should be fixed first?",
            "TUI",
        )]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("●\u{00a0}User answered Poem's questions:"));
        assert!(
            output.contains("⎿ \u{00a0}· Which migration gap should be fixed first? → TUI"),
            "{output}"
        );
    }
}
