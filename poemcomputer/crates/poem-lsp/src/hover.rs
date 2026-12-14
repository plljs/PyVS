//! LSP 悬停支持。
//!
//! 本模块对齐 TS `services/lsp/` 的悬停功能。

use crate::{Position, Range, TextDocument};

/// 标记内容类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkupKind {
    /// 纯文本。
    PlainText,
    /// Markdown。
    Markdown,
}

/// 悬停内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverContent {
    /// 内容类型。
    pub kind: MarkupKind,
    /// 内容文本。
    pub value: String,
}

/// 悬停信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hover {
    /// 悬停内容。
    pub contents: HoverContent,
    /// 范围（可选）。
    pub range: Option<Range>,
}

/// 符号信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolInfo {
    /// 符号名称。
    pub name: String,
    /// 符号类型。
    pub symbol_type: String,
    /// 文档。
    pub documentation: Option<String>,
    /// 定义位置。
    pub definition: Option<Position>,
}

/// 悬停提供者。
#[derive(Debug, Default)]
pub struct HoverProvider {
    /// 符号表。
    pub symbols: Vec<SymbolInfo>,
}

impl HoverProvider {
    /// 创建悬停提供者。
    pub fn new() -> Self {
        Self {
            symbols: Vec::new(),
        }
    }

    /// 添加符号。
    pub fn add_symbol(&mut self, symbol: SymbolInfo) {
        self.symbols.push(symbol);
    }

    /// 获取悬停信息。
    pub fn hover(&self, document: &TextDocument, position: Position) -> Option<Hover> {
        // 获取光标下的单词
        let line = document.line(position.line)?;
        let word = self.word_at_position(line, position.character)?;

        // 查找符号
        let symbol = self.symbols.iter().find(|s| s.name == word)?;

        let value = if let Some(ref doc) = symbol.documentation {
            format!("**{}**: {}\n\n{}", symbol.name, symbol.symbol_type, doc)
        } else {
            format!("**{}**: {}", symbol.name, symbol.symbol_type)
        };

        Some(Hover {
            contents: HoverContent {
                kind: MarkupKind::Markdown,
                value,
            },
            range: None,
        })
    }

    fn word_at_position(&self, line: &str, character: u32) -> Option<String> {
        let chars: Vec<char> = line.chars().collect();
        let pos = character as usize;
        if pos >= chars.len() {
            return None;
        }

        let mut start = pos;
        let mut end = pos;

        // 向前找
        while start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
            start -= 1;
        }

        // 向后找
        while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
            end += 1;
        }

        if start == end {
            return None;
        }

        Some(chars[start..end].iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextDocument;

    #[test]
    fn hover_provider_basic() {
        let mut provider = HoverProvider::new();
        provider.add_symbol(SymbolInfo {
            name: "main".to_string(),
            symbol_type: "function".to_string(),
            documentation: Some("Entry point".to_string()),
            definition: None,
        });

        let doc = TextDocument::new("file:///test.rs", "rust", "fn main() {}").unwrap();
        let hover = provider.hover(
            &doc,
            Position {
                line: 0,
                character: 4,
            },
        );
        assert!(hover.is_some());
        let hover = hover.unwrap();
        assert!(hover.contents.value.contains("main"));
    }

    #[test]
    fn word_at_position_extraction() {
        let provider = HoverProvider::new();
        assert_eq!(
            provider.word_at_position("fn main() {}", 4),
            Some("main".to_string())
        );
        assert_eq!(
            provider.word_at_position("let x = 1;", 5),
            Some("x".to_string())
        );
    }
}
