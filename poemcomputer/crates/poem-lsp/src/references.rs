//! LSP 引用查找支持。
//!
//! 本模块对齐 TS `services/lsp/` 的引用查找功能。

use crate::{Position, Range, TextDocument};

/// 引用类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceKind {
    /// 读取引用。
    Read,
    /// 写入引用。
    Write,
    /// 读写引用。
    ReadWrite,
}

/// 引用信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// 文件 URI。
    pub uri: String,
    /// 引用范围。
    pub range: Range,
    /// 引用类型。
    pub kind: ReferenceKind,
}

/// 引用查找提供者。
#[derive(Debug, Default)]
pub struct ReferenceProvider {
    /// 符号定义表：(名称, URI, 位置)。
    pub definitions: Vec<(String, String, Position)>,
    /// 引用表：(名称, URI, 范围, 类型)。
    pub references: Vec<(String, String, Range, ReferenceKind)>,
}

impl ReferenceProvider {
    /// 创建引用查找提供者。
    pub fn new() -> Self {
        Self {
            definitions: Vec::new(),
            references: Vec::new(),
        }
    }

    /// 添加符号定义。
    pub fn add_definition(
        &mut self,
        name: impl Into<String>,
        uri: impl Into<String>,
        position: Position,
    ) {
        self.definitions.push((name.into(), uri.into(), position));
    }

    /// 添加引用。
    pub fn add_reference(
        &mut self,
        name: impl Into<String>,
        uri: impl Into<String>,
        range: Range,
        kind: ReferenceKind,
    ) {
        self.references.push((name.into(), uri.into(), range, kind));
    }

    /// 查找引用。
    pub fn find_references(
        &self,
        document: &TextDocument,
        position: Position,
        include_declaration: bool,
    ) -> Vec<Reference> {
        let word = match self.word_at_position(document, position) {
            Some(w) => w,
            None => return Vec::new(),
        };

        let mut results = Vec::new();

        // 添加声明
        if include_declaration {
            for (name, uri, def_pos) in &self.definitions {
                if name == &word {
                    results.push(Reference {
                        uri: uri.clone(),
                        range: Range {
                            start: *def_pos,
                            end: Position {
                                line: def_pos.line,
                                character: def_pos.character + word.len() as u32,
                            },
                        },
                        kind: ReferenceKind::Write,
                    });
                }
            }
        }

        // 添加引用
        for (name, uri, range, kind) in &self.references {
            if name == &word {
                results.push(Reference {
                    uri: uri.clone(),
                    range: *range,
                    kind: *kind,
                });
            }
        }

        results
    }

    /// 查找定义。
    pub fn find_definition(
        &self,
        document: &TextDocument,
        position: Position,
    ) -> Option<(String, Position)> {
        let word = self.word_at_position(document, position)?;

        self.definitions
            .iter()
            .find(|(name, _, _)| name == &word)
            .map(|(name, _, pos)| (name.clone(), *pos))
    }

    fn word_at_position(&self, document: &TextDocument, position: Position) -> Option<String> {
        let line = document.line(position.line)?;
        let chars: Vec<char> = line.chars().collect();
        let pos = position.character as usize;
        if pos >= chars.len() {
            return None;
        }

        let mut start = pos;
        let mut end = pos;

        while start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
            start -= 1;
        }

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
    use crate::{Position, Range, TextDocument};

    #[test]
    fn reference_provider_finds_references() {
        let mut provider = ReferenceProvider::new();
        provider.add_definition(
            "main",
            "file:///test.rs",
            Position {
                line: 0,
                character: 3,
            },
        );
        provider.add_reference(
            "main",
            "file:///test.rs",
            Range {
                start: Position {
                    line: 5,
                    character: 0,
                },
                end: Position {
                    line: 5,
                    character: 4,
                },
            },
            ReferenceKind::Read,
        );

        let doc = TextDocument::new("file:///test.rs", "rust", "fn main() { main(); }").unwrap();
        let refs = provider.find_references(
            &doc,
            Position {
                line: 0,
                character: 4,
            },
            true,
        );
        assert_eq!(refs.len(), 2); // definition + reference
    }

    #[test]
    fn reference_provider_finds_definition() {
        let mut provider = ReferenceProvider::new();
        provider.add_definition(
            "foo",
            "file:///test.rs",
            Position {
                line: 10,
                character: 3,
            },
        );

        let doc = TextDocument::new("file:///test.rs", "rust", "let x = foo();").unwrap();
        let def = provider.find_definition(
            &doc,
            Position {
                line: 0,
                character: 8,
            },
        );
        assert!(def.is_some());
        let (name, pos) = def.unwrap();
        assert_eq!(name, "foo");
        assert_eq!(pos.line, 10);
    }
}
