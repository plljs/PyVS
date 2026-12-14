//! 导出对话框。
//!
//! 提供对话导出功能，支持导出到剪贴板或文件。

use crate::{TextStyle, TuiColor, UiNode};

/// 导出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// Markdown 格式。
    Markdown,
    /// 纯文本。
    PlainText,
    /// JSON 格式。
    Json,
}

impl ExportFormat {
    pub fn display_name(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "Markdown (.md)",
            ExportFormat::PlainText => "Plain Text (.txt)",
            ExportFormat::Json => "JSON (.json)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Markdown => ".md",
            ExportFormat::PlainText => ".txt",
            ExportFormat::Json => ".json",
        }
    }
}

/// 导出目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportTarget {
    /// 剪贴板。
    Clipboard,
    /// 文件。
    File,
}

/// 导出对话框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ExportDialogState {
    /// 导出内容。
    pub content: String,
    /// 默认文件名。
    pub default_filename: String,
    /// 选中的格式。
    pub selected_format: usize,
    /// 可用格式。
    pub formats: Vec<ExportFormat>,
    /// 选中的目标。
    pub selected_target: usize,
    /// 可用目标。
    pub targets: Vec<ExportTarget>,
    /// 自定义文件名。
    pub filename: String,
    /// 文件名编辑模式。
    pub editing_filename: bool,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已完成。
    pub done: bool,
    /// 结果消息。
    pub result_message: Option<String>,
}

impl ExportDialogState {
    /// 创建导出对话框。
    pub fn new(content: impl Into<String>, default_filename: impl Into<String>) -> Self {
        let filename = default_filename.into();
        Self {
            content: content.into(),
            default_filename: filename.clone(),
            selected_format: 0,
            formats: vec![
                ExportFormat::Markdown,
                ExportFormat::PlainText,
                ExportFormat::Json,
            ],
            selected_target: 0,
            targets: vec![ExportTarget::Clipboard, ExportTarget::File],
            filename,
            editing_filename: false,
            cancelled: false,
            done: false,
            result_message: None,
        }
    }

    /// 当前格式。
    pub fn current_format(&self) -> ExportFormat {
        self.formats[self.selected_format]
    }

    /// 当前目标。
    pub fn current_target(&self) -> ExportTarget {
        self.targets[self.selected_target]
    }

    /// 切换格式。
    pub fn next_format(&mut self) {
        self.selected_format = (self.selected_format + 1) % self.formats.len();
    }

    /// 切换目标。
    pub fn next_target(&mut self) {
        self.selected_target = (self.selected_target + 1) % self.targets.len();
    }

    /// 确认导出。
    pub fn confirm(&mut self) {
        self.done = true;
        self.result_message = Some(poem_i18n::t_with_params(
            "tui.text.c7b48d6886d4",
            &[
                ("p0", &format!("{}", self.current_format().display_name())),
                (
                    "p1",
                    &format!(
                        "{}",
                        match self.current_target() {
                            ExportTarget::Clipboard => "clipboard",
                            ExportTarget::File => &self.filename,
                        }
                    ),
                ),
            ],
        ));
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if self.done || self.cancelled {
            return;
        }

        if self.editing_filename {
            match event.code {
                crate::KeyCode::Escape => self.editing_filename = false,
                crate::KeyCode::Enter => self.editing_filename = false,
                crate::KeyCode::Backspace => {
                    self.filename.pop();
                }
                crate::KeyCode::Char(ch) => {
                    self.filename.push(ch);
                }
                _ => {}
            }
            return;
        }

        match event.code {
            crate::KeyCode::Escape => self.cancel(),
            crate::KeyCode::Tab => self.next_format(),
            crate::KeyCode::Enter => self.confirm(),
            crate::KeyCode::Up => self.next_target(),
            crate::KeyCode::Down => self.next_target(),
            crate::KeyCode::Char('e') => self.editing_filename = true,
            _ => {}
        }
    }

    /// 渲染导出对话框。
    pub fn render(&self) -> UiNode {
        if self.cancelled {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.c3bef39c0b9b"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.done {
            if let Some(msg) = &self.result_message {
                rows.push(UiNode::styled_text(
                    format!("✓ {}", msg),
                    TextStyle::color(TuiColor::Success),
                ));
            }
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.theme.closeHint"),
                TextStyle::dim(),
            ));
            return UiNode::column(rows);
        }

        // 目标选择
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.890d34fffcde"),
            TextStyle::dim(),
        ));
        for (i, target) in self.targets.iter().enumerate() {
            let selected = i == self.selected_target;
            let prefix = if selected { "> " } else { "  " };
            let label = match target {
                ExportTarget::Clipboard => poem_i18n::t("tui.label.285d69f0c5d1"),
                ExportTarget::File => poem_i18n::t("tui.label.396afe74b64b"),
            };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::styled_text(format!("{}{}", prefix, label), style));
        }
        rows.push(UiNode::EmptyLine);

        // 格式选择
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.9a5649a42cb2"),
            TextStyle::dim(),
        ));
        for (i, format) in self.formats.iter().enumerate() {
            let selected = i == self.selected_format;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };
            rows.push(UiNode::styled_text(
                format!("{}{}", prefix, format.display_name()),
                style,
            ));
        }
        rows.push(UiNode::EmptyLine);

        // 文件名（选择文件时）
        if self.current_target() == ExportTarget::File {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.8b30574455fb"),
                TextStyle::dim(),
            ));
            if self.editing_filename {
                rows.push(UiNode::row(vec![
                    UiNode::text("  "),
                    UiNode::text(&self.filename),
                    UiNode::styled_text("█", TextStyle::dim()),
                ]));
            } else {
                rows.push(UiNode::row(vec![
                    UiNode::text("  "),
                    UiNode::text(&self.filename),
                    UiNode::styled_text(poem_i18n::t("tui.text.c3d57af65f30"), TextStyle::dim()),
                ]));
            }
            rows.push(UiNode::EmptyLine);
        }

        // 内容预览
        let preview: String = self.content.chars().take(200).collect();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.75954c5f4d87"),
            TextStyle::dim(),
        ));
        rows.push(UiNode::styled_text(
            format!("  {}...", preview),
            TextStyle::dim(),
        ));

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.31bf9acca50a"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_format_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(ExportFormat::Markdown.display_name(), "Markdown (.md)");
        assert_eq!(ExportFormat::PlainText.extension(), ".txt");
    }

    #[test]
    fn export_dialog_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ExportDialogState::new("Hello", "chat.md");
        assert_eq!(state.content, "Hello");
        assert_eq!(state.filename, "chat.md");
        assert!(!state.done);
        assert!(!state.cancelled);
    }

    #[test]
    fn export_dialog_cycle_format() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExportDialogState::new("test", "test.md");
        assert_eq!(state.current_format(), ExportFormat::Markdown);
        state.next_format();
        assert_eq!(state.current_format(), ExportFormat::PlainText);
        state.next_format();
        assert_eq!(state.current_format(), ExportFormat::Json);
        state.next_format();
        assert_eq!(state.current_format(), ExportFormat::Markdown);
    }

    #[test]
    fn export_dialog_cycle_target() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExportDialogState::new("test", "test.md");
        assert_eq!(state.current_target(), ExportTarget::Clipboard);
        state.next_target();
        assert_eq!(state.current_target(), ExportTarget::File);
        state.next_target();
        assert_eq!(state.current_target(), ExportTarget::Clipboard);
    }

    #[test]
    fn export_dialog_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExportDialogState::new("test", "test.md");
        state.confirm();
        assert!(state.done);
        assert!(state.result_message.is_some());
    }

    #[test]
    fn export_dialog_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExportDialogState::new("test", "test.md");
        state.cancel();
        assert!(state.cancelled);
    }

    #[test]
    fn export_dialog_filename_edit() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExportDialogState::new("test", "test.md");
        state.editing_filename = true;
        state.apply_key(&crate::KeyEvent::char('x'));
        assert_eq!(state.filename, "test.mdx");
        state.apply_key(&crate::KeyEvent::plain(crate::KeyCode::Backspace));
        assert_eq!(state.filename, "test.md");
    }

    #[test]
    fn export_dialog_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ExportDialogState::new("Hello World", "chat.md");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Export Conversation"));
        assert!(output.contains("Clipboard"));
        assert!(output.contains("Markdown"));
    }

    #[test]
    fn export_dialog_render_done() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ExportDialogState::new("test", "test.md");
        state.confirm();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Exported"));
    }
}
