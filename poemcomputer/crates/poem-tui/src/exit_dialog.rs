//! 退出对话框。
//!
//! 提供退出确认功能，支持后台任务警告。

use crate::{TextStyle, TuiColor, UiNode};

/// 退出原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    /// 用户按 Ctrl+C。
    CtrlC,
    /// 用户输入 /quit。
    Command,
    /// 用户按 Escape。
    Escape,
}

/// 退出对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ExitDialogState {
    /// 退出原因。
    pub reason: ExitReason,
    /// 是否有运行中的后台任务。
    pub has_background_tasks: bool,
    /// 后台任务数。
    pub background_task_count: usize,
    /// 是否有未保存的更改。
    pub has_unsaved_changes: bool,
    /// 是否确认退出。
    pub confirmed: bool,
    /// 是否取消。
    pub cancelled: bool,
    /// 选中的选项。
    pub selected: usize,
    /// 是否显示对话框。
    pub open: bool,
}

impl ExitDialogState {
    /// 创建退出对话框。
    pub fn new(reason: ExitReason) -> Self {
        Self {
            reason,
            has_background_tasks: false,
            background_task_count: 0,
            has_unsaved_changes: false,
            confirmed: false,
            cancelled: false,
            selected: 0,
            open: false,
        }
    }

    /// 设置后台任务信息。
    pub fn with_background_tasks(mut self, count: usize) -> Self {
        self.has_background_tasks = count > 0;
        self.background_task_count = count;
        self
    }

    /// 设置未保存更改。
    pub fn with_unsaved_changes(mut self, has: bool) -> Self {
        self.has_unsaved_changes = has;
        self
    }

    /// 打开对话框。
    pub fn open(&mut self) {
        self.open = true;
        self.selected = 0;
        self.confirmed = false;
        self.cancelled = false;
    }

    /// 关闭对话框。
    pub fn close(&mut self) {
        self.open = false;
        self.cancelled = true;
    }

    /// 确认退出。
    pub fn confirm_exit(&mut self) {
        self.confirmed = true;
        self.open = false;
    }

    /// 选项数。
    fn option_count(&self) -> usize {
        if self.has_background_tasks || self.has_unsaved_changes {
            3 // Exit, Cancel, Background
        } else {
            2 // Exit, Cancel
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.option_count() {
            self.selected += 1;
        }
    }

    /// 执行选中选项。
    pub fn execute(&mut self) {
        match self.selected {
            0 => self.confirm_exit(),
            1 => self.close(),
            2 => {
                // 后台运行（仅标记，实际由调用方处理）
                self.confirmed = true;
                self.open = false;
            }
            _ => {}
        }
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if !self.open {
            return;
        }
        match event.code {
            crate::KeyCode::Escape => self.close(),
            crate::KeyCode::Up => self.move_up(),
            crate::KeyCode::Down => self.move_down(),
            crate::KeyCode::Enter => self.execute(),
            crate::KeyCode::Char('y') => self.confirm_exit(),
            crate::KeyCode::Char('n') => self.close(),
            _ => {}
        }
    }

    /// 渲染退出对话框。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 标题
        let title = match self.reason {
            ExitReason::CtrlC => poem_i18n::t("tui.label.9c61fca239dd"),
            ExitReason::Command => poem_i18n::t("tui.exit.command"),
            ExitReason::Escape => poem_i18n::t("tui.label.9f742cd1a56c"),
        };
        rows.push(UiNode::styled_text(title, TextStyle::bold()));
        rows.push(UiNode::EmptyLine);

        // 警告
        if self.has_background_tasks {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.e8c66e1b46e8",
                    &[("p0", &format!("{}", self.background_task_count))],
                ),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        if self.has_unsaved_changes {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.exit.unsavedChanges"),
                TextStyle::color(TuiColor::Warning),
            ));
        }

        if self.has_background_tasks || self.has_unsaved_changes {
            rows.push(UiNode::EmptyLine);
        }

        // 选项
        let options = if self.has_background_tasks || self.has_unsaved_changes {
            vec![
                (
                    poem_i18n::t("tui.exit.exitAnyway"),
                    poem_i18n::t("tui.exit.discardAndExit"),
                ),
                (
                    poem_i18n::t("ui.text.2cd0f3be8738"),
                    poem_i18n::t("tui.exit.continueWorking"),
                ),
                (
                    poem_i18n::t("tui.tasks.filter.background"),
                    poem_i18n::t("tui.exit.runInBackground"),
                ),
            ]
        } else {
            vec![
                (
                    poem_i18n::t("tui.exit.exit"),
                    poem_i18n::t("tui.exit.exitApplication"),
                ),
                (
                    poem_i18n::t("ui.text.2cd0f3be8738"),
                    poem_i18n::t("tui.exit.continueWorking"),
                ),
            ]
        };

        for (i, (label, desc)) in options.iter().enumerate() {
            let selected = i == self.selected;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(label.clone(), style),
                UiNode::styled_text(format!("  {}", desc), TextStyle::dim()),
            ]));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.exit.navigateSelectYNEsc"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_dialog_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ExitDialogState::new(ExitReason::CtrlC);
        assert_eq!(state.reason, ExitReason::CtrlC);
        assert!(!state.has_background_tasks);
        assert!(!state.confirmed);
    }

    #[test]
    fn exit_dialog_with_background_tasks() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ExitDialogState::new(ExitReason::Command).with_background_tasks(3);
        assert!(state.has_background_tasks);
        assert_eq!(state.background_task_count, 3);
    }

    #[test]
    fn exit_dialog_open_close() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExitDialogState::new(ExitReason::CtrlC);
        state.open();
        assert!(state.open);
        state.close();
        assert!(!state.open);
        assert!(state.cancelled);
    }

    #[test]
    fn exit_dialog_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExitDialogState::new(ExitReason::CtrlC);
        state.open();
        state.confirm_exit();
        assert!(state.confirmed);
        assert!(!state.open);
    }

    #[test]
    fn exit_dialog_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExitDialogState::new(ExitReason::CtrlC).with_background_tasks(1);
        state.open();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down();
        assert_eq!(state.selected, 2);
        state.move_up();
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn exit_dialog_execute() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExitDialogState::new(ExitReason::CtrlC);
        state.open();
        state.execute(); // 选中 Exit
        assert!(state.confirmed);

        let mut state = ExitDialogState::new(ExitReason::CtrlC);
        state.open();
        state.selected = 1;
        state.execute(); // 选中 Cancel
        assert!(state.cancelled);
    }

    #[test]
    fn exit_dialog_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExitDialogState::new(ExitReason::CtrlC);
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Exit"));
        assert!(output.contains("Cancel"));
    }

    #[test]
    fn exit_dialog_render_with_warnings() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExitDialogState::new(ExitReason::Command)
            .with_background_tasks(2)
            .with_unsaved_changes(true);
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("background task"));
        assert!(output.contains("Unsaved"));
        assert!(output.contains("Background"));
    }
}
