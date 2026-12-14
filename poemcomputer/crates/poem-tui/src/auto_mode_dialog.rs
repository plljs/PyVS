//! 自动模式确认对话框。
//!
//! 提供自动模式启用前的确认提示。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{t, t_with_params};

/// 自动模式对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct AutoModeDialogState {
    /// 是否打开。
    pub open: bool,
    /// 是否已确认。
    pub confirmed: bool,
    /// 选中的选项。
    pub selected: usize,
    /// 警告信息。
    pub warnings: Vec<String>,
}

impl AutoModeDialogState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            open: false,
            confirmed: false,
            selected: 0,
            warnings: vec![t("autoMode.warning1"), t("autoMode.warning2")],
        }
    }

    /// 打开。
    pub fn open(&mut self) {
        self.open = true;
        self.confirmed = false;
        self.selected = 0;
    }

    /// 确认。
    pub fn confirm(&mut self) {
        self.confirmed = true;
        self.open = false;
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.open = false;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            t("autoMode.title"),
            TextStyle::color(TuiColor::Warning),
        ));
        rows.push(UiNode::EmptyLine);

        for warning in &self.warnings {
            rows.push(UiNode::styled_text(
                format!("  • {}", warning),
                TextStyle::default(),
            ));
        }

        rows.push(UiNode::EmptyLine);

        let enable_label = t("autoMode.enable");
        let cancel_label = t("autoMode.cancel");
        let options = [enable_label.as_str(), cancel_label.as_str()];
        for (i, label) in options.iter().enumerate() {
            let prefix = if i == self.selected { "> " } else { "  " };
            let style = if i == self.selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(*label, style),
            ]));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(t("autoMode.footer"), TextStyle::dim()));

        UiNode::column(rows)
    }
}

impl Default for AutoModeDialogState {
    fn default() -> Self {
        Self::new()
    }
}

/// 跳过权限模式对话框。
#[derive(Debug, Clone, PartialEq)]
pub struct BypassPermissionsDialogState {
    /// 是否打开。
    pub open: bool,
    /// 是否已确认。
    pub confirmed: bool,
    /// 选中的选项。
    pub selected: usize,
    /// 输入的确认文本。
    pub confirm_text: String,
    /// 要求输入的文本。
    pub required_text: String,
}

impl BypassPermissionsDialogState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            open: false,
            confirmed: false,
            selected: 0,
            confirm_text: String::new(),
            required_text: t("bypassPermissions.requiredText"),
        }
    }

    /// 打开。
    pub fn open(&mut self) {
        self.open = true;
        self.confirmed = false;
        self.confirm_text.clear();
    }

    /// 输入字符。
    pub fn input_char(&mut self, c: char) {
        self.confirm_text.push(c);
    }

    /// 删除字符。
    pub fn backspace(&mut self) {
        self.confirm_text.pop();
    }

    /// 尝试确认。
    pub fn try_confirm(&mut self) {
        if self.confirm_text == self.required_text {
            self.confirmed = true;
            self.open = false;
        }
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.open = false;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        UiNode::column(vec![
            UiNode::styled_text(
                t("bypassPermissions.title"),
                TextStyle::color(TuiColor::Error),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(t("bypassPermissions.warning"), TextStyle::default()),
            UiNode::styled_text(
                format!("  • {}", t("bypassPermissions.item1")),
                TextStyle::default(),
            ),
            UiNode::styled_text(
                format!("  • {}", t("bypassPermissions.item2")),
                TextStyle::default(),
            ),
            UiNode::styled_text(
                format!("  • {}", t("bypassPermissions.item3")),
                TextStyle::default(),
            ),
            UiNode::EmptyLine,
            UiNode::styled_text(
                t_with_params(
                    "bypassPermissions.prompt",
                    &[("required_text", self.required_text.as_str())],
                ),
                TextStyle::color(TuiColor::Warning),
            ),
            UiNode::styled_text(format!("> {}", self.confirm_text), TextStyle::default()),
            UiNode::EmptyLine,
            UiNode::styled_text(t("bypassPermissions.footer"), TextStyle::dim()),
        ])
    }
}

impl Default for BypassPermissionsDialogState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_mode_dialog() {
        let mut state = AutoModeDialogState::new();
        assert!(!state.open);
        state.open();
        assert!(state.open);
        state.confirm();
        assert!(state.confirmed);
    }

    #[test]
    fn auto_mode_cancel() {
        let mut state = AutoModeDialogState::new();
        state.open();
        state.cancel();
        assert!(!state.open);
    }

    #[test]
    fn auto_mode_render() {
        let mut state = AutoModeDialogState::new();
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(70, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains(t("autoMode.title").as_str()));
        assert!(output.contains(t("autoMode.enable").as_str()));
    }

    #[test]
    fn bypass_permissions_dialog() {
        let mut state = BypassPermissionsDialogState::new();
        state.open();
        assert!(state.open);
        state.cancel();
        assert!(!state.open);
    }

    #[test]
    fn bypass_permissions_confirm() {
        let mut state = BypassPermissionsDialogState::new();
        state.open();
        for c in state.required_text.clone().chars() {
            state.input_char(c);
        }
        state.try_confirm();
        assert!(state.confirmed);
    }

    #[test]
    fn bypass_permissions_wrong_text() {
        let mut state = BypassPermissionsDialogState::new();
        state.open();
        state.input_char('x');
        state.try_confirm();
        assert!(!state.confirmed);
    }

    #[test]
    fn bypass_permissions_render() {
        let mut state = BypassPermissionsDialogState::new();
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(70, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains(t("bypassPermissions.title").as_str()));
        assert!(output.contains(state.required_text.as_str()));
    }
}
