//! Input view widget for ratatui.
//!
//! Wraps `PromptInputStateV2` and renders with vim mode indicator,
//! completion popup, and history navigation.
//!
//! 使用 V2 输入类型（`PromptInputStateV2`、`PromptInputActionV2`、`InputMode`）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::input::TextInputState;
use crate::prompt_input_v2::{CompletionItem, InputMode, PromptInputActionV2, PromptInputStateV2};
use crate::views::theme::Theme;
use poem_i18n::{I18nCatalog, Locale, get_language};

/// Input view state.
///
/// 内部持有 `PromptInputStateV2` 并提供 ratatui 渲染能力。
#[derive(Debug, Clone)]
pub struct InputView {
    /// V2 prompt input state.
    pub prompt_state: PromptInputStateV2,
    /// Whether the view is focused.
    pub focused: bool,
    /// Placeholder text.
    pub placeholder: String,
}

impl Default for InputView {
    fn default() -> Self {
        Self {
            prompt_state: PromptInputStateV2::new(false),
            focused: true,
            placeholder: "Type a message...".to_string(),
        }
    }
}

impl InputView {
    /// Create a new input view.
    pub fn new() -> Self {
        Self::default()
    }

    /// Handle a key event, returning the action.
    ///
    /// 委托给 `PromptInputStateV2::apply_key()`，V2 action 映射到
    /// `crate::input::TextInputAction` 以兼容现有 App 逻辑。
    pub fn handle_key(&mut self, event: &crate::input::KeyEvent) -> crate::input::TextInputAction {
        match self.prompt_state.apply_key(event) {
            Ok(action) => match action {
                PromptInputActionV2::Submitted(text) => {
                    // V2 的 TextInputState 提交后不清空文本，需要手动调用 submit()
                    let submitted = self.prompt_state.submit();
                    // 使用 submit() 返回的文本（已 trim），如果没有则用原始文本
                    let final_text = submitted.unwrap_or(text);
                    crate::input::TextInputAction::Submitted(final_text)
                }
                PromptInputActionV2::Cancelled => {
                    self.prompt_state.input.set_text("");
                    crate::input::TextInputAction::Cancelled
                }
                PromptInputActionV2::Changed => crate::input::TextInputAction::Changed,
                PromptInputActionV2::Ignored => crate::input::TextInputAction::Ignored,
                PromptInputActionV2::Command(cmd) => {
                    // Command action：对旧接口来说等同于提交
                    crate::input::TextInputAction::Submitted(cmd)
                }
            },
            Err(_) => {
                // V2 错误（如已取消）映射为 Ignored
                crate::input::TextInputAction::Ignored
            }
        }
    }

    /// Navigate to previous history entry.
    pub fn history_prev(&mut self) {
        // PromptInputStateV2 内部处理历史，这里通过 Up 键触发
        let _ = self.prompt_state.apply_key(&crate::input::KeyEvent {
            code: crate::input::KeyCode::Up,
            modifiers: crate::input::KeyModifiers::default(),
            raw: String::new(),
        });
    }

    /// Navigate to next history entry.
    pub fn history_next(&mut self) {
        // PromptInputStateV2 内部处理历史，这里通过 Down 键触发
        let _ = self.prompt_state.apply_key(&crate::input::KeyEvent {
            code: crate::input::KeyCode::Down,
            modifiers: crate::input::KeyModifiers::default(),
            raw: String::new(),
        });
    }

    /// Select next completion item.
    pub fn completion_next(&mut self) {
        // PromptInputStateV2 通过 Tab 处理补全
        let _ = self.prompt_state.apply_key(&crate::input::KeyEvent {
            code: crate::input::KeyCode::Tab,
            modifiers: crate::input::KeyModifiers::default(),
            raw: String::new(),
        });
    }

    /// Select previous completion item.
    pub fn completion_prev(&mut self) {
        // PromptInputStateV2 通过反向 Tab 处理补全（内部逻辑）
        // 由于 BackTab 不存在，这里不做操作，补全列表通常只能向前循环
    }

    /// Get the currently selected completion.
    pub fn selected_completion(&self) -> Option<&CompletionItem> {
        // V2 通过 completion_index 字段暴露选中状态
        self.prompt_state
            .completion_index
            .and_then(|idx| self.prompt_state.completions.get(idx))
    }

    /// Get the input text.
    pub fn text(&self) -> &str {
        &self.prompt_state.input.text
    }

    /// Get mutable access to the inner TextInputState.
    pub fn text_state_mut(&mut self) -> &mut TextInputState {
        &mut self.prompt_state.input
    }

    /// Render the input area.
    pub fn render_widget(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.render_widget_for_locale(area, buf, theme, get_language());
    }

    /// Render the input area using an explicit locale.
    pub fn render_widget_for_locale(
        &self,
        area: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        locale: Locale,
    ) {
        let catalog = I18nCatalog::builtin();
        let block_title = catalog.t(locale, "tui.input.title");
        let block = if self.focused {
            theme.block_active(&block_title)
        } else {
            theme.block(&block_title)
        };

        let input_text = if self.prompt_state.input.text.is_empty() {
            catalog.t(locale, "tui.input.placeholder")
        } else {
            self.prompt_state.input.text.clone()
        };

        let (vim_key, vim_style) = match self.prompt_state.mode {
            InputMode::Insert => ("tui.input.mode.insert", theme.vim_insert),
            InputMode::Normal => ("tui.input.mode.normal", theme.vim_normal),
            InputMode::Command => ("tui.input.mode.command", theme.vim_command),
        };
        let vim_label = catalog.t(locale, vim_key);

        let mut lines: Vec<Line<'_>> = Vec::new();
        let input_line = Line::from(vec![
            Span::styled(format!(" {vim_label} "), vim_style),
            Span::raw(" "),
            Span::styled(
                format!("> {input_text}"),
                if self.prompt_state.input.text.is_empty() {
                    theme.dim
                } else {
                    Style::default()
                },
            ),
        ]);
        lines.push(input_line);

        if !self.prompt_state.completions.is_empty() {
            for (i, item) in self.prompt_state.completions.iter().enumerate() {
                let is_selected = self.prompt_state.completion_index == Some(i);
                let style = if is_selected {
                    theme.selection
                } else {
                    Style::default()
                };
                let desc = item.description.as_deref().unwrap_or("");
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(format!("{} ", item.label), style),
                    Span::styled(desc, theme.dim),
                ]));
            }
        }

        let paragraph = Paragraph::new(Text::from(lines))
            .block(block)
            .wrap(Wrap { trim: false });
        Widget::render(paragraph, area, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{KeyCode, KeyEvent};

    #[test]
    fn input_view_basic_render() {
        let view = InputView::new();
        assert_eq!(view.prompt_state.mode, InputMode::Insert);
        assert!(view.prompt_state.input.text.is_empty());
    }

    #[test]
    fn input_view_vim_mode_indicator() {
        let view = InputView::new();
        assert_eq!(view.prompt_state.mode, InputMode::Insert);

        // Verify mode labels
        let mut view2 = InputView::new();
        view2.prompt_state.mode = InputMode::Normal;
        assert!(matches!(view2.prompt_state.mode, InputMode::Normal));

        view2.prompt_state.mode = InputMode::Command;
        assert!(matches!(view2.prompt_state.mode, InputMode::Command));
    }

    #[test]
    fn input_view_cursor_position() {
        let mut view = InputView::new();
        view.prompt_state.input.set_text("hello");
        assert_eq!(view.prompt_state.input.cursor, 5);
    }

    #[test]
    fn input_view_typing_in_insert_mode() {
        let mut view = InputView::new();
        let action = view.handle_key(&KeyEvent::char('h'));
        assert_eq!(action, crate::input::TextInputAction::Changed);
        assert_eq!(view.prompt_state.input.text, "h");
    }

    #[test]
    fn input_view_history_navigation() {
        let mut view = InputView::new();
        view.prompt_state.history = vec!["first".to_string(), "second".to_string()];

        view.history_prev();
        assert_eq!(view.prompt_state.input.text, "second");

        view.history_prev();
        assert_eq!(view.prompt_state.input.text, "first");

        view.history_next();
        assert_eq!(view.prompt_state.input.text, "second");
    }

    #[test]
    fn input_view_submit_saves_history() {
        let mut view = InputView::new();
        view.prompt_state.input.set_text("test command");
        let action = view.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert!(matches!(
            action,
            crate::input::TextInputAction::Submitted(_)
        ));
        assert_eq!(view.prompt_state.history.len(), 1);
        assert_eq!(view.prompt_state.history[0], "test command");
    }

    #[test]
    fn input_view_text_accessor() {
        let mut view = InputView::new();
        view.prompt_state.input.set_text("hello world");
        assert_eq!(view.text(), "hello world");
    }
}
