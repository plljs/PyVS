//! LSP 格式化支持。
//!
//! 本模块对齐 TS `services/lsp/` 的格式化功能。

use crate::TextDocument;

/// 格式化选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattingOptions {
    /// 缩进大小。
    pub tab_size: u32,
    /// 使用空格缩进。
    pub insert_spaces: bool,
    /// 修剪尾部空白。
    pub trim_trailing_whitespace: bool,
    /// 插入最终换行。
    pub insert_final_newline: bool,
    /// 修剪最终换行。
    pub trim_final_newlines: bool,
}

impl Default for FormattingOptions {
    fn default() -> Self {
        Self {
            tab_size: 4,
            insert_spaces: true,
            trim_trailing_whitespace: true,
            insert_final_newline: true,
            trim_final_newlines: false,
        }
    }
}

/// 文本编辑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    /// 新文本。
    pub new_text: String,
    /// 起始行。
    pub start_line: u32,
    /// 起始列。
    pub start_character: u32,
    /// 结束行。
    pub end_line: u32,
    /// 结束列。
    pub end_character: u32,
}

/// 格式化提供者。
#[derive(Debug, Default)]
pub struct FormattingProvider {
    /// 默认选项。
    pub options: FormattingOptions,
}

impl FormattingProvider {
    /// 创建格式化提供者。
    pub fn new(options: FormattingOptions) -> Self {
        Self { options }
    }

    /// 格式化文档。
    pub fn format_document(&self, document: &TextDocument) -> Vec<TextEdit> {
        let mut edits = Vec::new();

        for (i, line) in document.text.lines().enumerate() {
            let line_num = i as u32;

            // 修剪尾部空白
            if self.options.trim_trailing_whitespace {
                let trimmed = line.trim_end();
                if trimmed.len() < line.len() {
                    edits.push(TextEdit {
                        new_text: trimmed.to_string(),
                        start_line: line_num,
                        start_character: 0,
                        end_line: line_num,
                        end_character: line.len() as u32,
                    });
                }
            }
        }

        // 插入最终换行
        if self.options.insert_final_newline {
            let text = &document.text;
            if !text.ends_with('\n') {
                let last_line = document.line_count().saturating_sub(1);
                let last_line_text = document.line(last_line).unwrap_or("");
                edits.push(TextEdit {
                    new_text: "\n".to_string(),
                    start_line: last_line,
                    start_character: last_line_text.len() as u32,
                    end_line: last_line,
                    end_character: last_line_text.len() as u32,
                });
            }
        }

        // 修剪最终换行
        if self.options.trim_final_newlines {
            let text = &document.text;
            let trailing_newlines = text.chars().rev().take_while(|&c| c == '\n').count();
            if trailing_newlines > 1 {
                let last_line = document.line_count().saturating_sub(1);
                let last_line_text = document.line(last_line).unwrap_or("");
                edits.push(TextEdit {
                    new_text: String::new(),
                    start_line: last_line,
                    start_character: (last_line_text.len() as u32)
                        .saturating_sub(trailing_newlines as u32 - 1),
                    end_line: last_line,
                    end_character: last_line_text.len() as u32,
                });
            }
        }

        edits
    }

    /// 格式化行范围。
    pub fn format_range(
        &self,
        document: &TextDocument,
        start_line: u32,
        end_line: u32,
    ) -> Vec<TextEdit> {
        let mut edits = Vec::new();

        for i in start_line..=end_line {
            if let Some(line) = document.line(i)
                && self.options.trim_trailing_whitespace
            {
                let trimmed = line.trim_end();
                if trimmed.len() < line.len() {
                    edits.push(TextEdit {
                        new_text: trimmed.to_string(),
                        start_line: i,
                        start_character: 0,
                        end_line: i,
                        end_character: line.len() as u32,
                    });
                }
            }
        }

        edits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextDocument;

    #[test]
    fn formatting_trims_trailing_whitespace() {
        let provider = FormattingProvider::new(FormattingOptions::default());
        let doc = TextDocument::new("file:///test.rs", "rust", "hello   \nworld  \n").unwrap();
        let edits = provider.format_document(&doc);
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[0].new_text, "hello");
        assert_eq!(edits[1].new_text, "world");
    }

    #[test]
    fn formatting_inserts_final_newline() {
        let provider = FormattingProvider::new(FormattingOptions::default());
        let doc = TextDocument::new("file:///test.rs", "rust", "hello").unwrap();
        let edits = provider.format_document(&doc);
        assert!(edits.iter().any(|e| e.new_text == "\n"));
    }

    #[test]
    fn formatting_range_only() {
        let provider = FormattingProvider::new(FormattingOptions::default());
        let doc = TextDocument::new("file:///test.rs", "rust", "hello   \nworld  \nfoo").unwrap();
        let edits = provider.format_range(&doc, 0, 0);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].new_text, "hello");
    }
}
