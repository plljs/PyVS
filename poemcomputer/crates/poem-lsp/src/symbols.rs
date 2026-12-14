use crate::{Position, Range, TextDocument};

/// 文档符号。
///
/// 符号包含名称、种类和范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSymbol {
    /// 符号名称。
    pub name: String,
    /// 符号种类。
    pub kind: String,
    /// 符号范围。
    pub range: Range,
}

/// 符号索引。
///
/// 索引从纯文本中提取常见函数、结构体和标题符号。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SymbolIndex;

impl SymbolIndex {
    /// 提取文档符号。
    ///
    /// `document` 是文本文档；返回值按出现顺序排列。
    pub fn symbols(document: &TextDocument) -> Vec<DocumentSymbol> {
        document
            .text
            .lines()
            .enumerate()
            .filter_map(|(line, text)| {
                let trimmed = text.trim();
                let (kind, name) = if let Some(rest) = trimmed.strip_prefix("fn ") {
                    ("function", rest.split('(').next().unwrap_or(rest))
                } else if let Some(rest) = trimmed.strip_prefix("struct ") {
                    ("struct", rest.split_whitespace().next().unwrap_or(rest))
                } else if let Some(rest) = trimmed.strip_prefix("# ") {
                    ("heading", rest)
                } else {
                    return None;
                };
                Some(DocumentSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    range: Range {
                        start: Position {
                            line: line as u32,
                            character: 0,
                        },
                        end: Position {
                            line: line as u32,
                            character: text.chars().count() as u32,
                        },
                    },
                })
            })
            .collect()
    }
}
