//! 文件选择器屏幕。
//!
//! 本模块对齐 TS 文件选择器，提供文件浏览和选择功能。

use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode, pane};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 文件条目类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileEntryType {
    /// 文件。
    File,
    /// 目录。
    Directory,
    /// 符号链接。
    Symlink,
}

/// 文件条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// 文件名。
    pub name: String,
    /// 条目类型。
    pub entry_type: FileEntryType,
    /// 文件大小（字节，目录为 None）。
    pub size: Option<u64>,
    /// 是否可读。
    pub readable: bool,
}

impl FileEntry {
    /// 创建文件条目。
    pub fn file(name: impl Into<String>, size: u64) -> Self {
        Self {
            name: name.into(),
            entry_type: FileEntryType::File,
            size: Some(size),
            readable: true,
        }
    }

    /// 创建目录条目。
    pub fn dir(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            entry_type: FileEntryType::Directory,
            size: None,
            readable: true,
        }
    }

    /// 图标。
    pub fn icon(&self) -> &'static str {
        match self.entry_type {
            FileEntryType::Directory => "📁",
            FileEntryType::File => "  ",
            FileEntryType::Symlink => "🔗",
        }
    }

    /// 格式化大小。
    pub fn format_size(&self) -> String {
        match self.size {
            None => String::new(),
            Some(0) => "0 B".to_string(),
            Some(bytes) => {
                if bytes < 1024 {
                    format!("{bytes} B")
                } else if bytes < 1024 * 1024 {
                    format!("{} KB", bytes / 1024)
                } else {
                    format!("{} MB", bytes / (1024 * 1024))
                }
            }
        }
    }
}

/// 文件选择器状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePickerState {
    /// 当前路径。
    pub current_path: String,
    /// 文件列表。
    pub entries: Vec<FileEntry>,
    /// 选中索引。
    pub selected: usize,
    /// 已选文件路径。
    pub chosen: Option<String>,
    /// 是否已取消。
    pub cancelled: bool,
    /// 过滤模式（如 "*.rs"）。
    pub filter: Option<String>,
    /// 是否显示隐藏文件。
    pub show_hidden: bool,
}

impl FilePickerState {
    /// 创建文件选择器。
    pub fn new(path: impl Into<String>, entries: Vec<FileEntry>) -> Self {
        Self {
            current_path: path.into(),
            entries,
            selected: 0,
            chosen: None,
            cancelled: false,
            filter: None,
            show_hidden: false,
        }
    }

    /// 示例数据。
    pub fn sample() -> Self {
        Self::new(
            "D:\\Desktop\\PoemAI\\poemcli",
            vec![
                FileEntry::dir(".git"),
                FileEntry::dir("rust"),
                FileEntry::dir("node_modules"),
                FileEntry::file("package.json", 1024),
                FileEntry::file("README.md", 4096),
                FileEntry::file("tsconfig.json", 512),
                FileEntry::dir("src"),
                FileEntry::file("Cargo.toml", 256),
            ],
        )
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.entries.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 选择当前条目。
    pub fn select_current(&mut self) {
        if let Some(entry) = self.entries.get(self.selected) {
            let path = format!("{}\\{}", self.current_path, entry.name);
            self.chosen = Some(path);
        }
    }

    /// 进入目录。
    pub fn enter_directory(&mut self) {
        if let Some(entry) = self.entries.get(self.selected)
            && entry.entry_type == FileEntryType::Directory
        {
            self.current_path = format!("{}\\{}", self.current_path, entry.name);
            self.selected = 0;
            // 实际实现需要重新加载目录内容
        }
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.cancelled = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter => {
                if let Some(entry) = self.entries.get(self.selected) {
                    if entry.entry_type == FileEntryType::Directory {
                        self.enter_directory();
                    } else {
                        self.select_current();
                    }
                }
            }
            _ => {}
        }
    }

    /// 渲染文件选择器。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染文件选择器。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::styled_text(
            catalog.t(locale, "filePicker.title"),
            TextStyle::bold(),
        )];
        rows.push(UiNode::text(format!("Path: {}", self.current_path)));
        rows.push(UiNode::EmptyLine);

        if self.entries.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "filePicker.emptyDirectory"),
                TextStyle::dim(),
            ));
        } else {
            for (i, entry) in self.entries.iter().enumerate() {
                let selected = i == self.selected;
                let pointer = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else if !entry.readable {
                    TextStyle::dim()
                } else {
                    TextStyle::default()
                };

                let suffix = match entry.entry_type {
                    FileEntryType::Directory => "/".to_string(),
                    _ => {
                        let size = entry.format_size();
                        if size.is_empty() {
                            String::new()
                        } else {
                            format!(" ({size})")
                        }
                    }
                };

                rows.push(UiNode::styled_text(
                    format!("{pointer}{}{}{}", entry.icon(), entry.name, suffix),
                    style,
                ));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "filePicker.footer"),
            TextStyle::dim(),
        ));

        pane(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_picker_render() {
        let state = FilePickerState::sample();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("File Picker"));
        assert!(output.contains("rust"));
        assert!(output.contains("Cargo.toml"));
    }

    #[test]
    fn file_picker_render_uses_chinese_locale() {
        let state = FilePickerState::new("D:\\Desktop\\PoemAI\\poemcli", Vec::new());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(output.contains("文件选择器"));
        assert!(output.contains("空目录"));
        assert!(output.contains("导航"));
        assert!(output.contains("打开"));
    }

    #[test]
    fn file_picker_navigation() {
        let mut state = FilePickerState::sample();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn file_picker_select_file() {
        let mut state = FilePickerState::sample();
        // Select a file (index 4 = README.md)
        state.selected = 4;
        state.select_current();
        assert!(state.chosen.is_some());
        assert!(state.chosen.as_ref().unwrap().contains("README.md"));
    }

    #[test]
    fn file_picker_cancel() {
        let mut state = FilePickerState::sample();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn file_entry_format_size() {
        assert_eq!(FileEntry::file("a", 0).format_size(), "0 B");
        assert_eq!(FileEntry::file("b", 512).format_size(), "512 B");
        assert_eq!(FileEntry::file("c", 2048).format_size(), "2 KB");
        assert_eq!(FileEntry::file("d", 2 * 1024 * 1024).format_size(), "2 MB");
        assert_eq!(FileEntry::dir("d").format_size(), "");
    }
}
