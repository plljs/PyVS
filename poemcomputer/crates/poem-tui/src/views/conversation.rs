//! Conversation view widget for ratatui.
//!
//! Renders message history with markdown support, syntax highlighting,
//! auto-scroll, and message folding.
//!
//! 使用 V2 消息类型（`MessageItemV2`、`MessageBlockV2`、`MessageRoleV2`）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Text};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::messages_v2::{MessageBlockV2, MessageItemV2, MessageRoleV2};
use crate::views::theme::Theme;
use poem_i18n::{I18nCatalog, Locale, get_language};

/// Conversation view state.
#[derive(Debug, Clone)]
pub struct ConversationView {
    /// Messages to display (V2).
    pub messages: Vec<MessageItemV2>,
    /// Scroll offset (lines from bottom).
    pub scroll_offset: usize,
    /// Whether auto-scroll is enabled (scroll to bottom on new messages).
    pub auto_scroll: bool,
    /// Folded message indices (collapsed).
    pub folded: Vec<usize>,
    /// Whether the view is focused.
    pub focused: bool,
}

impl Default for ConversationView {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            scroll_offset: 0,
            auto_scroll: true,
            folded: Vec::new(),
            focused: false,
        }
    }
}

impl ConversationView {
    /// Create a new conversation view.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a message.
    pub fn push_message(&mut self, message: MessageItemV2) {
        self.messages.push(message);
        if self.auto_scroll {
            self.scroll_offset = 0;
        }
    }

    /// Scroll up by `n` lines.
    pub fn scroll_up(&mut self, n: usize) {
        self.scroll_offset = self.scroll_offset.saturating_add(n);
        self.auto_scroll = false;
    }

    /// Scroll down by `n` lines.
    pub fn scroll_down(&mut self, n: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(n);
        if self.scroll_offset == 0 {
            self.auto_scroll = true;
        }
    }

    /// Scroll to bottom.
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_offset = 0;
        self.auto_scroll = true;
    }

    /// Toggle fold state for message at index.
    pub fn toggle_fold(&mut self, index: usize) {
        if let Some(pos) = self.folded.iter().position(|&i| i == index) {
            self.folded.remove(pos);
        } else {
            self.folded.push(index);
        }
    }

    /// Check if a message is folded.
    pub fn is_folded(&self, index: usize) -> bool {
        self.folded.contains(&index)
    }

    /// Convert all messages to ratatui `Text`.
    pub fn to_text<'a>(&self, theme: &Theme) -> Text<'a> {
        self.to_text_for_locale(theme, get_language())
    }

    /// Convert all messages using an explicit locale.
    pub fn to_text_for_locale<'a>(&self, theme: &Theme, locale: Locale) -> Text<'a> {
        self.to_text_for_locale_with_width(theme, locale, 80)
    }

    fn to_text_for_locale_with_width<'a>(
        &self,
        theme: &Theme,
        locale: Locale,
        width: usize,
    ) -> Text<'a> {
        let catalog = I18nCatalog::builtin();
        let mut all_lines: Vec<Line<'a>> = Vec::new();

        for (i, msg) in self.messages.iter().enumerate() {
            if self.is_folded(i) {
                let prefix = localized_role_prefix(msg.role, &catalog, locale);
                let fold_line = Line::from(vec![
                    ratatui::text::Span::styled(format!("▸ {prefix}: "), theme.dim),
                    ratatui::text::Span::styled(
                        catalog.t(locale, "tui.conversation.collapsed"),
                        theme.dim,
                    ),
                ]);
                all_lines.push(fold_line);
                continue;
            }

            let block_lines = render_message_v2_block(&msg.block, msg.role, theme, locale, width);
            all_lines.extend(block_lines);
        }

        Text::from(all_lines)
    }

    /// Render the conversation into a ratatui area.
    pub fn render_widget(&self, area: Rect, buf: &mut Buffer, theme: &Theme, title: &str) {
        self.render_widget_for_locale(area, buf, theme, title, get_language());
    }

    /// Render the conversation using an explicit locale.
    pub fn render_widget_for_locale(
        &self,
        area: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        title: &str,
        locale: Locale,
    ) {
        let block = if self.focused {
            theme.block_active(title)
        } else {
            theme.block(title)
        };

        let text = self.to_text_for_locale_with_width(
            theme,
            locale,
            area.width.saturating_sub(2) as usize,
        );
        let total_lines = text.lines.len();
        let inner_height = area.height.saturating_sub(2) as usize; // subtract borders

        // 计算 ratatui Paragraph 的滚动位置
        let scroll = if total_lines <= inner_height || self.auto_scroll {
            // 所有内容都适合或自动滚动：从末尾显示
            let content_height = total_lines.saturating_sub(inner_height);
            (content_height as u16, 0)
        } else {
            // Manual scroll
            let offset_from_bottom = self.scroll_offset.min(total_lines);
            let scroll_y = total_lines
                .saturating_sub(inner_height)
                .saturating_sub(offset_from_bottom) as u16;
            (scroll_y, 0)
        };

        let paragraph = Paragraph::new(text)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll(scroll);

        Widget::render(paragraph, area, buf);
    }
}

fn localized_role_prefix(role: MessageRoleV2, catalog: &I18nCatalog, locale: Locale) -> String {
    let key = match role {
        MessageRoleV2::User => "tui.conversation.role.user",
        MessageRoleV2::Assistant => "tui.conversation.role.assistant",
        MessageRoleV2::Tool => "tui.conversation.role.tool",
        MessageRoleV2::Thinking => "tui.conversation.role.thinking",
        MessageRoleV2::System => "tui.conversation.role.system",
        MessageRoleV2::Error => "tui.conversation.role.error",
    };
    catalog.t(locale, key)
}

/// 获取 V2 角色对应的 ratatui Style。
fn role_style_v2(role: MessageRoleV2, theme: &Theme) -> ratatui::style::Style {
    match role {
        MessageRoleV2::User => theme.user_msg,
        MessageRoleV2::Assistant => theme.assistant_msg,
        MessageRoleV2::Tool => theme.tool_msg,
        MessageRoleV2::Thinking => theme.thinking_msg,
        MessageRoleV2::System => theme.system_msg,
        MessageRoleV2::Error => theme.error_msg,
    }
}

/// 渲染 V2 消息块为 ratatui Lines。
fn render_message_v2_block(
    block: &MessageBlockV2,
    role: MessageRoleV2,
    theme: &Theme,
    locale: Locale,
    width: usize,
) -> Vec<Line<'static>> {
    let catalog = I18nCatalog::builtin();
    let prefix = localized_role_prefix(role, &catalog, locale);

    let role_style = role_style_v2(role, theme);

    match block {
        MessageBlockV2::Text(text) => {
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::raw(text.clone()),
            ])]
        }
        MessageBlockV2::Markdown(md) => {
            let first_prefix = format!("{prefix}: ");
            let continuation = " ".repeat(first_prefix.chars().count());
            let content_width = width.saturating_sub(first_prefix.chars().count()).max(1);
            let nodes =
                crate::markdown_renderer::render_markdown_nodes_with_width(md, content_width);
            let mut result = crate::views::markdown_widget::ui_nodes_to_ratatui_lines(nodes);
            for (index, line) in result.iter_mut().enumerate() {
                line.spans.insert(
                    0,
                    ratatui::text::Span::styled(
                        if index == 0 {
                            first_prefix.clone()
                        } else {
                            continuation.clone()
                        },
                        role_style,
                    ),
                );
            }
            if result.is_empty() {
                result.push(Line::from(vec![ratatui::text::Span::styled(
                    format!("{prefix}: "),
                    role_style,
                )]));
            }
            result
        }
        MessageBlockV2::Code { language, code } => {
            let mut lines = vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(format!("[{language}]"), theme.dim),
            ])];
            for line in code.lines() {
                lines.push(Line::from(vec![
                    ratatui::text::Span::styled("  ", theme.dim),
                    ratatui::text::Span::raw(line.to_string()),
                ]));
            }
            lines
        }
        MessageBlockV2::ToolUse { name, status, .. } => {
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(format!("[{name}: {:?}]", status), theme.dim),
            ])]
        }
        MessageBlockV2::ToolResult {
            name,
            content,
            is_error,
            ..
        } => {
            let indicator = if *is_error { "✗" } else { "✓" };
            let style = if *is_error {
                theme.error_msg
            } else {
                theme.assistant_msg
            };
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(format!("{indicator} {name}"), style),
                ratatui::text::Span::styled(
                    if content.chars().count() > 50 {
                        let preview: String = content.chars().take(50).collect();
                        format!(": {preview}...")
                    } else {
                        format!(": {content}")
                    },
                    theme.dim,
                ),
            ])]
        }
        MessageBlockV2::Thinking(text) => {
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(text.clone(), theme.dim),
            ])]
        }
        MessageBlockV2::Error(text) => {
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(
                    format!(
                        "{}: {text}",
                        catalog.t(locale, "tui.conversation.errorPrefix")
                    ),
                    theme.error_msg,
                ),
            ])]
        }
        MessageBlockV2::Image { media_type } => {
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(
                    format!(
                        "[{}: {media_type}]",
                        catalog.t(locale, "tui.conversation.image")
                    ),
                    theme.dim,
                ),
            ])]
        }
        MessageBlockV2::Attachment { filename, size } => {
            let size_str = size
                .map(|s| format!(" ({} {s})", catalog.t(locale, "tui.conversation.bytes")))
                .unwrap_or_default();
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(
                    format!(
                        "[{}: {filename}{size_str}]",
                        catalog.t(locale, "tui.conversation.attachment")
                    ),
                    theme.dim,
                ),
            ])]
        }
        MessageBlockV2::Diff {
            file_path,
            change_type,
            lines_added,
            lines_removed,
        } => {
            let type_key = match change_type {
                crate::messages_v2::DiffChangeType::Added => "tui.conversation.diff.added",
                crate::messages_v2::DiffChangeType::Modified => "tui.conversation.diff.modified",
                crate::messages_v2::DiffChangeType::Deleted => "tui.conversation.diff.deleted",
                crate::messages_v2::DiffChangeType::Renamed => "tui.conversation.diff.renamed",
            };
            let type_str = catalog.t(locale, type_key);
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled(
                    format!("± {file_path} ({type_str}) +{lines_added} -{lines_removed}"),
                    theme.tool_msg,
                ),
            ])]
        }
        MessageBlockV2::BashInput { command } => {
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled("$ ", theme.dim),
                ratatui::text::Span::raw(command.clone()),
            ])]
        }
        MessageBlockV2::BashOutput { output, exit_code } => {
            let mut lines = Vec::new();
            for line in output.lines().take(10) {
                lines.push(Line::from(vec![
                    ratatui::text::Span::styled("  ", theme.dim),
                    ratatui::text::Span::raw(line.to_string()),
                ]));
            }
            if let Some(code) = exit_code {
                lines.push(Line::from(vec![ratatui::text::Span::styled(
                    format!(
                        "  [{}: {code}]",
                        catalog.t(locale, "tui.conversation.exitCode")
                    ),
                    if *code == 0 {
                        theme.assistant_msg
                    } else {
                        theme.error_msg
                    },
                )]));
            }
            lines
        }
        // 其他 V2 块类型的通用渲染
        _ => {
            vec![Line::from(vec![
                ratatui::text::Span::styled(format!("{prefix}: "), role_style),
                ratatui::text::Span::styled("[...]", theme.dim),
            ])]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_messages() -> Vec<MessageItemV2> {
        vec![
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Markdown("Hello, how are you?".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Markdown("I'm doing well, thanks!".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "read_file".to_string(),
                    input_summary: None,
                    status: crate::messages_v2::ToolStatus::Done,
                },
            ),
        ]
    }

    #[test]
    fn tool_result_preview_is_unicode_safe() {
        let view = ConversationView {
            messages: vec![MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolResult {
                    name: "read".to_string(),
                    content: "中🙂界".repeat(20),
                    is_error: false,
                    plan_dirs: Vec::new(),
                },
            )],
            ..Default::default()
        };
        let text = view.to_text(&Theme::default());
        assert!(
            text.lines
                .iter()
                .any(|line| { line.spans.iter().any(|span| span.content.contains("...")) })
        );
    }

    #[test]
    fn conversation_view_renders_messages() {
        let view = ConversationView {
            messages: sample_messages(),
            ..Default::default()
        };
        let theme = Theme::default();
        let text = view.to_text_for_locale(&theme, Locale::En);
        // 应该有所有 3 条消息的行
        assert!(!text.lines.is_empty());
    }

    #[test]
    fn conversation_view_scroll_behavior() {
        let mut view = ConversationView::new();
        for msg in sample_messages() {
            view.push_message(msg);
        }

        // Auto-scroll should be on by default
        assert!(view.auto_scroll);

        // 向上滚动禁用自动滚动
        view.scroll_up(5);
        assert!(!view.auto_scroll);
        assert_eq!(view.scroll_offset, 5);

        // 滚动到底部重新启用
        view.scroll_to_bottom();
        assert!(view.auto_scroll);
        assert_eq!(view.scroll_offset, 0);
    }

    #[test]
    fn conversation_view_message_fold() {
        let mut view = ConversationView {
            messages: sample_messages(),
            ..Default::default()
        };
        let theme = Theme::default();

        // Fold message 0
        view.toggle_fold(0);
        assert!(view.is_folded(0));
        assert!(!view.is_folded(1));

        let text = view.to_text_for_locale(&theme, Locale::En);
        let content: String = text
            .lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
            .collect();
        assert!(content.contains("collapsed"));

        // Unfold
        view.toggle_fold(0);
        assert!(!view.is_folded(0));
    }

    #[test]
    fn conversation_view_auto_scroll_resets() {
        let mut view = ConversationView::new();
        view.scroll_up(10);
        assert!(!view.auto_scroll);

        // 推送 auto_scroll=false 的消息不应重置
        view.push_message(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Markdown("test".to_string()),
        ));
        assert!(!view.auto_scroll);

        // Enable auto_scroll and push again
        view.auto_scroll = true;
        view.push_message(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Markdown("reply".to_string()),
        ));
        assert!(view.auto_scroll);
        assert_eq!(view.scroll_offset, 0);
    }

    #[test]
    fn role_prefix_v2_works() {
        assert_eq!(MessageRoleV2::User.prefix(), "user");
        assert_eq!(MessageRoleV2::Assistant.prefix(), "assistant");
        assert_eq!(MessageRoleV2::Error.prefix(), "error");
    }
}
