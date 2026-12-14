//! Markdown-to-ratatui conversion.
//!
//! Converts `MarkdownRenderer` output and `SyntaxHighlighter` tokens
//! into `ratatui::text::Text` for rendering in ratatui widgets.

use ratatui::style::{Color as RatatuiColor, Style};
use ratatui::text::{Line, Span, Text};

use crate::syntax_highlight::{HighlightToken, TokenKind};
use crate::views::theme::Theme;

/// Convert shared `UiNode` markdown output into ratatui lines. This keeps the
/// alternate-screen frontend on the same parser, table layout and syntect path
/// as the primary CLI renderer.
pub fn ui_nodes_to_ratatui_lines(nodes: Vec<crate::UiNode>) -> Vec<Line<'static>> {
    nodes.into_iter().flat_map(ui_node_to_lines).collect()
}

fn ui_node_to_lines(node: crate::UiNode) -> Vec<Line<'static>> {
    match node {
        crate::UiNode::Text(text) => {
            let mut content = text.text;
            if let Some(target) = text.hyperlink
                && target != content
            {
                content.push_str(" (");
                content.push_str(&target);
                content.push(')');
            }
            vec![Line::from(Span::styled(
                content,
                crate::views::theme::to_ratatui_style(&text.style),
            ))]
        }
        crate::UiNode::EmptyLine => vec![Line::default()],
        crate::UiNode::Box {
            direction,
            padding_left,
            children,
        } => {
            let padding = " ".repeat(padding_left);
            match direction {
                crate::Direction::Column | crate::Direction::ColumnReverse => children
                    .into_iter()
                    .flat_map(ui_node_to_lines)
                    .map(|mut line| {
                        if !padding.is_empty() {
                            line.spans.insert(0, Span::raw(padding.clone()));
                        }
                        line
                    })
                    .collect(),
                crate::Direction::Row | crate::Direction::RowReverse => {
                    let mut lines = vec![Line::default()];
                    if !padding.is_empty() {
                        lines[0].spans.push(Span::raw(padding.clone()));
                    }
                    for child in children {
                        let mut child_lines = ui_node_to_lines(child);
                        if let Some(first) = child_lines.first_mut() {
                            lines[0].spans.append(&mut first.spans);
                        }
                        for mut extra in child_lines.into_iter().skip(1) {
                            if !padding.is_empty() {
                                extra.spans.insert(0, Span::raw(padding.clone()));
                            }
                            lines.push(extra);
                        }
                    }
                    lines
                }
            }
        }
    }
}

/// Convert a `TokenKind` to a ratatui `Style` using syntax highlighting colors.
pub fn token_kind_style(kind: TokenKind) -> Style {
    match kind {
        TokenKind::Keyword => Style::default().fg(RatatuiColor::Magenta),
        TokenKind::String => Style::default().fg(RatatuiColor::Green),
        TokenKind::Number => Style::default().fg(RatatuiColor::Cyan),
        TokenKind::Comment => Style::default().fg(RatatuiColor::DarkGray),
        TokenKind::Function => Style::default().fg(RatatuiColor::Blue),
        TokenKind::Type => Style::default().fg(RatatuiColor::Cyan),
        TokenKind::Operator => Style::default().fg(RatatuiColor::Yellow),
        TokenKind::Punctuation => Style::default().fg(RatatuiColor::DarkGray),
        TokenKind::Attribute => Style::default().fg(RatatuiColor::Yellow),
        TokenKind::Macro => Style::default().fg(RatatuiColor::Magenta),
        TokenKind::Lifetime => Style::default().fg(RatatuiColor::Red),
        TokenKind::Plain => Style::default(),
    }
}

/// Convert `HighlightToken` list to ratatui `Line`.
pub fn highlight_tokens_to_line(tokens: &[HighlightToken]) -> Line<'_> {
    let spans: Vec<Span<'_>> = tokens
        .iter()
        .map(|t| Span::styled(t.text.clone(), token_kind_style(t.kind)))
        .collect();
    Line::from(spans)
}

/// Convert a code block to ratatui `Text` with syntax highlighting.
pub fn code_block_to_text<'a>(code: &str, language: Option<&str>, theme: &Theme) -> Text<'a> {
    let mut lines: Vec<Line<'_>> = Vec::new();

    // 带有语言标签的标题行
    let lang_label = language.unwrap_or("text");
    lines.push(Line::from(vec![
        Span::styled(format!(" {lang_label} "), theme.dim),
        Span::styled("─".repeat(40.max(lang_label.len() + 4)), theme.dim),
    ]));

    // 带高亮的代码行
    let highlighted = crate::syntax_highlight::render_code_block(code, language, false);
    for mut line in ui_node_to_lines(highlighted) {
        line.spans.insert(0, Span::raw("  "));
        lines.push(line);
    }

    // Footer
    lines.push(Line::from(Span::styled(
        " ────────────────────────────────────",
        theme.dim,
    )));

    Text::from(lines)
}

/// Convert a simple markdown text (already pre-processed by `render_markdown`)
/// to ratatui `Line`. This handles the basic prefix format used in `messages.rs`.
pub fn markdown_line_to_ratatui<'a>(text: &str, role_prefix: &str, theme: &Theme) -> Line<'a> {
    let mut spans: Vec<Span<'a>> = Vec::new();

    // Role prefix
    let prefix_style = match role_prefix {
        "user" => theme.user_msg,
        "assistant" => theme.assistant_msg,
        "system" => theme.system_msg,
        "tool" => theme.tool_msg,
        "thinking" => theme.thinking_msg,
        _ => theme.dim,
    };
    spans.push(Span::styled(format!("{role_prefix}: "), prefix_style));

    // Content — handle inline markdown formatting
    let styled_spans = parse_inline_markdown(text, theme);
    spans.extend(styled_spans);

    Line::from(spans)
}

/// Parse inline markdown formatting (bold, italic, inline code, links)
/// into ratatui `Span`s.
fn parse_inline_markdown<'a>(text: &str, theme: &Theme) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut buf = String::new();

    while i < len {
        // Inline code: `...`
        if chars[i] == '`' && !is_escaped(&chars, i) {
            if !buf.is_empty() {
                spans.push(Span::raw(buf.clone()));
                buf.clear();
            }
            let start = i + 1;
            i += 1;
            while i < len && chars[i] != '`' {
                i += 1;
            }
            let code: String = chars[start..i].iter().collect();
            spans.push(Span::styled(format!(" {code} "), theme.inline_code));
            if i < len {
                i += 1; // skip closing `
            }
            continue;
        }

        // Bold: **...**
        if i + 1 < len && chars[i] == '*' && chars[i + 1] == '*' {
            if !buf.is_empty() {
                spans.push(Span::raw(buf.clone()));
                buf.clear();
            }
            i += 2;
            let start = i;
            while i + 1 < len && !(chars[i] == '*' && chars[i + 1] == '*') {
                i += 1;
            }
            let bold_text: String = chars[start..i].iter().collect();
            spans.push(Span::styled(bold_text, theme.bold));
            if i + 1 < len {
                i += 2; // skip closing **
            }
            continue;
        }

        // Italic: *...*
        if chars[i] == '*' && (i + 1 >= len || chars[i + 1] != '*') {
            if !buf.is_empty() {
                spans.push(Span::raw(buf.clone()));
                buf.clear();
            }
            i += 1;
            let start = i;
            while i < len && chars[i] != '*' {
                i += 1;
            }
            let italic_text: String = chars[start..i].iter().collect();
            spans.push(Span::styled(italic_text, theme.italic));
            if i < len {
                i += 1; // skip closing *
            }
            continue;
        }

        // Link: [text](url)
        if chars[i] == '[' {
            if !buf.is_empty() {
                spans.push(Span::raw(buf.clone()));
                buf.clear();
            }
            i += 1;
            let start = i;
            while i < len && chars[i] != ']' {
                i += 1;
            }
            let link_text: String = chars[start..i].iter().collect();
            if i + 1 < len && chars[i + 1] == '(' {
                i += 2; // skip ](
                let url_start = i;
                while i < len && chars[i] != ')' {
                    i += 1;
                }
                let url: String = chars[url_start..i].iter().collect();
                spans.push(Span::styled(format!("{link_text} ({url})"), theme.link));
                if i < len {
                    i += 1; // skip )
                }
            } else {
                spans.push(Span::styled(link_text, theme.link));
            }
            continue;
        }

        // Heading: # at line start (handled at block level, but strip prefix here)
        buf.push(chars[i]);
        i += 1;
    }

    if !buf.is_empty() {
        spans.push(Span::raw(buf));
    }

    spans
}

fn is_escaped(chars: &[char], pos: usize) -> bool {
    pos > 0 && chars[pos - 1] == '\\'
}

/// Convert a `MessageBlock` (from messages.rs) to ratatui `Text`.
pub fn message_block_to_text<'a>(
    block: &crate::messages::MessageBlock,
    role: crate::messages::MessageRole,
    theme: &Theme,
) -> Text<'a> {
    let prefix = role.prefix();
    match block {
        crate::messages::MessageBlock::Markdown(md) => {
            let rendered = crate::messages::render_markdown(md);
            let lines: Vec<Line<'_>> = rendered
                .iter()
                .map(|line| markdown_line_to_ratatui(line, prefix, theme))
                .collect();
            Text::from(lines)
        }
        crate::messages::MessageBlock::Code { language, code } => {
            let mut text = code_block_to_text(code, Some(language), theme);
            // 在第一行前添加角色前缀
            if let Some(first_line) = text.lines.first_mut() {
                let mut spans = vec![Span::styled(format!("{prefix}: "), theme.dim)];
                spans.extend(first_line.spans.clone());
                *first_line = Line::from(spans);
            }
            text
        }
        crate::messages::MessageBlock::Tool { name, status } => Text::from(Line::from(vec![
            Span::styled(format!("{prefix}: "), theme.dim),
            Span::styled(format!("{name} {status}"), theme.tool_msg),
        ])),
        crate::messages::MessageBlock::Thinking(text) => Text::from(Line::from(vec![
            Span::styled(format!("{prefix}: "), theme.dim),
            Span::styled(text.clone(), theme.thinking_msg),
        ])),
        crate::messages::MessageBlock::Error(text) => Text::from(Line::from(vec![
            Span::styled(format!("{prefix}: "), theme.dim),
            Span::styled(format!("error: {text}"), theme.error_msg),
        ])),
        crate::messages::MessageBlock::Diff { file_path, .. } => Text::from(Line::from(vec![
            Span::styled(format!("{prefix}: "), theme.dim),
            Span::styled(format!("diff: {file_path}"), theme.tool_msg),
        ])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Modifier;

    #[test]
    fn markdown_to_ratatui_conversion() {
        let theme = Theme::default();
        let line = markdown_line_to_ratatui("Hello **world**", "user", &theme);
        // 应至少有 2 个 span：前缀 + 内容
        assert!(line.spans.len() >= 2);
    }

    #[test]
    fn syntax_highlight_to_ratatui_spans() {
        let tokens = vec![
            HighlightToken::new("fn", TokenKind::Keyword),
            HighlightToken::new(" main", TokenKind::Function),
        ];
        let line = highlight_tokens_to_line(&tokens);
        assert_eq!(line.spans.len(), 2);
    }

    #[test]
    fn code_block_to_text_basic() {
        let theme = Theme::default();
        let text = code_block_to_text("let x = 1;", Some("rust"), &theme);
        assert!(!text.lines.is_empty());
    }

    #[test]
    fn inline_code_parsing() {
        let theme = Theme::default();
        let spans = parse_inline_markdown("use `cargo build` to compile", &theme);
        // Should have: "use ", " cargo build ", " to compile"
        assert!(spans.len() >= 3);
    }

    #[test]
    fn bold_parsing() {
        let theme = Theme::default();
        let spans = parse_inline_markdown("this is **bold** text", &theme);
        let has_bold = spans
            .iter()
            .any(|s| s.style.add_modifier.contains(Modifier::BOLD));
        assert!(has_bold);
    }

    #[test]
    fn token_kind_style_mapping() {
        let keyword_style = token_kind_style(TokenKind::Keyword);
        assert_eq!(keyword_style.fg, Some(RatatuiColor::Magenta));

        let comment_style = token_kind_style(TokenKind::Comment);
        assert_eq!(comment_style.fg, Some(RatatuiColor::DarkGray));

        let string_style = token_kind_style(TokenKind::String);
        assert_eq!(string_style.fg, Some(RatatuiColor::Green));
    }
}
