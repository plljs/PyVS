//! 文件路径自动补全。
//!
//! 本模块提供文件系统扫描和路径补全功能，支持：
//! - 目录内容列举
//! - 路径前缀匹配
//! - 隐藏文件过滤
//! - 文件类型过滤

use std::path::Path;

/// 文件补全条目类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCompletionEntryType {
    /// 文件。
    File,
    /// 目录。
    Directory,
    /// 符号链接。
    Symlink,
}

/// 文件补全条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCompletionEntry {
    /// 文件名（不含路径）。
    pub name: String,
    /// 完整路径。
    pub full_path: String,
    /// 条目类型。
    pub entry_type: FileCompletionEntryType,
    /// 是否为隐藏文件。
    pub is_hidden: bool,
}

impl FileCompletionEntry {
    /// 创建补全条目。
    pub fn new(
        name: impl Into<String>,
        full_path: impl Into<String>,
        entry_type: FileCompletionEntryType,
    ) -> Self {
        let name_str = name.into();
        let is_hidden = name_str.starts_with('.');
        Self {
            name: name_str,
            full_path: full_path.into(),
            entry_type,
            is_hidden,
        }
    }

    /// 显示文本（用于补全列表）。
    pub fn display_text(&self) -> String {
        match self.entry_type {
            FileCompletionEntryType::Directory => format!("{}/", self.name),
            FileCompletionEntryType::Symlink => format!("{}@", self.name),
            FileCompletionEntryType::File => self.name.clone(),
        }
    }

    /// 补全值（插入到输入中的文本）。
    pub fn completion_value(&self) -> String {
        match self.entry_type {
            FileCompletionEntryType::Directory => format!("{}/", self.name),
            _ => self.name.clone(),
        }
    }
}

/// 路径解析结果。
#[derive(Debug, Clone)]
pub struct PathParseResult {
    /// 目录部分。
    pub directory: String,
    /// 前缀部分（用于匹配）。
    pub prefix: String,
    /// 是否为绝对路径。
    pub is_absolute: bool,
}

/// 解析输入的路径。
pub fn parse_path_input(input: &str) -> PathParseResult {
    let trimmed = input.trim();

    // 处理 ~ 展开
    let expanded = if let Some(rest) = trimmed.strip_prefix('~') {
        if let Some(home) = home_dir() {
            format!("{}{}", home, rest)
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };

    let path = Path::new(&expanded);
    let is_absolute = path.is_absolute();

    // 如果以分隔符结尾，目录就是整个路径，前缀为空
    if expanded.ends_with('/') || expanded.ends_with('\\') {
        return PathParseResult {
            directory: expanded
                .trim_end_matches('/')
                .trim_end_matches('\\')
                .to_string(),
            prefix: String::new(),
            is_absolute,
        };
    }

    if let Some(parent) = path.parent() {
        let parent_str = parent.to_string_lossy().to_string();
        let prefix = path
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        PathParseResult {
            directory: if parent_str.is_empty() {
                ".".to_string()
            } else {
                parent_str
            },
            prefix,
            is_absolute,
        }
    } else {
        PathParseResult {
            directory: ".".to_string(),
            prefix: expanded,
            is_absolute,
        }
    }
}

/// 获取主目录。
fn home_dir() -> Option<String> {
    #[cfg(unix)]
    {
        std::env::var("HOME").ok()
    }
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return Some(profile);
        }
        let drive = std::env::var("HOMEDRIVE").ok()?;
        let path = std::env::var("HOMEPATH").ok()?;
        Some(format!("{}{}", drive, path))
    }
}

/// 扫描目录获取补全条目。
pub fn scan_directory(
    dir: &str,
    prefix: &str,
    show_hidden: bool,
    max_entries: usize,
) -> Vec<FileCompletionEntry> {
    let path = Path::new(dir);
    if !path.is_dir() {
        return Vec::new();
    }

    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };

    let prefix_lower = prefix.to_ascii_lowercase();
    let mut results = Vec::new();

    for entry in entries.flatten() {
        if results.len() >= max_entries {
            break;
        }

        let name = entry.file_name().to_string_lossy().to_string();
        let is_hidden = name.starts_with('.');

        if !show_hidden && is_hidden {
            continue;
        }

        // 前缀匹配
        if !prefix_lower.is_empty() && !name.to_ascii_lowercase().starts_with(&prefix_lower) {
            continue;
        }

        let entry_type = if entry.path().is_dir() {
            FileCompletionEntryType::Directory
        } else if entry.path().is_symlink() {
            FileCompletionEntryType::Symlink
        } else {
            FileCompletionEntryType::File
        };

        let full_path = entry.path().to_string_lossy().to_string();
        results.push(FileCompletionEntry::new(name, full_path, entry_type));
    }

    // 目录排在文件前面
    results.sort_by(|a, b| match (a.entry_type, b.entry_type) {
        (FileCompletionEntryType::Directory, FileCompletionEntryType::File) => {
            std::cmp::Ordering::Less
        }
        (FileCompletionEntryType::File, FileCompletionEntryType::Directory) => {
            std::cmp::Ordering::Greater
        }
        _ => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase()),
    });

    results
}

/// 获取文件路径补全建议。
pub fn get_file_completions(
    input: &str,
    current_dir: &str,
    show_hidden: bool,
    max_entries: usize,
) -> Vec<FileCompletionEntry> {
    let parsed = parse_path_input(input);

    let dir = if parsed.directory.is_empty() || parsed.directory == "." {
        current_dir.to_string()
    } else if parsed.is_absolute {
        parsed.directory.clone()
    } else {
        format!("{}/{}", current_dir, parsed.directory)
    };

    scan_directory(&dir, &parsed.prefix, show_hidden, max_entries)
}

/// 文件补全状态。
#[derive(Debug, Clone, PartialEq)]
pub struct FileCompletionState {
    /// 当前输入。
    pub input: String,
    /// 补全结果。
    pub entries: Vec<FileCompletionEntry>,
    /// 选中索引。
    pub selected: usize,
    /// 是否显示隐藏文件。
    pub show_hidden: bool,
    /// 最大条目数。
    pub max_entries: usize,
    /// 当前工作目录。
    pub current_dir: String,
    /// 是否激活。
    pub active: bool,
}

impl FileCompletionState {
    /// 创建文件补全状态。
    pub fn new(current_dir: impl Into<String>) -> Self {
        Self {
            input: String::new(),
            entries: Vec::new(),
            selected: 0,
            show_hidden: false,
            max_entries: 50,
            current_dir: current_dir.into(),
            active: false,
        }
    }

    /// 更新输入并刷新补全。
    pub fn update(&mut self, input: &str) {
        self.input = input.to_string();
        if input.is_empty() {
            self.entries.clear();
            self.active = false;
            return;
        }

        self.entries =
            get_file_completions(input, &self.current_dir, self.show_hidden, self.max_entries);
        self.active = !self.entries.is_empty();
        self.selected = 0;
    }

    /// 获取当前选中的补全值。
    pub fn selected_completion(&self) -> Option<&FileCompletionEntry> {
        self.entries.get(self.selected)
    }

    /// 向下移动选择。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.entries.len() {
            self.selected += 1;
        }
    }

    /// 向上移动选择。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 切换隐藏文件显示。
    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.update(&self.input.clone());
    }

    /// 关闭补全。
    pub fn close(&mut self) {
        self.active = false;
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_entry_display_text() {
        let file =
            FileCompletionEntry::new("test.rs", "/home/test.rs", FileCompletionEntryType::File);
        assert_eq!(file.display_text(), "test.rs");
        assert_eq!(file.completion_value(), "test.rs");

        let dir = FileCompletionEntry::new("src", "/home/src", FileCompletionEntryType::Directory);
        assert_eq!(dir.display_text(), "src/");
        assert_eq!(dir.completion_value(), "src/");

        let link = FileCompletionEntry::new("link", "/home/link", FileCompletionEntryType::Symlink);
        assert_eq!(link.display_text(), "link@");
    }

    #[test]
    fn file_entry_hidden_detection() {
        let hidden = FileCompletionEntry::new(".git", "/.git", FileCompletionEntryType::Directory);
        assert!(hidden.is_hidden);

        let visible = FileCompletionEntry::new("src", "/src", FileCompletionEntryType::Directory);
        assert!(!visible.is_hidden);
    }

    #[test]
    fn parse_path_input_simple() {
        let result = parse_path_input("test.rs");
        assert_eq!(result.directory, ".");
        assert_eq!(result.prefix, "test.rs");
    }

    #[test]
    fn parse_path_input_with_dir() {
        let result = parse_path_input("src/main");
        assert_eq!(result.directory, "src");
        assert_eq!(result.prefix, "main");
    }

    #[test]
    fn parse_path_input_absolute() {
        // Windows 和 Unix 的绝对路径格式不同
        #[cfg(unix)]
        {
            let result = parse_path_input("/home/user/doc");
            assert_eq!(result.directory, "/home/user");
            assert_eq!(result.prefix, "doc");
            assert!(result.is_absolute);
        }
        #[cfg(windows)]
        {
            let result = parse_path_input("C:/Users/test/doc");
            assert_eq!(result.directory, "C:/Users/test");
            assert_eq!(result.prefix, "doc");
            assert!(result.is_absolute);
        }
    }

    #[test]
    fn parse_path_input_trailing_slash() {
        let result = parse_path_input("src/");
        assert_eq!(result.directory, "src");
        assert_eq!(result.prefix, "");
    }

    #[test]
    fn file_completion_state_new() {
        let state = FileCompletionState::new("/home");
        assert!(!state.active);
        assert!(state.entries.is_empty());
    }

    #[test]
    fn file_completion_state_empty_input() {
        let mut state = FileCompletionState::new(".");
        state.update("");
        assert!(!state.active);
        assert!(state.entries.is_empty());
    }

    #[test]
    fn file_completion_state_navigation() {
        let mut state = FileCompletionState::new(".");
        state.entries = vec![
            FileCompletionEntry::new("a.rs", "a.rs", FileCompletionEntryType::File),
            FileCompletionEntry::new("b.rs", "b.rs", FileCompletionEntryType::File),
            FileCompletionEntry::new("c.rs", "c.rs", FileCompletionEntryType::File),
        ];
        state.active = true;

        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down();
        assert_eq!(state.selected, 2);
        state.move_down(); // stays at end
        assert_eq!(state.selected, 2);
        state.move_up();
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn file_completion_state_selected() {
        let mut state = FileCompletionState::new(".");
        state.entries = vec![FileCompletionEntry::new(
            "main.rs",
            "main.rs",
            FileCompletionEntryType::File,
        )];
        state.active = true;

        let selected = state.selected_completion().unwrap();
        assert_eq!(selected.name, "main.rs");
    }

    #[test]
    fn file_completion_state_close() {
        let mut state = FileCompletionState::new(".");
        state.active = true;
        state.entries.push(FileCompletionEntry::new(
            "test",
            "test",
            FileCompletionEntryType::File,
        ));
        state.close();
        assert!(!state.active);
        assert!(state.entries.is_empty());
    }

    #[test]
    fn scan_directory_current() {
        // 扫描当前目录应该能找到一些文件
        let entries = scan_directory(".", "", false, 10);
        // 至少应该有 Cargo.toml
        assert!(!entries.is_empty());
    }

    #[test]
    fn scan_directory_with_prefix() {
        let entries = scan_directory(".", "Cargo", false, 10);
        assert!(!entries.is_empty());
        for entry in &entries {
            assert!(entry.name.to_ascii_lowercase().starts_with("cargo"));
        }
    }

    #[test]
    fn scan_directory_hidden_filtered() {
        let entries_without_hidden = scan_directory(".", "", false, 100);
        let entries_with_hidden = scan_directory(".", "", true, 100);
        // 带隐藏文件的应该至少一样多
        assert!(entries_with_hidden.len() >= entries_without_hidden.len());
    }

    #[test]
    fn scan_directory_max_entries() {
        let entries = scan_directory(".", "", true, 2);
        assert!(entries.len() <= 2);
    }

    #[test]
    fn scan_directory_invalid_path() {
        let entries = scan_directory("/nonexistent/path", "", false, 10);
        assert!(entries.is_empty());
    }

    #[test]
    fn get_file_completions_integration() {
        let completions = get_file_completions("Car", ".", false, 10);
        assert!(!completions.is_empty());
        assert!(completions.iter().any(|e| e.name.starts_with("Car")));
    }

    #[test]
    fn home_dir_exists() {
        // 在大多数系统上应该有主目录
        let home = home_dir();
        // 只验证函数不 panic
        let _ = home;
    }
}
