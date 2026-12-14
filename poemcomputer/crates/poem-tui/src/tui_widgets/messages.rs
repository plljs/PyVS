//! 消息列表组件（V2）。
//!
//! 渲染消息列表，支持滚动、折叠和 Markdown 内容。
//! 使用 V2 消息类型（MessageItemV2、MessageRoleV2、MessageBlockV2）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::messages_v2::{MessageBlockV2, MessageItemV2, MessageRoleV2};
use crate::state::DisplayMessage;
use crate::theme::Theme;

/// 消息列表组件（V2）。
///
/// 纯渲染组件，不持有状态。
pub struct MessageList;

impl MessageList {
    /// 渲染消息列表。
    ///
    /// `area` 是渲染区域；`messages` 是消息列表；`theme` 是主题。
    /// `scroll_offset` 是从底部的滚动偏移行数。
    pub fn render(
        area: Rect,
        buf: &mut Buffer,
        messages: &[DisplayMessage],
        theme: &Theme,
        scroll_offset: usize,
        title: &str,
    ) {
        let block = theme.block(title);
        let inner = block.inner(area);
        Widget::render(block, area, buf);

        if messages.is_empty() {
            let empty_line = Line::from(Span::styled(
                poem_i18n::t("tui.label.08bb2b452525"),
                theme.dim,
            ));
            let paragraph = Paragraph::new(empty_line);
            Widget::render(paragraph, inner, buf);
            return;
        }

        let lines = Self::messages_to_lines(messages, theme, inner.width as usize);
        let total_lines = lines.len();
        let visible_height = inner.height as usize;

        let scroll = if total_lines <= visible_height {
            (0, 0)
        } else {
            let offset = scroll_offset.min(total_lines.saturating_sub(visible_height));
            ((total_lines - visible_height - offset) as u16, 0)
        };

        let paragraph = Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll(scroll);
        Widget::render(paragraph, inner, buf);
    }

    /// 将消息列表转换为渲染行（V2）。
    pub fn messages_to_lines<'a>(
        messages: &[DisplayMessage],
        theme: &Theme,
        _width: usize,
    ) -> Vec<Line<'a>> {
        let mut lines = Vec::new();

        for msg in messages {
            let (prefix, style) = role_prefix_and_style(msg.role(), theme);

            if msg.loading {
                lines.push(Line::from(vec![
                    Span::styled(prefix, style),
                    Span::styled(poem_i18n::t("tui.repl.thinking"), theme.dim),
                ]));
            } else {
                let content = msg.content();
                for (i, line) in content.lines().enumerate() {
                    if i == 0 {
                        lines.push(Line::from(vec![
                            Span::styled(prefix, style),
                            Span::raw(line.to_string()),
                        ]));
                    } else {
                        lines.push(Line::from(Span::raw(format!("  {line}"))));
                    }
                }
                if content.is_empty() {
                    lines.push(Line::from(vec![
                        Span::styled(prefix, style),
                        Span::styled("<empty>", theme.dim),
                    ]));
                }
            }

            lines.push(Line::from(""));
        }

        lines
    }

    /// 渲染 V2 MessageItemV2 列表为 ratatui Lines。
    pub fn items_to_lines<'a>(
        items: &[MessageItemV2],
        theme: &Theme,
        _width: usize,
    ) -> Vec<Line<'a>> {
        let mut lines = Vec::new();

        for item in items {
            let (prefix, style) = role_prefix_and_style(item.role, theme);
            let content = match &item.block {
                MessageBlockV2::Text(s) | MessageBlockV2::Markdown(s) => s.clone(),
                MessageBlockV2::Error(s) => format!("error: {s}"),
                MessageBlockV2::Thinking(s) => format!("💭 {s}"),
                MessageBlockV2::Code { language, code } => {
                    format!("[{language}]\n{code}")
                }
                MessageBlockV2::ToolUse { name, status, .. } => {
                    format!("[{name}: {:?}]", status)
                }
                MessageBlockV2::ToolResult {
                    name,
                    content,
                    is_error,
                    ..
                } => {
                    let indicator = if *is_error { "✗" } else { "✓" };
                    format!("{indicator} {name}: {content}")
                }
                MessageBlockV2::BashInput { command } => format!("$ {command}"),
                MessageBlockV2::BashOutput { output, exit_code } => {
                    let code_str = exit_code
                        .map(|c| format!("\n  [exit: {c}]"))
                        .unwrap_or_default();
                    format!("{output}{code_str}")
                }
                MessageBlockV2::Diff {
                    file_path,
                    change_type,
                    lines_added,
                    lines_removed,
                    ..
                } => {
                    let type_str = match change_type {
                        crate::messages_v2::DiffChangeType::Added => "added",
                        crate::messages_v2::DiffChangeType::Modified => "modified",
                        crate::messages_v2::DiffChangeType::Deleted => "deleted",
                        crate::messages_v2::DiffChangeType::Renamed => "renamed",
                    };
                    format!("± {file_path} ({type_str}) +{lines_added} -{lines_removed}")
                }
                MessageBlockV2::Image { media_type } => format!("[image: {media_type}]"),
                MessageBlockV2::Attachment { filename, size } => {
                    let size_str = size.map(|s| format!(" ({s} bytes)")).unwrap_or_default();
                    format!("[attachment: {filename}{size_str}]")
                }
                _ => "[...]".to_string(),
            };

            for (i, line) in content.lines().enumerate() {
                if i == 0 {
                    lines.push(Line::from(vec![
                        Span::styled(prefix, style),
                        Span::raw(line.to_string()),
                    ]));
                } else {
                    lines.push(Line::from(Span::raw(format!("  {line}"))));
                }
            }
            if content.is_empty() {
                lines.push(Line::from(vec![
                    Span::styled(prefix, style),
                    Span::styled("<empty>", theme.dim),
                ]));
            }

            lines.push(Line::from(""));
        }

        lines
    }

    /// 计算可见消息范围。
    pub fn calculate_visible_range(
        messages: &[DisplayMessage],
        height: u16,
    ) -> std::ops::Range<usize> {
        let total = messages.len();
        if total == 0 {
            return 0..0;
        }
        let visible_count = (height as usize / 2).max(1);
        let start = total.saturating_sub(visible_count);
        start..total
    }
}

/// 获取 V2 角色前缀和对应样式。
fn role_prefix_and_style(
    role: MessageRoleV2,
    theme: &Theme,
) -> (&'static str, ratatui::style::Style) {
    match role {
        MessageRoleV2::User => ("Human: ", theme.user_message),
        MessageRoleV2::Assistant => ("Assistant: ", theme.assistant_message),
        MessageRoleV2::Tool => ("Tool: ", theme.tool_call),
        MessageRoleV2::System => ("System: ", theme.dim),
        MessageRoleV2::Thinking => ("Thinking: ", theme.dim),
        MessageRoleV2::Error => ("Error: ", theme.error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_messages() -> Vec<DisplayMessage> {
        vec![
            DisplayMessage::user("你好"),
            DisplayMessage::assistant("你好！有什么可以帮助你的吗？"),
            DisplayMessage::tool("read_file: src/main.rs"),
        ]
    }

    /// 校验消息列表渲染行数。
    #[test]
    fn message_list_lines_non_empty() {
        let messages = sample_messages();
        let theme = Theme::default();
        let lines = MessageList::messages_to_lines(&messages, &theme, 60);
        // 3 条消息 * 2 行（内容 + 空行）
        assert!(lines.len() >= 6);
    }

    /// 校验消息列表包含用户消息前缀。
    #[test]
    fn message_list_contains_user_prefix() {
        let messages = sample_messages();
        let theme = Theme::default();
        let lines = MessageList::messages_to_lines(&messages, &theme, 60);
        let has_user = lines
            .iter()
            .any(|l| l.spans.iter().any(|s| s.content.contains("Human:")));
        assert!(has_user);
    }

    /// 校验消息列表包含助手消息前缀。
    #[test]
    fn message_list_contains_assistant_prefix() {
        let messages = sample_messages();
        let theme = Theme::default();
        let lines = MessageList::messages_to_lines(&messages, &theme, 60);
        let has_assistant = lines
            .iter()
            .any(|l| l.spans.iter().any(|s| s.content.contains("Assistant:")));
        assert!(has_assistant);
    }

    /// 校验空消息列表提示。
    #[test]
    fn message_list_empty_hint() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages: Vec<DisplayMessage> = vec![];
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 5);
        let mut buf = Buffer::empty(area);
        MessageList::render(area, &mut buf, &messages, &theme, 0, "Messages");
        let output = format!("{buf:?}");
        assert!(output.contains("No messages yet."));
    }

    /// 校验加载中消息。
    #[test]
    fn message_list_loading_message() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages = vec![DisplayMessage::loading(MessageRoleV2::Assistant)];
        let theme = Theme::default();
        let lines = MessageList::messages_to_lines(&messages, &theme, 60);
        let has_loading = lines
            .iter()
            .any(|l| l.spans.iter().any(|s| s.content.contains("Thinking")));
        assert!(has_loading);
    }

    /// 校验可见范围计算。
    #[test]
    fn message_list_visible_range() {
        let messages = sample_messages();
        let range = MessageList::calculate_visible_range(&messages, 10);
        assert_eq!(range.start, 0);
        assert_eq!(range.end, 3);
    }

    /// 校验可见范围计算（消息多于可见高度）。
    #[test]
    fn message_list_visible_range_overflow() {
        let messages: Vec<DisplayMessage> = (0..20)
            .map(|i| DisplayMessage::user(format!("msg {i}")))
            .collect();
        let range = MessageList::calculate_visible_range(&messages, 6);
        assert!(range.start > 0);
        assert_eq!(range.end, 20);
    }

    /// 校验多行消息渲染。
    #[test]
    fn message_list_multiline() {
        let messages = vec![DisplayMessage::user("第一行\n第二行\n第三行")];
        let theme = Theme::default();
        let lines = MessageList::messages_to_lines(&messages, &theme, 60);
        assert!(lines.len() >= 4); // 3 行内容 + 1 空行
    }

    /// 校验渲染不崩溃。
    #[test]
    fn message_list_render_no_panic() {
        let messages = sample_messages();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 10);
        let mut buf = Buffer::empty(area);
        MessageList::render(area, &mut buf, &messages, &theme, 0, "Messages");
    }

    /// 校验 V2 MessageItemV2 列表渲染。
    #[test]
    fn message_list_items_to_lines() {
        let items = vec![
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Markdown("hello".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Markdown("hi there".to_string()),
            ),
        ];
        let theme = Theme::default();
        let lines = MessageList::items_to_lines(&items, &theme, 60);
        assert!(!lines.is_empty());
        let has_human = lines
            .iter()
            .any(|l| l.spans.iter().any(|s| s.content.contains("Human:")));
        assert!(has_human);
    }

    /// 校验 V2 错误角色渲染。
    #[test]
    fn message_list_error_role() {
        let messages = vec![DisplayMessage::error("something went wrong")];
        let theme = Theme::default();
        let lines = MessageList::messages_to_lines(&messages, &theme, 60);
        let has_error = lines
            .iter()
            .any(|l| l.spans.iter().any(|s| s.content.contains("Error:")));
        assert!(has_error);
    }

    /// 校验 V2 ToolUse 块渲染。
    #[test]
    fn message_list_tool_use_block() {
        let items = vec![MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolUse {
                name: "Bash".to_string(),
                input_summary: None,
                status: crate::messages_v2::ToolStatus::Running,
            },
        )];
        let theme = Theme::default();
        let lines = MessageList::items_to_lines(&items, &theme, 60);
        let has_bash = lines
            .iter()
            .any(|l| l.spans.iter().any(|s| s.content.contains("Bash")));
        assert!(has_bash);
    }
}
