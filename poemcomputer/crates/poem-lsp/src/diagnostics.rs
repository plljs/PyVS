use crate::{Range, TextDocument};
use std::collections::BTreeMap;

/// 诊断严重级别。
///
/// 级别对齐 LSP 常见 error/warning/information/hint。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    /// Server omitted severity; do not invent an error/warning classification.
    Unspecified,
    /// 错误。
    Error,
    /// 警告。
    Warning,
    /// 信息。
    Information,
    /// 提示。
    Hint,
}

/// LSP 诊断。
///
/// 诊断包含范围、严重级别和消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 诊断范围。
    pub range: Range,
    /// 严重级别。
    pub severity: DiagnosticSeverity,
    /// 诊断消息。
    pub message: String,
}

/// 诊断存储。
///
/// 存储按文档 URI 保存诊断列表。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiagnosticStore {
    /// 诊断表。
    diagnostics: BTreeMap<String, Vec<Diagnostic>>,
}

impl DiagnosticStore {
    /// 发布诊断。
    ///
    /// `document` 是目标文档；`diagnostics` 是诊断集合。
    pub fn publish(&mut self, document: &TextDocument, diagnostics: Vec<Diagnostic>) {
        self.diagnostics.insert(document.uri.clone(), diagnostics);
    }

    /// 读取诊断。
    ///
    /// `uri` 是文档 URI；返回值是诊断切片。
    pub fn get(&self, uri: &str) -> &[Diagnostic] {
        self.diagnostics.get(uri).map(Vec::as_slice).unwrap_or(&[])
    }
}
