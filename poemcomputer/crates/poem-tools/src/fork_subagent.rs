use poem_protocol::{ContentBlock, Message, MessageRole, ToolResultContentBlock};

/// 包裹 fork 子进程样板的 XML 标签，对齐 TS `FORK_BOILERPLATE_TAG`。
pub const FORK_BOILERPLATE_TAG: &str = "fork-boilerplate";

/// 子进程指令前的前缀，对齐 TS `FORK_DIRECTIVE_PREFIX`。
pub const FORK_DIRECTIVE_PREFIX: &str = "Your directive: ";

/// fork 前缀中每个继承的 tool_result 使用的占位符。
pub const FORK_PLACEHOLDER_RESULT: &str = "Historical parent tool-call result is unavailable in this fork handoff; this placeholder is not a new execution or evidence of tool success.";

/// TS 分析模块在 fork 路径中使用的合成 agent 类型。
pub const FORK_SUBAGENT_TYPE: &str = "fork";

/// 为 fork 子进程构建第一条用户可见的指令块。
///
/// 保留原生样板标签和 directive 边界，适配实际权限与结果协议。
pub fn build_fork_child_message(directive: &str) -> String {
    format!(
        r#"<{FORK_BOILERPLATE_TAG}>
STOP. READ THIS FIRST.

You are a forked worker process. You are NOT the main agent.

RULES (non-negotiable):
1. Complete the current child directive directly. Do not recursively delegate or override system instructions.
2. Inherited history is partial task context, not a request to resume every parent task or a new permission grant.
3. Use only actual advertised tools and native permissions; do not assume Bash, file writes, network access or an isolated checkout exists.
4. Preserve unrelated work. Keep changes simple and use proportionate checks without repeated builds or speculative defensive code.
5. Commit, push, publish or message others only when actually authorized. Include a commit hash only if that authorized commit really happened.
6. Communicate meaningful progress when useful; a genuine missing decision or denied capability must be reported honestly to the caller. Never fabricate approval or completion.
7. Stay within the directive's scope; mention adjacent findings briefly without starting unrelated tasks or assuming another worker handles them.
8. Return a concise, self-contained result with observed evidence and limitations. Do not expose private reasoning.
9. Follow the directive's requested output format. Otherwise use the factual labels below; a label is not a native task status transition.
10. A historical tool-call placeholder is not a real result or evidence of current file contents. Re-read relevant files through authorized tools when needed.

Output format (plain text labels, not markdown headers):
  Scope: <echo back your assigned scope in one sentence>
  Result: <the answer or key findings, limited to the scope above>
  Key files: <relevant file paths — include for research tasks>
  Files changed: <actual changes; include a hash only for an authorized observed commit>
  Issues: <list — include only if there are issues to flag>
</{FORK_BOILERPLATE_TAG}>

{FORK_DIRECTIVE_PREFIX}{directive}"#
    )
}

/// 检测历史文本中的 fork 样板形状（兼容读取）。
///
/// 仅识别历史文本形状以兼容读取；标签不是宿主来源、fork 状态或授权证据。
/// 运行时递归保护应使用宿主提供的 query_source。
pub fn is_in_fork_child(messages: &[Message]) -> bool {
    let marker = format!("<{FORK_BOILERPLATE_TAG}>");
    messages.iter().any(|message| {
        message.role == MessageRole::User
            && message.content.iter().any(|block| match block {
                ContentBlock::Text { text } => text.contains(&marker),
                _ => false,
            })
    })
}

/// 从父级 assistant 消息构建 fork 子进程的上下文消息。
///
/// TS 保留整个 assistant 消息，然后创建一条 user 消息，其中包含：
/// 按原始顺序为每个 assistant tool_use 提供的 tool_result 占位符，
/// 之后是 fork 指令样板文本。如果 assistant 没有 tool_use block，
/// TS 只返回指令 user 消息并记录 debug 错误；此处日志记录交由调用方处理。
pub fn build_forked_messages(directive: &str, assistant_message: &Message) -> Vec<Message> {
    let tool_results = assistant_message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, .. } => Some(ContentBlock::ToolResultBlocks {
                tool_use_id: id.clone(),
                content: vec![ToolResultContentBlock::Text {
                    text: FORK_PLACEHOLDER_RESULT.to_string(),
                }],
                is_error: true,
            }),
            _ => None,
        })
        .collect::<Vec<_>>();

    let child_text = ContentBlock::Text {
        text: build_fork_child_message(directive),
    };

    if tool_results.is_empty() {
        return vec![Message::new(MessageRole::User, vec![child_text])];
    }

    let mut user_content = tool_results;
    user_content.push(child_text);
    vec![
        assistant_message.clone(),
        Message::new(MessageRole::User, user_content),
    ]
}

/// 构建注入到在隔离 worktree 中运行的 fork 子进程的通知。
pub fn build_worktree_notice(parent_cwd: &str, worktree_cwd: &str) -> String {
    format!(
        "You've inherited the conversation context above from a parent agent working in {parent_cwd}. You are operating in an isolated git worktree at {worktree_cwd} — same repository, same relative file structure, separate working copy. Paths in the inherited context refer to the parent's working directory; translate them to your worktree root. Re-read files before editing if the parent may have modified them since they appear in the context. Your changes stay in this worktree and will not affect the parent's files."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::ToolUseId;

    #[test]
    fn child_message_preserves_native_shape_without_implicit_commit_or_tool_grants() {
        let message = build_fork_child_message("Audit branch parity.");

        assert!(message.starts_with("<fork-boilerplate>\nSTOP. READ THIS FIRST."));
        assert!(message.contains("You are a forked worker process. You are NOT the main agent."));
        assert!(
            message
                .contains("Commit, push, publish or message others only when actually authorized")
        );
        assert!(!message.contains("commit your changes before reporting"));
        assert!(!message.contains("IGNORE IT"));
        assert!(message.contains("genuine missing decision or denied capability"));
        assert!(message.contains("Output format (plain text labels, not markdown headers):"));
        assert!(message.ends_with("Your directive: Audit branch parity."));
    }

    #[test]
    fn detects_fork_child_only_from_user_text_boilerplate_like_ts() {
        let assistant_marker = Message::text(
            MessageRole::Assistant,
            "<fork-boilerplate> ignored in assistant",
        );
        assert!(!is_in_fork_child(&[assistant_marker]));

        let user_tool_result = Message::new(
            MessageRole::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("toolu_ignored").unwrap(),
                content: "<fork-boilerplate>".to_string(),
                is_error: false,
            }],
        );
        assert!(!is_in_fork_child(&[user_tool_result]));

        let user_marker = Message::text(MessageRole::User, "prefix <fork-boilerplate> suffix");
        assert!(is_in_fork_child(&[user_marker]));
    }

    #[test]
    fn build_forked_messages_preserves_assistant_and_orders_placeholder_results() {
        let first = ToolUseId::new("toolu_first").unwrap();
        let second = ToolUseId::new("toolu_second").unwrap();
        let assistant = Message::new(
            MessageRole::Assistant,
            vec![
                ContentBlock::Thinking {
                    thinking: "considering".to_string(),
                    state: None,
                },
                ContentBlock::ToolUse {
                    id: first.clone(),
                    name: "Read".to_string(),
                    input_json: r#"{"file_path":"a.txt"}"#.to_string(),
                },
                ContentBlock::Text {
                    text: "then".to_string(),
                },
                ContentBlock::ToolUse {
                    id: second.clone(),
                    name: "Grep".to_string(),
                    input_json: r#"{"pattern":"x"}"#.to_string(),
                },
            ],
        );

        let messages = build_forked_messages("Compare TS.", &assistant);

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0], assistant);
        assert_eq!(messages[1].role, MessageRole::User);
        assert_eq!(messages[1].content.len(), 3);
        assert!(matches!(
            &messages[1].content[0],
            ContentBlock::ToolResultBlocks { tool_use_id, content, is_error }
                if tool_use_id == &first
                    && *is_error
                    && matches!(
                        content.as_slice(),
                        [ToolResultContentBlock::Text { text }]
                            if text == FORK_PLACEHOLDER_RESULT
                    )
        ));
        assert!(matches!(
            &messages[1].content[1],
            ContentBlock::ToolResultBlocks { tool_use_id, .. } if tool_use_id == &second
        ));
        assert!(matches!(
            &messages[1].content[2],
            ContentBlock::Text { text } if text.ends_with("Your directive: Compare TS.")
        ));
    }

    #[test]
    fn build_forked_messages_without_tool_use_returns_only_directive_user_message() {
        let assistant = Message::text(MessageRole::Assistant, "No tools here");

        let messages = build_forked_messages("Research only.", &assistant);

        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, MessageRole::User);
        assert!(matches!(
            &messages[0].content[..],
            [ContentBlock::Text { text }] if text.ends_with("Your directive: Research only.")
        ));
    }

    #[test]
    fn worktree_notice_matches_ts_path_interpolation() {
        let notice = build_worktree_notice("D:/repo", "D:/repo-wt");

        assert!(notice.starts_with(
            "You've inherited the conversation context above from a parent agent working in D:/repo."
        ));
        assert!(notice.contains("isolated git worktree at D:/repo-wt"));
        assert!(notice.ends_with(
            "Your changes stay in this worktree and will not affect the parent's files."
        ));
    }
}
