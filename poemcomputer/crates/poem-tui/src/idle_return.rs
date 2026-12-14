//! 空闲返回对话框。
//!
//! 提供长时间空闲后的返回提示。

use crate::{TextStyle, TuiColor, UiNode};

/// 空闲返回动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleReturnAction {
    /// 继续当前会话。
    Continue,
    /// 作为新会话发送。
    Clear,
    /// 仅关闭本次提示。
    Dismiss,
    /// 不再提示。
    Never,
}

/// 空闲返回状态。
#[derive(Debug, Clone, PartialEq)]
pub struct IdleReturnState {
    /// 空闲时长（秒）。
    pub idle_secs: u64,
    /// 是否显示对话框。
    pub open: bool,
    /// 是否已确认。
    pub confirmed: bool,
    /// 提示消息。
    pub message: String,
    /// 当前总输入 token 数。
    pub total_input_tokens: u64,
    /// 当前选中的操作。
    pub selected: usize,
    /// 已选择的操作结果。
    pub action: Option<IdleReturnAction>,
}

impl IdleReturnState {
    /// 创建空闲返回状态。
    pub fn new() -> Self {
        Self {
            idle_secs: 0,
            open: false,
            confirmed: false,
            message: "You've been away for a while".to_string(),
            total_input_tokens: 0,
            selected: 0,
            action: None,
        }
    }

    /// 更新空闲时间。
    pub fn update(&mut self, secs: u64) {
        self.idle_secs = secs;
        if secs >= 300 && !self.confirmed {
            self.open = true;
        }
    }

    /// 更新空闲时间和当前上下文 token 数。
    pub fn update_with_tokens(&mut self, secs: u64, total_input_tokens: u64) {
        self.total_input_tokens = total_input_tokens;
        self.update(secs);
    }

    /// 确认返回。
    pub fn confirm(&mut self) {
        self.action = Some(match self.selected {
            1 => IdleReturnAction::Clear,
            2 => IdleReturnAction::Never,
            _ => IdleReturnAction::Continue,
        });
        self.confirmed = true;
        self.open = false;
    }

    /// 关闭。
    pub fn close(&mut self) {
        self.action = Some(IdleReturnAction::Dismiss);
        self.open = false;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if !self.open {
            return;
        }
        match event.code {
            crate::KeyCode::Enter => self.confirm(),
            crate::KeyCode::Escape => self.close(),
            crate::KeyCode::Char('c') if event.modifiers.ctrl => self.close(),
            crate::KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
            }
            crate::KeyCode::Down => {
                self.selected = (self.selected + 1).min(2);
            }
            _ => {}
        }
    }

    /// 格式化时长。
    fn format_duration(secs: u64) -> String {
        if secs < 60 {
            "< 1m".to_string()
        } else if secs < 3600 {
            format!("{}m", secs / 60)
        } else {
            let hours = secs / 3600;
            let minutes = (secs % 3600) / 60;
            if minutes == 0 {
                format!("{hours}h")
            } else {
                format!("{hours}h {minutes}m")
            }
        }
    }

    /// 格式化 token 数量。
    fn format_tokens(tokens: u64) -> String {
        if tokens >= 1_000_000 {
            format!("{:.1}M", tokens as f64 / 1_000_000.0)
        } else if tokens >= 1_000 {
            format!("{:.1}K", tokens as f64 / 1_000.0)
        } else {
            tokens.to_string()
        }
    }

    /// 渲染对话框。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = vec![
            UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.c904c84ae169",
                    &[
                        ("p0", &format!("{}", Self::format_duration(self.idle_secs))),
                        (
                            "p1",
                            &format!("{}", Self::format_tokens(self.total_input_tokens)),
                        ),
                    ],
                ),
                TextStyle::bold(),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(poem_i18n::t("tui.text.d8cdb6a4f65c"), TextStyle::default()),
            UiNode::EmptyLine,
        ];

        let options = [
            poem_i18n::t("tui.label.0d1ffb9c7538"),
            poem_i18n::t("tui.label.a8f7abed5013"),
            poem_i18n::t("tui.label.499b628010b7"),
        ];
        for (index, label) in options.iter().enumerate() {
            let selected = index == self.selected;
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::styled_text(
                format!("{}{}", if selected { "> " } else { "  " }, label),
                style,
            ));
        }
        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.6cef6031d7b3"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

impl Default for IdleReturnState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_return_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = IdleReturnState::new();
        assert!(!state.open);
        assert_eq!(state.idle_secs, 0);
    }

    #[test]
    fn idle_return_update() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = IdleReturnState::new();
        state.update(100);
        assert!(!state.open);
        state.update(300);
        assert!(state.open);
    }

    #[test]
    fn idle_return_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = IdleReturnState::new();
        state.update(300);
        state.confirm();
        assert!(state.confirmed);
        assert!(!state.open);
    }

    #[test]
    fn idle_return_close() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = IdleReturnState::new();
        state.update(300);
        state.close();
        assert!(!state.open);
    }

    #[test]
    fn idle_return_format() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(IdleReturnState::format_duration(30), "< 1m");
        assert_eq!(IdleReturnState::format_duration(120), "2m");
        assert_eq!(IdleReturnState::format_duration(7200), "2h");
        assert_eq!(IdleReturnState::format_duration(7500), "2h 5m");
    }

    #[test]
    fn idle_return_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = IdleReturnState::new();
        state.update_with_tokens(600, 12_500);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("You've been away 10m"));
        assert!(output.contains("12.5K tokens"));
        assert!(output.contains("Continue this conversation"));
        assert!(output.contains("Send message as a new conversation"));
        assert!(output.contains("Don't ask me again"));
    }

    #[test]
    fn idle_return_selects_clear_action() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = IdleReturnState::new();
        state.update(600);
        state.apply_key(&crate::KeyEvent::plain(crate::KeyCode::Down));
        state.apply_key(&crate::KeyEvent::plain(crate::KeyCode::Enter));
        assert_eq!(state.action, Some(IdleReturnAction::Clear));
        assert!(state.confirmed);
        assert!(!state.open);
    }

    #[test]
    fn idle_return_escape_dismisses() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = IdleReturnState::new();
        state.update(600);
        state.apply_key(&crate::KeyEvent::plain(crate::KeyCode::Escape));
        assert_eq!(state.action, Some(IdleReturnAction::Dismiss));
        assert!(!state.confirmed);
        assert!(!state.open);
    }
}
