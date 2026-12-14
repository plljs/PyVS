//! Markdown 表格渲染器。
//!
//! 提供终端内 Markdown 表格的对齐渲染。

use crate::{TextStyle, UiNode};

/// 表格对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlignment {
    /// 左对齐。
    Left,
    /// 居中对齐。
    Center,
    /// 右对齐。
    Right,
}

/// 表格列定义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumn {
    /// 列标题。
    pub header: String,
    /// 对齐方式。
    pub alignment: TableAlignment,
    /// 列宽度（字符数）。
    pub width: usize,
}

impl TableColumn {
    /// 创建列。
    pub fn new(header: impl Into<String>, alignment: TableAlignment) -> Self {
        let header = header.into();
        let width = header.len();
        Self {
            header,
            alignment,
            width,
        }
    }
}

/// 表格数据。
#[derive(Debug, Clone, PartialEq)]
pub struct MarkdownTable {
    /// 列定义。
    pub columns: Vec<TableColumn>,
    /// 行数据（每行是单元格文本列表）。
    pub rows: Vec<Vec<String>>,
}

impl MarkdownTable {
    /// 创建空表格。
    pub fn new() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// 添加列。
    pub fn add_column(&mut self, header: impl Into<String>, alignment: TableAlignment) {
        let header = header.into();
        let col_idx = self.columns.len();
        self.columns.push(TableColumn::new(header, alignment));
        // 更新列宽
        self.update_column_width(col_idx);
    }

    /// 添加行。
    pub fn add_row(&mut self, cells: Vec<String>) {
        // 更新列宽
        for (i, cell) in cells.iter().enumerate() {
            if i < self.columns.len() {
                self.columns[i].width = self.columns[i].width.max(cell.len());
            }
        }
        self.rows.push(cells);
    }

    /// 更新列宽。
    fn update_column_width(&mut self, col_idx: usize) {
        if col_idx < self.columns.len() {
            let header_len = self.columns[col_idx].header.len();
            let max_cell_len = self
                .rows
                .iter()
                .filter_map(|row| row.get(col_idx))
                .map(|s| s.len())
                .max()
                .unwrap_or(0);
            self.columns[col_idx].width = header_len.max(max_cell_len);
        }
    }

    /// 格式化单元格。
    fn format_cell(&self, text: &str, col_idx: usize) -> String {
        let col = &self.columns[col_idx];
        let width = col.width;
        let pad = width.saturating_sub(text.len());

        match col.alignment {
            TableAlignment::Left => {
                format!("{}{}", text, " ".repeat(pad))
            }
            TableAlignment::Center => {
                let left_pad = pad / 2;
                let right_pad = pad - left_pad;
                format!("{}{}{}", " ".repeat(left_pad), text, " ".repeat(right_pad))
            }
            TableAlignment::Right => {
                format!("{}{}", " ".repeat(pad), text)
            }
        }
    }

    /// 渲染表格。
    pub fn render(&self) -> UiNode {
        if self.columns.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 表头
        let header_cells: Vec<String> = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, col)| self.format_cell(&col.header, i))
            .collect();
        rows.push(UiNode::styled_text(
            format!("| {} |", header_cells.join(" | ")),
            TextStyle::bold(),
        ));

        // 分隔线
        let separator_cells: Vec<String> = self
            .columns
            .iter()
            .map(|col| {
                let dashes = "-".repeat(col.width.max(3));
                match col.alignment {
                    TableAlignment::Left => format!(":{}", &dashes[1..]),
                    TableAlignment::Center => format!(":{}:", &dashes[2..dashes.len() - 1]),
                    TableAlignment::Right => format!("{}:", &dashes[..dashes.len() - 1]),
                }
            })
            .collect();
        rows.push(UiNode::styled_text(
            format!("| {} |", separator_cells.join(" | ")),
            TextStyle::dim(),
        ));

        // 数据行
        for row in &self.rows {
            let cells: Vec<String> = self
                .columns
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    let text = row.get(i).map(|s| s.as_str()).unwrap_or("");
                    self.format_cell(text, i)
                })
                .collect();
            rows.push(UiNode::text(format!("| {} |", cells.join(" | "))));
        }

        UiNode::column(rows)
    }
}

impl Default for MarkdownTable {
    fn default() -> Self {
        Self::new()
    }
}

/// 从 Markdown 文本解析表格。
pub fn parse_markdown_table(text: &str) -> Option<MarkdownTable> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 2 {
        return None;
    }

    let header_line = lines[0].trim();
    let separator_line = lines[1].trim();

    // 检查是否是表格（以 | 开头）
    if !header_line.starts_with('|') || !separator_line.starts_with('|') {
        return None;
    }

    // 解析表头
    let headers: Vec<String> = header_line
        .split('|')
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .collect();

    if headers.is_empty() {
        return None;
    }

    // 解析分隔线确定对齐方式
    let alignments: Vec<TableAlignment> = separator_line
        .split('|')
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let s = s.trim();
            if s.starts_with(':') && s.ends_with(':') {
                TableAlignment::Center
            } else if s.ends_with(':') {
                TableAlignment::Right
            } else {
                TableAlignment::Left
            }
        })
        .collect();

    // 创建表格
    let mut table = MarkdownTable::new();
    for (i, header) in headers.iter().enumerate() {
        let alignment = alignments.get(i).copied().unwrap_or(TableAlignment::Left);
        table.add_column(header, alignment);
    }

    // 解析数据行
    for line in lines.iter().skip(2) {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<String> = line
            .split('|')
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .collect();
        if cells.len() == headers.len() {
            table.add_row(cells);
        }
    }

    Some(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_table_empty() {
        let table = MarkdownTable::new();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&table.render());
        assert!(output.trim().is_empty());
    }

    #[test]
    fn markdown_table_basic() {
        let mut table = MarkdownTable::new();
        table.add_column("Name", TableAlignment::Left);
        table.add_column("Age", TableAlignment::Right);
        table.add_row(vec!["Alice".to_string(), "30".to_string()]);
        table.add_row(vec!["Bob".to_string(), "25".to_string()]);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&table.render());
        assert!(output.contains("Name"));
        assert!(output.contains("Age"));
        assert!(output.contains("Alice"));
        assert!(output.contains("Bob"));
    }

    #[test]
    fn markdown_table_alignment() {
        let mut table = MarkdownTable::new();
        table.add_column("Left", TableAlignment::Left);
        table.add_column("Center", TableAlignment::Center);
        table.add_column("Right", TableAlignment::Right);
        table.add_row(vec!["a".to_string(), "b".to_string(), "c".to_string()]);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&table.render());
        assert!(output.contains("Left"));
        assert!(output.contains("Center"));
        assert!(output.contains("Right"));
    }

    #[test]
    fn parse_markdown_table_basic() {
        let text = "| Name | Age |\n|------|-----|\n| Alice | 30 |\n| Bob | 25 |";
        let table = parse_markdown_table(text);
        assert!(table.is_some());
        let table = table.unwrap();
        assert_eq!(table.columns.len(), 2);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.columns[0].header, "Name");
        assert_eq!(table.rows[0][0], "Alice");
    }

    #[test]
    fn parse_markdown_table_alignment() {
        let text = "| Left | Center | Right |\n|:-----|:------:|------:|\n| a | b | c |";
        let table = parse_markdown_table(text).unwrap();
        assert_eq!(table.columns[0].alignment, TableAlignment::Left);
        assert_eq!(table.columns[1].alignment, TableAlignment::Center);
        assert_eq!(table.columns[2].alignment, TableAlignment::Right);
    }

    #[test]
    fn parse_markdown_table_invalid() {
        assert!(parse_markdown_table("").is_none());
        assert!(parse_markdown_table("not a table").is_none());
        // Header + separator only is a valid (empty) table
        let table = parse_markdown_table("| only header |\n|---|");
        assert!(table.is_some());
        assert_eq!(table.unwrap().rows.len(), 0);
    }

    #[test]
    fn markdown_table_column_width_update() {
        let mut table = MarkdownTable::new();
        table.add_column("Hi", TableAlignment::Left);
        assert_eq!(table.columns[0].width, 2);
        table.add_row(vec!["Hello World".to_string()]);
        assert_eq!(table.columns[0].width, 11);
    }
}
