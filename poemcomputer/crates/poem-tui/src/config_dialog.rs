//! 配置和设置对话框。
//!
//! 提供无效配置和设置的提示对话框。

use crate::{TextStyle, TuiColor, UiNode};

/// 配置错误。
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    /// 字段名。
    pub field: String,
    /// 错误消息。
    pub message: String,
    /// 建议修复。
    pub suggestion: Option<String>,
}

impl ConfigError {
    /// 创建。
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
            suggestion: None,
        }
    }

    /// 设置建议。
    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }
}

/// 无效配置对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct InvalidConfigDialogState {
    /// 是否打开。
    pub open: bool,
    /// 错误列表。
    pub errors: Vec<ConfigError>,
    /// 配置文件路径。
    pub config_path: String,
}

impl InvalidConfigDialogState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            open: false,
            errors: Vec::new(),
            config_path: String::new(),
        }
    }

    /// 打开。
    pub fn open(&mut self, path: impl Into<String>, errors: Vec<ConfigError>) {
        self.open = true;
        self.config_path = path.into();
        self.errors = errors;
    }

    /// 关闭。
    pub fn close(&mut self) {
        self.open = false;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.c44582849dcd"),
            TextStyle::color(TuiColor::Error),
        ));
        rows.push(UiNode::styled_text(
            format!("File: {}", self.config_path),
            TextStyle::dim(),
        ));
        rows.push(UiNode::EmptyLine);

        for error in &self.errors {
            rows.push(UiNode::row(vec![
                UiNode::styled_text("✗ ", TextStyle::color(TuiColor::Error)),
                UiNode::styled_text(
                    format!("{}: ", error.field),
                    TextStyle::color(TuiColor::Suggestion),
                ),
                UiNode::styled_text(&error.message, TextStyle::default()),
            ]));
            if let Some(ref suggestion) = error.suggestion {
                rows.push(UiNode::styled_text(
                    format!("  → {}", suggestion),
                    TextStyle::dim(),
                ));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.b0f980b8aff1"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

impl Default for InvalidConfigDialogState {
    fn default() -> Self {
        Self::new()
    }
}

/// 无效设置对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct InvalidSettingsDialogState {
    /// 是否打开。
    pub open: bool,
    /// 设置名称。
    pub setting_name: String,
    /// 当前值。
    pub current_value: String,
    /// 期望值。
    pub expected: String,
}

impl InvalidSettingsDialogState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            open: false,
            setting_name: String::new(),
            current_value: String::new(),
            expected: String::new(),
        }
    }

    /// 打开。
    pub fn open(
        &mut self,
        name: impl Into<String>,
        current: impl Into<String>,
        expected: impl Into<String>,
    ) {
        self.open = true;
        self.setting_name = name.into();
        self.current_value = current.into();
        self.expected = expected.into();
    }

    /// 关闭。
    pub fn close(&mut self) {
        self.open = false;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        UiNode::column(vec![
            UiNode::styled_text(
                poem_i18n::t("tui.text.e61e689ffb7c"),
                TextStyle::color(TuiColor::Error),
            ),
            UiNode::EmptyLine,
            UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.text.76cb45dd4e34"), TextStyle::default()),
                UiNode::styled_text(&self.setting_name, TextStyle::color(TuiColor::Suggestion)),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.text.f15606998395"), TextStyle::default()),
                UiNode::styled_text(&self.current_value, TextStyle::color(TuiColor::Error)),
            ]),
            UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.text.9e294730cc88"), TextStyle::default()),
                UiNode::styled_text(&self.expected, TextStyle::color(TuiColor::Success)),
            ]),
            UiNode::EmptyLine,
            UiNode::styled_text(poem_i18n::t("tui.text.b0f980b8aff1"), TextStyle::dim()),
        ])
    }
}

impl Default for InvalidSettingsDialogState {
    fn default() -> Self {
        Self::new()
    }
}

/// Worktree 退出对话框。
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeExitDialogState {
    /// 是否打开。
    pub open: bool,
    /// 未提交的更改数。
    pub uncommitted_changes: usize,
    /// 选中的选项。
    pub selected: usize,
}

impl WorktreeExitDialogState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            open: false,
            uncommitted_changes: 0,
            selected: 0,
        }
    }

    /// 打开。
    pub fn open(&mut self, changes: usize) {
        self.open = true;
        self.uncommitted_changes = changes;
        self.selected = 0;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.c533e7e88fa7"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.uncommitted_changes > 0 {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.0499d484e850",
                    &[("p0", &format!("{}", self.uncommitted_changes))],
                ),
                TextStyle::color(TuiColor::Warning),
            ));
            rows.push(UiNode::EmptyLine);
        }

        let options = [
            poem_i18n::t("tui.config.keepWorktree"),
            poem_i18n::t("tui.config.removeWorktree"),
            poem_i18n::t("ui.text.2cd0f3be8738"),
        ];
        for (i, label) in options.iter().enumerate() {
            let prefix = if i == self.selected { "> " } else { "  " };
            let style = if i == self.selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(label.clone(), style),
            ]));
        }

        UiNode::column(rows)
    }
}

impl Default for WorktreeExitDialogState {
    fn default() -> Self {
        Self::new()
    }
}

/// 工作流多选对话框。
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowMultiselectDialogState {
    /// 是否打开。
    pub open: bool,
    /// 选项列表。
    pub options: Vec<String>,
    /// 选中状态。
    pub selected: Vec<bool>,
    /// 光标位置。
    pub cursor: usize,
}

impl WorkflowMultiselectDialogState {
    /// 创建。
    pub fn new(options: Vec<String>) -> Self {
        let len = options.len();
        Self {
            open: false,
            options,
            selected: vec![false; len],
            cursor: 0,
        }
    }

    /// 打开。
    pub fn open(&mut self) {
        self.open = true;
    }

    /// 切换选中。
    pub fn toggle(&mut self) {
        if self.cursor < self.selected.len() {
            self.selected[self.cursor] = !self.selected[self.cursor];
        }
    }

    /// 获取选中的选项。
    pub fn chosen(&self) -> Vec<&str> {
        self.options
            .iter()
            .zip(self.selected.iter())
            .filter(|(_, s)| **s)
            .map(|(o, _)| o.as_str())
            .collect()
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.47c95e8d9a80"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, option) in self.options.iter().enumerate() {
            let check = if self.selected[i] { "✓" } else { " " };
            let prefix = if i == self.cursor { "> " } else { "  " };
            let style = if i == self.cursor {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(format!("[{}] ", check), TextStyle::color(TuiColor::Success)),
                UiNode::styled_text(option, style),
            ]));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.f791d49321dd"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_config_dialog() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = InvalidConfigDialogState::new();
        state.open(
            "~/.poemai/config.json",
            vec![
                ConfigError::new("model", "Unknown model")
                    .with_suggestion("Use 'claude-sonnet' instead"),
            ],
        );
        assert!(state.open);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(70, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Invalid Configuration"));
        assert!(output.contains("model"));
    }

    #[test]
    fn invalid_settings_dialog() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = InvalidSettingsDialogState::new();
        state.open("theme", "invalid", "dark or light");
        assert!(state.open);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Invalid Setting"));
        assert!(output.contains("theme"));
    }

    #[test]
    fn worktree_exit_dialog() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = WorktreeExitDialogState::new();
        state.open(3);
        assert!(state.open);
        assert_eq!(state.uncommitted_changes, 3);
    }

    #[test]
    fn workflow_multiselect() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = WorkflowMultiselectDialogState::new(vec![
            "lint".to_string(),
            "test".to_string(),
            "build".to_string(),
        ]);
        state.open();
        state.toggle();
        state.cursor = 1;
        state.toggle();
        let chosen = state.chosen();
        assert_eq!(chosen, vec!["lint", "test"]);
    }
}
