//! LSP 代码操作支持。
//!
//! 本模块对齐 TS `services/lsp/` 的代码操作功能。

use crate::{Range, TextDocument};

/// 代码操作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeActionKind {
    /// 快速修复。
    QuickFix,
    /// 重构。
    Refactor,
    /// 提取。
    RefactorExtract,
    /// 内联。
    RefactorInline,
    /// 重命名。
    RefactorRename,
    /// 源码操作。
    Source,
    /// 组织导入。
    SourceOrganizeImports,
}

/// 代码操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeAction {
    /// 标题。
    pub title: String,
    /// 操作类型。
    pub kind: CodeActionKind,
    /// 诊断（可选）。
    pub diagnostics: Vec<String>,
    /// 编辑描述（可选）。
    pub edit_description: Option<String>,
    /// 是否首选。
    pub is_preferred: bool,
}

/// 代码操作提供者。
#[derive(Debug, Default)]
pub struct CodeActionProvider {
    /// 注册的操作。
    pub actions: Vec<CodeAction>,
}

impl CodeActionProvider {
    /// 创建代码操作提供者。
    pub fn new() -> Self {
        Self {
            actions: Vec::new(),
        }
    }

    /// 注册代码操作。
    pub fn register(&mut self, action: CodeAction) {
        self.actions.push(action);
    }

    /// 获取代码操作。
    pub fn get_actions(
        &self,
        document: &TextDocument,
        range: Range,
        only: Option<CodeActionKind>,
    ) -> Vec<CodeAction> {
        let mut results = Vec::new();

        for action in &self.actions {
            // 检查类型过滤
            if let Some(kind) = only
                && action.kind != kind
            {
                continue;
            }

            // 检查范围是否有效
            if range.start.line <= document.line_count() && range.end.line <= document.line_count()
            {
                results.push(action.clone());
            }
        }

        results
    }

    /// 获取首选操作。
    pub fn get_preferred_action(
        &self,
        document: &TextDocument,
        range: Range,
    ) -> Option<CodeAction> {
        self.get_actions(document, range, None)
            .into_iter()
            .find(|a| a.is_preferred)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Position, Range, TextDocument};

    #[test]
    fn code_action_provider_basic() {
        let mut provider = CodeActionProvider::new();
        provider.register(CodeAction {
            title: "Extract variable".to_string(),
            kind: CodeActionKind::RefactorExtract,
            diagnostics: Vec::new(),
            edit_description: None,
            is_preferred: true,
        });

        let doc = TextDocument::new("file:///test.rs", "rust", "let x = 1 + 2;").unwrap();
        let range = Range {
            start: Position {
                line: 0,
                character: 8,
            },
            end: Position {
                line: 0,
                character: 13,
            },
        };
        let actions = provider.get_actions(&doc, range, None);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "Extract variable");
    }

    #[test]
    fn code_action_filter_by_kind() {
        let mut provider = CodeActionProvider::new();
        provider.register(CodeAction {
            title: "Fix".to_string(),
            kind: CodeActionKind::QuickFix,
            diagnostics: Vec::new(),
            edit_description: None,
            is_preferred: false,
        });
        provider.register(CodeAction {
            title: "Refactor".to_string(),
            kind: CodeActionKind::Refactor,
            diagnostics: Vec::new(),
            edit_description: None,
            is_preferred: false,
        });

        let doc = TextDocument::new("file:///test.rs", "rust", "let x = 1;").unwrap();
        let range = Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 10,
            },
        };
        let actions = provider.get_actions(&doc, range, Some(CodeActionKind::QuickFix));
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].kind, CodeActionKind::QuickFix);
    }
}
