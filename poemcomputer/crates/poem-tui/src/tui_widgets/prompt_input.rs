//! 输入框组件。
//!
//! 渲染文本输入框，支持 Vim 模式指示器和补全面板。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::state::TuiState;
use crate::theme::Theme;

const DEFAULT_PLACEHOLDER: &str = "Type a message or /help";
const COMPLETIONS_TITLE: &str = "Suggestions";

/// 输入框组件。
///
/// 纯渲染组件，不持有状态。
pub struct PromptInput;

impl PromptInput {
    /// 渲染输入框。
    ///
    /// `area` 是渲染区域；`state` 是应用状态；`theme` 是主题。
    pub fn render(area: Rect, buf: &mut Buffer, state: &TuiState, theme: &Theme) {
        let title = poem_i18n::t("tui.input.title");
        let block = theme.block_active(&title);
        let inner = block.inner(area);
        Widget::render(block, area, buf);

        let input_text = if state.current_input.is_empty() {
            DEFAULT_PLACEHOLDER
        } else {
            &state.current_input
        };

        let style = if state.current_input.is_empty() {
            theme.dim
        } else {
            theme.input_box
        };

        // 构建输入行
        let mut spans = vec![Span::styled("> ", theme.title)];

        // 显示输入文本（带光标）
        if state.current_input.is_empty() {
            spans.push(Span::styled(input_text, theme.dim));
        } else {
            let chars: Vec<char> = state.current_input.chars().collect();
            let cursor = state.cursor_position.min(chars.len());

            // 光标前的文本
            let before: String = chars[..cursor].iter().collect();
            spans.push(Span::styled(before, style));

            // 光标位置
            if cursor < chars.len() {
                let cursor_char = chars[cursor].to_string();
                spans.push(Span::styled(
                    cursor_char,
                    style.bg(ratatui::style::Color::White),
                ));
                // 光标后的文本
                let after: String = chars[cursor + 1..].iter().collect();
                spans.push(Span::styled(after, style));
            } else {
                spans.push(Span::styled(" ", style.bg(ratatui::style::Color::White)));
            }
        }

        let line = Line::from(spans);
        let paragraph = Paragraph::new(line).wrap(Wrap { trim: false });
        Widget::render(paragraph, inner, buf);
    }

    /// 渲染输入框（带补全面板）。
    ///
    /// `area` 是渲染区域；`state` 是应用状态；`theme` 是主题；
    /// `completions` 是补全候选列表；`selected_index` 是选中的补全索引。
    pub fn render_with_completions(
        area: Rect,
        buf: &mut Buffer,
        state: &TuiState,
        theme: &Theme,
        completions: &[String],
        selected_index: Option<usize>,
    ) {
        // 如果有补全候选，分割区域
        if !completions.is_empty() && selected_index.is_some() {
            let chunks = ratatui::layout::Layout::default()
                .direction(ratatui::layout::Direction::Vertical)
                .constraints([
                    ratatui::layout::Constraint::Min(3),
                    ratatui::layout::Constraint::Length(completions.len().min(5) as u16 + 2),
                ])
                .split(area);

            // 渲染输入框
            Self::render(chunks[0], buf, state, theme);

            // 渲染补全面板
            let completion_block = theme.block(COMPLETIONS_TITLE);
            let completion_inner = completion_block.inner(chunks[1]);
            Widget::render(completion_block, chunks[1], buf);

            let selected = selected_index.unwrap_or(0);
            let lines: Vec<Line> = completions
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let prefix = if i == selected { "> " } else { "  " };
                    let style = if i == selected {
                        theme.selection
                    } else {
                        theme.dim
                    };
                    Line::from(Span::styled(format!("{prefix}{item}"), style))
                })
                .collect();

            let paragraph = Paragraph::new(lines);
            Widget::render(paragraph, completion_inner, buf);
        } else {
            Self::render(area, buf, state, theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TuiState;

    /// 校验输入框渲染不崩溃（空输入）。
    #[test]
    fn prompt_input_renders_empty() {
        let state = TuiState::new();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 3);
        let mut buf = Buffer::empty(area);
        PromptInput::render(area, &mut buf, &state, &theme);
        let output = format!("{buf:?}");
        assert!(output.contains(DEFAULT_PLACEHOLDER));
        assert!(!output.contains("输入消息"));
    }

    /// 校验输入框渲染不崩溃（有内容）。
    #[test]
    fn prompt_input_renders_with_text() {
        let mut state = TuiState::new();
        state.current_input = "hello".to_string();
        state.cursor_position = 5;
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 3);
        let mut buf = Buffer::empty(area);
        PromptInput::render(area, &mut buf, &state, &theme);
        // 渲染不应崩溃
    }

    /// 校验输入框渲染不崩溃（带补全面板）。
    #[test]
    fn prompt_input_renders_completions() {
        let state = TuiState::new();
        let theme = Theme::default();
        let completions = vec!["/help".to_string(), "/clear".to_string()];
        let area = Rect::new(0, 0, 60, 8);
        let mut buf = Buffer::empty(area);
        PromptInput::render_with_completions(area, &mut buf, &state, &theme, &completions, Some(0));
        let output = format!("{buf:?}");
        assert!(output.contains(COMPLETIONS_TITLE));
        assert!(output.contains("/help"));
    }

    /// 校验输入框渲染不崩溃（无选中补全）。
    #[test]
    fn prompt_input_renders_no_selected_completion() {
        let state = TuiState::new();
        let theme = Theme::default();
        let completions = vec!["/help".to_string()];
        let area = Rect::new(0, 0, 60, 5);
        let mut buf = Buffer::empty(area);
        PromptInput::render_with_completions(area, &mut buf, &state, &theme, &completions, None);
        // 渲染不应崩溃
    }

    /// 校验输入框光标在中间位置。
    #[test]
    fn prompt_input_cursor_middle() {
        let mut state = TuiState::new();
        state.current_input = "hello world".to_string();
        state.cursor_position = 5;
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 3);
        let mut buf = Buffer::empty(area);
        PromptInput::render(area, &mut buf, &state, &theme);
        // 渲染不应崩溃
    }
}
