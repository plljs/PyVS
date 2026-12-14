//! LSP 补全支持。
//!
//! 本模块对齐 TS `services/lsp/` 的补全功能。

use crate::{Position, TextDocument};

/// 补全项类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionItemKind {
    /// 文本。
    Text = 1,
    /// 方法。
    Method = 2,
    /// 函数。
    Function = 3,
    /// 构造函数。
    Constructor = 4,
    /// 字段。
    Field = 5,
    /// 变量。
    Variable = 6,
    /// 类。
    Class = 7,
    /// 接口。
    Interface = 8,
    /// 模块。
    Module = 9,
    /// 属性。
    Property = 10,
    /// 关键字。
    Keyword = 14,
    /// 片段。
    Snippet = 15,
}

/// 补全项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// 标签。
    pub label: String,
    /// 类型。
    pub kind: CompletionItemKind,
    /// 详情。
    pub detail: Option<String>,
    /// 文档。
    pub documentation: Option<String>,
    /// 插入文本。
    pub insert_text: Option<String>,
    /// 是否已弃用。
    pub deprecated: bool,
    /// 排序文本。
    pub sort_text: Option<String>,
}

/// 补全上下文。
#[derive(Debug, Clone)]
pub struct CompletionContext {
    /// 触发字符。
    pub trigger_character: Option<String>,
    /// 触发类型。
    pub trigger_kind: CompletionTriggerKind,
}

/// 补全触发类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionTriggerKind {
    /// 调用触发。
    Invoked = 1,
    /// 触发字符触发。
    TriggerCharacter = 2,
    /// 不完整补全。
    TriggerForIncompleteCompletions = 3,
}

/// 补全提供者。
#[derive(Debug, Default)]
pub struct CompletionProvider {
    /// 关键字列表。
    pub keywords: Vec<String>,
    /// 自定义补全项。
    pub items: Vec<CompletionItem>,
}

impl CompletionProvider {
    /// 创建补全提供者。
    pub fn new() -> Self {
        Self {
            keywords: Vec::new(),
            items: Vec::new(),
        }
    }

    /// 添加关键字。
    pub fn add_keyword(&mut self, keyword: impl Into<String>) {
        self.keywords.push(keyword.into());
    }

    /// 添加补全项。
    pub fn add_item(&mut self, item: CompletionItem) {
        self.items.push(item);
    }

    /// 获取补全列表。
    pub fn complete(&self, document: &TextDocument, position: Position) -> Vec<CompletionItem> {
        let mut results = Vec::new();

        // 获取当前行文本
        if let Some(line) = document.line(position.line) {
            let prefix = &line[..position.character.min(line.len() as u32) as usize];

            // 匹配关键字
            for keyword in &self.keywords {
                if keyword.starts_with(prefix) || prefix.is_empty() {
                    results.push(CompletionItem {
                        label: keyword.clone(),
                        kind: CompletionItemKind::Keyword,
                        detail: None,
                        documentation: None,
                        insert_text: Some(keyword.clone()),
                        deprecated: false,
                        sort_text: None,
                    });
                }
            }

            // 匹配自定义项
            for item in &self.items {
                if item.label.starts_with(prefix) || prefix.is_empty() {
                    results.push(item.clone());
                }
            }
        }

        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextDocument;

    #[test]
    fn completion_provider_basic() {
        let mut provider = CompletionProvider::new();
        provider.add_keyword("fn");
        provider.add_keyword("let");
        provider.add_keyword("mut");

        let doc = TextDocument::new("file:///test.rs", "rust", " ").unwrap();
        let items = provider.complete(
            &doc,
            Position {
                line: 0,
                character: 0,
            },
        );
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn completion_item_creation() {
        let item = CompletionItem {
            label: "println".to_string(),
            kind: CompletionItemKind::Function,
            detail: Some("macro".to_string()),
            documentation: Some("Prints to stdout".to_string()),
            insert_text: Some("println!(\"$1\")".to_string()),
            deprecated: false,
            sort_text: None,
        };
        assert_eq!(item.label, "println");
    }
}
