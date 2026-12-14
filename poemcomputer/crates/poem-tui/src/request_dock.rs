//! OpenCode-style request dock primitives.
//!
//! This module intentionally contains presentation and interaction state only. CLI
//! bridges adapt their existing request types to this model and remain responsible
//! for response conversion and persistence side effects.

use crate::core::{TextStyle, UiNode};
use crate::input::{KeyCode, KeyEvent};
use crate::mouse::{MouseEvent, MouseEventKind};
use crate::theme_opencode as theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Question,
    MultiQuestion,
    Text,
    Confirmation,
    Permission,
    Elicitation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockFocus {
    Tabs,
    Options,
    Input,
    Fields,
    Actions,
    Minimize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockAction {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Tab,
    Toggle,
    Submit,
    Reject,
    Back,
    Minimize,
    Restore,
    ScrollUp,
    ScrollDown,
    InputChar(char),
    Backspace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockOption {
    pub label: String,
    pub description: Option<String>,
    pub disabled: bool,
}

impl DockOption {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: None,
            disabled: false,
        }
    }
    pub fn with_description(mut self, value: impl Into<String>) -> Self {
        self.description = Some(value.into());
        self
    }
    pub fn disabled(mut self, value: bool) -> Self {
        self.disabled = value;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockField {
    pub label: String,
    pub value: String,
    pub description: Option<String>,
    pub required: bool,
    pub invalid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl DockRect {
    pub fn contains(&self, x: usize, y: usize) -> bool {
        x >= self.x
            && x < self.x.saturating_add(self.width)
            && y >= self.y
            && y < self.y.saturating_add(self.height)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockLayout {
    pub outer: DockRect,
    pub content: DockRect,
    pub tabs: Option<DockRect>,
    pub options: Vec<DockRect>,
    pub input: Option<DockRect>,
    pub actions: DockRect,
    pub footer: DockRect,
}

impl DockLayout {
    pub fn calculate(
        width: usize,
        terminal_height: usize,
        requested_height: usize,
        option_count: usize,
    ) -> Self {
        let width = width.max(20);
        let height = requested_height.clamp(5, terminal_height.saturating_sub(2).max(5));
        let y = terminal_height.saturating_sub(height + 2);
        let outer = DockRect {
            x: 0,
            y,
            width,
            height,
        };
        let footer_h = 2.min(height.saturating_sub(1));
        let content_h = height.saturating_sub(footer_h + 1);
        let content = DockRect {
            x: 2,
            y: y + 1,
            width: width.saturating_sub(4),
            height: content_h,
        };
        let tabs = None;
        let options = (0..option_count.min(content_h.saturating_sub(2)))
            .map(|i| DockRect {
                x: content.x,
                y: content.y + 2 + i,
                width: content.width,
                height: 1,
            })
            .collect();
        let input = (option_count == 0).then_some(DockRect {
            x: content.x,
            y: content.y + content_h.saturating_sub(2),
            width: content.width,
            height: 1,
        });
        let actions = DockRect {
            x: content.x,
            y: y + height.saturating_sub(footer_h),
            width: content.width,
            height: 1,
        };
        let footer = DockRect {
            x: 0,
            y: y + height.saturating_sub(footer_h),
            width,
            height: footer_h,
        };
        Self {
            outer,
            content,
            tabs,
            options,
            input,
            actions,
            footer,
        }
    }

    pub fn hit_test(&self, x: usize, y: usize) -> Option<DockHitTarget> {
        if !self.outer.contains(x, y) {
            return None;
        }
        for (index, rect) in self.options.iter().enumerate() {
            if rect.contains(x, y) {
                return Some(DockHitTarget::Option(index));
            }
        }
        if self.input.is_some_and(|r| r.contains(x, y)) {
            return Some(DockHitTarget::Input);
        }
        if self.actions.contains(x, y) {
            return Some(DockHitTarget::Actions);
        }
        Some(DockHitTarget::Dock)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockHitTarget {
    Dock,
    Option(usize),
    Input,
    Actions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestDockState {
    pub request_id: String,
    pub kind: RequestKind,
    pub title: String,
    pub description: String,
    pub options: Vec<DockOption>,
    pub fields: Vec<DockField>,
    pub selected: Vec<usize>,
    pub cursor: usize,
    pub field_cursor: usize,
    pub input: String,
    pub focus: DockFocus,
    pub current_tab: usize,
    pub tab_count: usize,
    pub error: Option<String>,
    pub minimized: bool,
    pub scroll: usize,
    pub submitting: bool,
}

impl RequestDockState {
    pub fn new(id: impl Into<String>, kind: RequestKind, title: impl Into<String>) -> Self {
        Self {
            request_id: id.into(),
            kind,
            title: title.into(),
            description: String::new(),
            options: Vec::new(),
            fields: Vec::new(),
            selected: Vec::new(),
            cursor: 0,
            field_cursor: 0,
            input: String::new(),
            focus: DockFocus::Options,
            current_tab: 0,
            tab_count: 1,
            error: None,
            minimized: false,
            scroll: 0,
            submitting: false,
        }
    }
    pub fn selected(&self, index: usize) -> bool {
        self.selected.contains(&index)
    }
    pub fn set_error(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
    }
    pub fn clear_error(&mut self) {
        self.error = None;
    }
    pub fn apply_action(&mut self, action: DockAction) {
        self.clear_error();
        match action {
            DockAction::Up => self.move_cursor(-1),
            DockAction::Down => self.move_cursor(1),
            DockAction::Home => self.cursor = 0,
            DockAction::End => self.cursor = self.options.len().saturating_sub(1),
            DockAction::Left => self.current_tab = self.current_tab.saturating_sub(1),
            DockAction::Right => {
                self.current_tab = (self.current_tab + 1).min(self.tab_count.saturating_sub(1))
            }
            DockAction::Tab => {
                self.focus = match self.focus {
                    DockFocus::Options => DockFocus::Input,
                    DockFocus::Input => DockFocus::Actions,
                    DockFocus::Actions => DockFocus::Options,
                    x => x,
                }
            }
            DockAction::Toggle => self.toggle_current(),
            DockAction::InputChar(c) => self.input.push(c),
            DockAction::Backspace => {
                self.input.pop();
            }
            DockAction::ScrollUp => self.scroll = self.scroll.saturating_sub(1),
            DockAction::ScrollDown => self.scroll = self.scroll.saturating_add(1),
            DockAction::Minimize => self.minimized = true,
            DockAction::Restore => self.minimized = false,
            DockAction::Back => self.current_tab = self.current_tab.saturating_sub(1),
            DockAction::Reject => self.error = Some("Cancelled".into()),
            DockAction::Submit => self.validate_submit(),
        }
    }
    fn move_cursor(&mut self, delta: i32) {
        if self.options.is_empty() {
            return;
        }
        let max = self.options.len() - 1;
        self.cursor = if delta < 0 {
            self.cursor.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            (self.cursor + delta as usize).min(max)
        };
    }
    fn toggle_current(&mut self) {
        if self.options.get(self.cursor).is_some_and(|o| o.disabled) {
            return;
        }
        if self.kind == RequestKind::MultiQuestion {
            if let Some(pos) = self.selected.iter().position(|i| *i == self.cursor) {
                self.selected.remove(pos);
            } else {
                self.selected.push(self.cursor);
            }
        }
    }
    fn validate_submit(&mut self) {
        if self.kind == RequestKind::MultiQuestion && self.selected.is_empty() {
            self.error = Some("Select at least one answer before confirming".into());
        } else if matches!(self.kind, RequestKind::Text | RequestKind::Elicitation)
            && self.input.trim().is_empty()
        {
            self.error = Some("Enter an answer before confirming".into());
        } else {
            self.submitting = true;
        }
    }
    pub fn apply_key(&mut self, event: &KeyEvent) -> bool {
        let action = match event.code {
            KeyCode::Up => Some(DockAction::Up),
            KeyCode::Down => Some(DockAction::Down),
            KeyCode::Left => Some(DockAction::Left),
            KeyCode::Right => Some(DockAction::Right),
            KeyCode::Home => Some(DockAction::Home),
            KeyCode::End => Some(DockAction::End),
            KeyCode::Tab => Some(DockAction::Tab),
            KeyCode::Enter => Some(DockAction::Submit),
            KeyCode::Escape => Some(DockAction::Reject),
            KeyCode::Backspace => Some(DockAction::Backspace),
            KeyCode::Char(' ') => Some(DockAction::Toggle),
            KeyCode::Char('j') => Some(DockAction::Down),
            KeyCode::Char('k') => Some(DockAction::Up),
            KeyCode::Char(c) if self.focus == DockFocus::Input => Some(DockAction::InputChar(c)),
            _ => None,
        };
        if let Some(action) = action {
            self.apply_action(action);
            true
        } else {
            false
        }
    }
    pub fn apply_mouse(&mut self, event: &MouseEvent, layout: &DockLayout) -> bool {
        match event.kind {
            MouseEventKind::ScrollUp => self.apply_action(DockAction::ScrollUp),
            MouseEventKind::ScrollDown => self.apply_action(DockAction::ScrollDown),
            MouseEventKind::Press(_) | MouseEventKind::Release(_) => {
                if let Some(DockHitTarget::Option(i)) = layout.hit_test(event.x, event.y) {
                    self.cursor = i;
                    self.focus = DockFocus::Options;
                }
            }
            _ => return false,
        }
        true
    }
    pub fn render(
        &self,
        terminal_width: usize,
        terminal_height: usize,
        queued: usize,
    ) -> (UiNode, DockLayout) {
        let height = if self.minimized {
            4
        } else {
            (7 + self.options.len() * 2 + self.fields.len() * 2)
                .min(terminal_height.saturating_sub(2).max(5))
        };
        let layout =
            DockLayout::calculate(terminal_width, terminal_height, height, self.options.len());
        if self.minimized {
            return (
                UiNode::column(vec![UiNode::styled_text(
                    format!(
                        "{} {}  ({} queued)  [restore]",
                        theme::BORDER_LEFT,
                        self.title,
                        queued
                    ),
                    TextStyle::color_with_background(theme::primary(), theme::background_panel()),
                )]),
                layout,
            );
        }
        let mut rows = vec![UiNode::styled_text(
            format!("{} {}", theme::BORDER_LEFT, self.title),
            TextStyle::color_with_background(theme::accent(), theme::background_panel()),
        )];
        if !self.description.is_empty() {
            rows.push(UiNode::styled_text(
                format!("  {}", self.description),
                TextStyle::color(theme::text_muted()),
            ));
        }
        if self.tab_count > 1 {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.397e08a712e4",
                    &[
                        ("p0", &format!("{}", self.current_tab + 1)),
                        ("p1", &format!("{}", self.tab_count)),
                    ],
                ),
                TextStyle::color(theme::text_muted()),
            ));
        }
        for (i, option) in self
            .options
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(layout.options.len())
        {
            let marker = if self.kind == RequestKind::MultiQuestion {
                format!("[{}]", if self.selected(i) { "✓" } else { " " })
            } else {
                format!("{}.", i + 1)
            };
            let style = if i == self.cursor {
                TextStyle::color_with_background(theme::secondary(), theme::background_element())
            } else if self.selected(i) {
                TextStyle::color(theme::success())
            } else if option.disabled {
                TextStyle::color(theme::text_muted())
            } else {
                TextStyle::color(theme::text())
            };
            rows.push(UiNode::styled_text(
                format!(
                    "  {marker} {}{}",
                    option.label,
                    option
                        .description
                        .as_deref()
                        .map(|d| format!(" — {d}"))
                        .unwrap_or_default()
                ),
                style,
            ));
        }
        if matches!(self.kind, RequestKind::Text | RequestKind::Elicitation) {
            rows.push(UiNode::styled_text(
                format!(
                    "  {}",
                    if self.input.is_empty() {
                        poem_i18n::t("tui.label.8666026a31fa")
                    } else {
                        self.input.clone()
                    }
                ),
                TextStyle::color_with_background(
                    if self.input.is_empty() {
                        theme::text_muted()
                    } else {
                        theme::text()
                    },
                    theme::background_element(),
                ),
            ));
        }
        if let Some(error) = &self.error {
            rows.push(UiNode::styled_text(
                format!("  {} {}", theme::ICON_ERROR, error),
                TextStyle::color(theme::error()),
            ));
        }
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.fd39374d2489", &[("p0", &format!("{}", queued))]),
            TextStyle::color_with_background(theme::text_muted(), theme::background_element()),
        ));
        (UiNode::column(rows), layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_is_bounded() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let l = DockLayout::calculate(80, 24, 40, 4);
        assert!(l.outer.height <= 22);
        assert!(l.outer.width == 80);
    }
    #[test]
    fn multi_select_is_stable() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut s = RequestDockState::new("x", RequestKind::MultiQuestion, "Pick");
        s.options = vec![DockOption::new("a"), DockOption::new("b")];
        s.apply_action(DockAction::Toggle);
        s.apply_action(DockAction::Down);
        s.apply_action(DockAction::Toggle);
        assert_eq!(s.selected, vec![0, 1]);
    }
    #[test]
    fn empty_multi_selection_is_rejected() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut s = RequestDockState::new("x", RequestKind::MultiQuestion, "Pick");
        s.options.push(DockOption::new("a"));
        s.apply_action(DockAction::Submit);
        assert!(!s.submitting && s.error.is_some());
    }
}
