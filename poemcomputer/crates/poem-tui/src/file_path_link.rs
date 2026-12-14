//! 文件路径链接组件。
//!
//! 提供可点击/可导航的文件路径链接。

use crate::{TextStyle, TuiColor, UiNode};

/// 文件路径链接。
#[derive(Debug, Clone, PartialEq)]
pub struct FilePathLink {
    /// 显示文本。
    pub display: String,
    /// 文件路径。
    pub path: String,
    /// 行号（可选）。
    pub line: Option<usize>,
    /// 列号（可选）。
    pub column: Option<usize>,
}

impl FilePathLink {
    /// 创建链接。
    pub fn new(display: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            path: path.into(),
            line: None,
            column: None,
        }
    }

    /// 设置行号。
    pub fn with_line(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }

    /// 设置列号。
    pub fn with_column(mut self, col: usize) -> Self {
        self.column = Some(col);
        self
    }

    /// 格式化位置字符串。
    pub fn position_str(&self) -> String {
        match (self.line, self.column) {
            (Some(l), Some(c)) => format!(":{}:{}", l, c),
            (Some(l), None) => format!(":{}", l),
            _ => String::new(),
        }
    }

    /// 完整路径（含位置）。
    pub fn full_path(&self) -> String {
        format!("{}{}", self.path, self.position_str())
    }
}

/// 文件路径链接状态。
#[derive(Debug, Clone, PartialEq)]
pub struct FilePathLinkState {
    /// 链接列表。
    pub links: Vec<FilePathLink>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否激活导航模式。
    pub active: bool,
}

impl FilePathLinkState {
    /// 创建链接状态。
    pub fn new() -> Self {
        Self {
            links: Vec::new(),
            selected: 0,
            active: false,
        }
    }

    /// 添加链接。
    pub fn add_link(&mut self, link: FilePathLink) {
        self.links.push(link);
    }

    /// 激活导航。
    pub fn activate(&mut self) {
        if !self.links.is_empty() {
            self.active = true;
            self.selected = 0;
        }
    }

    /// 停止导航。
    pub fn deactivate(&mut self) {
        self.active = false;
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.links.len() {
            self.selected += 1;
        }
    }

    /// 获取当前选中链接。
    pub fn current(&self) -> Option<&FilePathLink> {
        self.links.get(self.selected)
    }

    /// 渲染单个链接。
    pub fn render_link(link: &FilePathLink, selected: bool) -> UiNode {
        let prefix = if selected { "> " } else { "  " };
        let style = if selected {
            TextStyle::color(TuiColor::Suggestion)
        } else {
            TextStyle::color(TuiColor::AnsiCyan)
        };

        UiNode::row(vec![
            UiNode::styled_text(prefix, style.clone()),
            UiNode::styled_text(&link.display, style),
            if let Some(line) = link.line {
                UiNode::styled_text(format!(":{}", line), TextStyle::dim())
            } else {
                UiNode::text("")
            },
        ])
    }

    /// 渲染所有链接。
    pub fn render(&self) -> UiNode {
        if self.links.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        for (i, link) in self.links.iter().enumerate() {
            rows.push(Self::render_link(link, self.active && i == self.selected));
        }
        UiNode::column(rows)
    }
}

/// 从文本中提取文件路径链接。
pub fn extract_file_paths(text: &str) -> Vec<FilePathLink> {
    let mut links = Vec::new();
    let extensions = [
        ".rs", ".ts", ".tsx", ".js", ".py", ".go", ".java", ".cpp", ".c", ".h",
    ];

    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            // 查找路径开始：字母开头或 ./ 开头
            let is_path_start = (chars[i].is_alphanumeric() || chars[i] == '.' || chars[i] == '/')
                && i + 1 < chars.len();

            if !is_path_start {
                i += 1;
                continue;
            }

            let start = i;
            // 找路径结束：包含字母数字、/、\、.、-、_
            while i < chars.len()
                && (chars[i].is_alphanumeric()
                    || chars[i] == '/'
                    || chars[i] == '\\'
                    || chars[i] == '.'
                    || chars[i] == '-'
                    || chars[i] == '_')
            {
                i += 1;
            }

            // 检查是否有行号 :NN
            let path_end = i;
            let mut line_num = None;
            if i < chars.len() && chars[i] == ':' {
                i += 1;
                let num_start = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                if i > num_start {
                    line_num = line[num_start..i].parse().ok();
                }
            }

            let path: String = chars[start..path_end].iter().collect();
            // 必须包含路径分隔符且以支持的扩展名结尾
            let has_separator = path.contains('/') || path.contains('\\');
            let has_extension = extensions.iter().any(|ext| path.ends_with(ext));
            if has_separator && has_extension {
                let display = if path.len() > 40 {
                    format!("...{}", &path[path.len() - 37..])
                } else {
                    path.clone()
                };
                let mut link = FilePathLink::new(display, &path);
                link.line = line_num;
                links.push(link);
            }
        }
    }

    links
}

impl Default for FilePathLinkState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_path_link_new() {
        let link = FilePathLink::new("main.rs", "src/main.rs").with_line(42);
        assert_eq!(link.display, "main.rs");
        assert_eq!(link.path, "src/main.rs");
        assert_eq!(link.line, Some(42));
        assert_eq!(link.position_str(), ":42");
    }

    #[test]
    fn file_path_link_with_column() {
        let link = FilePathLink::new("test", "test.rs")
            .with_line(10)
            .with_column(5);
        assert_eq!(link.full_path(), "test.rs:10:5");
    }

    #[test]
    fn file_path_link_state() {
        let mut state = FilePathLinkState::new();
        state.add_link(FilePathLink::new("a.rs", "src/a.rs"));
        state.add_link(FilePathLink::new("b.rs", "src/b.rs"));
        assert_eq!(state.links.len(), 2);
    }

    #[test]
    fn file_path_link_navigation() {
        let mut state = FilePathLinkState::new();
        state.add_link(FilePathLink::new("a.rs", "src/a.rs"));
        state.add_link(FilePathLink::new("b.rs", "src/b.rs"));
        state.activate();
        assert_eq!(state.selected, 0);
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn extract_file_paths_test() {
        let text = "See src/main.rs:42 for the entry point";
        let links = extract_file_paths(text);
        assert!(!links.is_empty());
        assert!(links.iter().any(|l| l.path.contains("main.rs")));
    }

    #[test]
    fn file_path_link_render() {
        let mut state = FilePathLinkState::new();
        state.add_link(FilePathLink::new("main.rs", "src/main.rs").with_line(10));
        state.add_link(FilePathLink::new("lib.rs", "src/lib.rs").with_line(20));
        state.activate();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("main.rs"));
        assert!(output.contains("lib.rs"));
    }
}
