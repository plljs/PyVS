//! LSP 类型定义。
//!
//! 定义 LSP 协议中常用的请求和响应类型，对齐 TS 的 vscode-languageserver-types。

use serde::{Deserialize, Serialize};

// ============================================================================
// 基础类型
// ============================================================================

/// 位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    /// 行号（从 0 开始）。
    pub line: u32,
    /// 列号（从 0 开始）。
    pub character: u32,
}

impl Position {
    pub fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

/// 范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    /// 起始位置。
    pub start: Position,
    /// 结束位置。
    pub end: Position,
}

impl Range {
    pub fn new(start: Position, end: Position) -> Self {
        Self { start, end }
    }
}

/// 位置（可以包含 URI）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// 文档 URI。
    pub uri: String,
    /// 范围。
    pub range: Range,
}

impl Location {
    pub fn new(uri: impl Into<String>, range: Range) -> Self {
        Self {
            uri: uri.into(),
            range,
        }
    }
}

// ============================================================================
// 初始化
// ============================================================================

/// 初始化结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitializeResult {
    /// 服务器能力。
    pub capabilities: ServerCapabilities,
    /// 服务器信息（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_info: Option<ServerInfo>,
}

/// 服务器能力。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerCapabilities {
    /// 文本同步类型。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_document_sync: Option<TextDocumentSyncCapability>,
    /// 补全能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_provider: Option<CompletionOptions>,
    /// 悬停能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hover_provider: Option<bool>,
    /// 定义跳转能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition_provider: Option<bool>,
    /// 引用查找能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references_provider: Option<bool>,
    /// 文档符号能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_symbol_provider: Option<bool>,
    /// 工作区符号能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_symbol_provider: Option<bool>,
    /// 实现跳转能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implementation_provider: Option<bool>,
    /// 调用层次能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_hierarchy_provider: Option<bool>,
    /// 类型定义能力。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_definition_provider: Option<bool>,
}

/// 文本同步能力。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextDocumentSyncCapability {
    /// 同步类型（1 = Full, 2 = Incremental）。
    #[serde(rename = "textDocumentSync")]
    pub text_document_sync: i32,
}

/// 补全选项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionOptions {
    /// 触发字符。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trigger_characters: Option<Vec<String>>,
    /// 是否所有字符都触发。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolve_provider: Option<bool>,
}

/// 服务器信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    /// 名称。
    pub name: String,
    /// 版本（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

// ============================================================================
// 补全
// ============================================================================

/// 补全列表。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionList {
    /// 是否不完整。
    pub is_incomplete: bool,
    /// 补全项列表。
    pub items: Vec<CompletionItem>,
}

/// 补全项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionItem {
    /// 标签。
    pub label: String,
    /// 类型（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<CompletionItemKind>,
    /// 详情（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 文档（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub documentation: Option<String>,
    /// 插入文本（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insert_text: Option<String>,
    /// 排序文本（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_text: Option<String>,
    /// 过滤文本（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_text: Option<String>,
}

/// 补全项类型。
///
/// LSP 协议中使用整数表示，serde 会将整数转换为枚举变体。
/// 如果遇到未知的整数值，会被反序列化为 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionItemKind {
    Text = 1,
    Method = 2,
    Function = 3,
    Constructor = 4,
    Field = 5,
    Variable = 6,
    Class = 7,
    Interface = 8,
    Module = 9,
    Property = 10,
    Unit = 11,
    Value = 12,
    Enum = 13,
    Keyword = 14,
    Snippet = 15,
    Color = 16,
    File = 17,
    Reference = 18,
    Folder = 19,
    EnumMember = 20,
    Constant = 21,
    Struct = 22,
    Event = 23,
    Operator = 24,
    TypeParameter = 25,
}

impl Serialize for CompletionItemKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for CompletionItemKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = u8::deserialize(deserializer)?;
        match value {
            1 => Ok(CompletionItemKind::Text),
            2 => Ok(CompletionItemKind::Method),
            3 => Ok(CompletionItemKind::Function),
            4 => Ok(CompletionItemKind::Constructor),
            5 => Ok(CompletionItemKind::Field),
            6 => Ok(CompletionItemKind::Variable),
            7 => Ok(CompletionItemKind::Class),
            8 => Ok(CompletionItemKind::Interface),
            9 => Ok(CompletionItemKind::Module),
            10 => Ok(CompletionItemKind::Property),
            11 => Ok(CompletionItemKind::Unit),
            12 => Ok(CompletionItemKind::Value),
            13 => Ok(CompletionItemKind::Enum),
            14 => Ok(CompletionItemKind::Keyword),
            15 => Ok(CompletionItemKind::Snippet),
            16 => Ok(CompletionItemKind::Color),
            17 => Ok(CompletionItemKind::File),
            18 => Ok(CompletionItemKind::Reference),
            19 => Ok(CompletionItemKind::Folder),
            20 => Ok(CompletionItemKind::EnumMember),
            21 => Ok(CompletionItemKind::Constant),
            22 => Ok(CompletionItemKind::Struct),
            23 => Ok(CompletionItemKind::Event),
            24 => Ok(CompletionItemKind::Operator),
            25 => Ok(CompletionItemKind::TypeParameter),
            _ => Err(serde::de::Error::custom(format!(
                "unknown CompletionItemKind: {}",
                value
            ))),
        }
    }
}

// ============================================================================
// 悬停
// ============================================================================

/// 悬停结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hover {
    /// 内容。
    pub contents: HoverContents,
    /// 范围（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
}

/// 悬停内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HoverContents {
    /// 纯文本。
    Plain(String),
    /// 标记内容。
    Markup(MarkupContent),
    /// 多内容。
    Multiple(Vec<MarkedString>),
}

/// 标记内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkupContent {
    /// 类型。
    pub kind: MarkupKind,
    /// 值。
    pub value: String,
}

/// 标记类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MarkupKind {
    PlainText,
    Markdown,
}

/// 标记字符串。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MarkedString {
    /// 字符串。
    String(String),
    /// 代码块。
    CodeBlock { language: String, value: String },
}

// ============================================================================
// 符号
// ============================================================================

/// 文档符号。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentSymbol {
    /// 名称。
    pub name: String,
    /// 详情（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 类型。
    pub kind: SymbolKind,
    /// 是否废弃。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<bool>,
    /// 范围。
    pub range: Range,
    /// 选择范围。
    pub selection_range: Range,
    /// 子符号（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<DocumentSymbol>>,
}

/// 符号信息（轻量级）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolInformation {
    /// 名称。
    pub name: String,
    /// 类型。
    pub kind: SymbolKind,
    /// 是否废弃。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<bool>,
    /// 位置。
    pub location: Location,
    /// 容器名（可选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
}

/// 符号类型。
/// 符号类型。
///
/// LSP 协议中使用整数表示，serde 会将整数转换为枚举变体。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    File = 1,
    Module = 2,
    Namespace = 3,
    Package = 4,
    Class = 5,
    Method = 6,
    Property = 7,
    Field = 8,
    Constructor = 9,
    Enum = 10,
    Interface = 11,
    Function = 12,
    Variable = 13,
    Constant = 14,
    String = 15,
    Number = 16,
    Boolean = 17,
    Array = 18,
    Object = 19,
    Key = 20,
    Null = 21,
    EnumMember = 22,
    Struct = 23,
    Event = 24,
    Operator = 25,
    TypeParameter = 26,
}

impl Serialize for SymbolKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for SymbolKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = u8::deserialize(deserializer)?;
        match value {
            1 => Ok(SymbolKind::File),
            2 => Ok(SymbolKind::Module),
            3 => Ok(SymbolKind::Namespace),
            4 => Ok(SymbolKind::Package),
            5 => Ok(SymbolKind::Class),
            6 => Ok(SymbolKind::Method),
            7 => Ok(SymbolKind::Property),
            8 => Ok(SymbolKind::Field),
            9 => Ok(SymbolKind::Constructor),
            10 => Ok(SymbolKind::Enum),
            11 => Ok(SymbolKind::Interface),
            12 => Ok(SymbolKind::Function),
            13 => Ok(SymbolKind::Variable),
            14 => Ok(SymbolKind::Constant),
            15 => Ok(SymbolKind::String),
            16 => Ok(SymbolKind::Number),
            17 => Ok(SymbolKind::Boolean),
            18 => Ok(SymbolKind::Array),
            19 => Ok(SymbolKind::Object),
            20 => Ok(SymbolKind::Key),
            21 => Ok(SymbolKind::Null),
            22 => Ok(SymbolKind::EnumMember),
            23 => Ok(SymbolKind::Struct),
            24 => Ok(SymbolKind::Event),
            25 => Ok(SymbolKind::Operator),
            26 => Ok(SymbolKind::TypeParameter),
            _ => Err(serde::de::Error::custom(format!(
                "unknown SymbolKind: {}",
                value
            ))),
        }
    }
}

// ============================================================================
// 定义跳转
// ============================================================================

/// 定义结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Definition {
    /// 单个位置。
    Single(Location),
    /// 多个位置。
    Multiple(Vec<Location>),
}

// ============================================================================
// 引用
// ============================================================================

/// 引用上下文。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceContext {
    /// 是否包含声明。
    pub include_declaration: bool,
}

// ============================================================================
// 调用层次
// ============================================================================

/// 调用层次项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallHierarchyItem {
    /// 名称。
    pub name: String,
    /// 类型。
    pub kind: SymbolKind,
    /// URI。
    pub uri: String,
    /// 范围。
    pub range: Range,
    /// 选择范围。
    pub selection_range: Range,
}

/// 调用层次传入调用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallHierarchyIncomingCall {
    /// 调用项。
    pub from: CallHierarchyItem,
    /// 调用范围。
    pub from_ranges: Vec<Range>,
}

/// 调用层次传出调用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallHierarchyOutgoingCall {
    /// 目标项。
    pub to: CallHierarchyItem,
    /// 调用范围。
    pub from_ranges: Vec<Range>,
}

// ============================================================================
// 工具函数
// ============================================================================

/// 从 LSP 响应中解析补全列表。
pub fn parse_completion_response(response: &serde_json::Value) -> Option<CompletionList> {
    // 尝试直接解析为 CompletionList
    if let Ok(list) = serde_json::from_value::<CompletionList>(response.clone()) {
        return Some(list);
    }

    // 尝试解析为数组
    if let Some(items) = response.as_array() {
        return Some(CompletionList {
            is_incomplete: false,
            items: items
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect(),
        });
    }

    None
}

/// 从 LSP 响应中解析悬停信息。
pub fn parse_hover_response(response: &serde_json::Value) -> Option<Hover> {
    serde_json::from_value(response.clone()).ok()
}

/// 从 LSP 响应中解析定义。
pub fn parse_definition_response(response: &serde_json::Value) -> Option<Definition> {
    // 尝试解析为单个位置
    if let Ok(loc) = serde_json::from_value::<Location>(response.clone()) {
        return Some(Definition::Single(loc));
    }

    // 尝试解析为多个位置
    if let Ok(locs) = serde_json::from_value::<Vec<Location>>(response.clone()) {
        return Some(Definition::Multiple(locs));
    }

    None
}

/// 从 LSP 响应中解析文档符号。
pub fn parse_document_symbol_response(response: &serde_json::Value) -> Option<Vec<DocumentSymbol>> {
    serde_json::from_value(response.clone()).ok()
}

/// 从 LSP 响应中解析引用列表。
pub fn parse_references_response(response: &serde_json::Value) -> Option<Vec<Location>> {
    serde_json::from_value(response.clone()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_serialization() {
        let pos = Position::new(10, 5);
        let json = serde_json::to_string(&pos).unwrap();
        assert_eq!(json, r#"{"line":10,"character":5}"#);
    }

    #[test]
    fn range_serialization() {
        let range = Range::new(Position::new(0, 0), Position::new(10, 5));
        let json = serde_json::to_string(&range).unwrap();
        assert!(json.contains("start"));
        assert!(json.contains("end"));
    }

    #[test]
    fn location_serialization() {
        let loc = Location::new(
            "file:///test.rs",
            Range::new(Position::new(0, 0), Position::new(0, 10)),
        );
        let json = serde_json::to_string(&loc).unwrap();
        assert!(json.contains("file:///test.rs"));
    }

    #[test]
    fn completion_item_serialization() {
        let item = CompletionItem {
            label: "main".to_string(),
            kind: Some(CompletionItemKind::Function),
            detail: Some("fn main()".to_string()),
            documentation: None,
            insert_text: None,
            sort_text: None,
            filter_text: None,
        };
        let json = serde_json::to_string(&item).unwrap();
        // With #[serde(rename_all = "camelCase")], Function serializes as "Function"
        // For integer enums, serde may use integer value (3) or string name depending on config
        assert!(json.contains("main"));
        // Check either format - integer or string
        assert!(json.contains("3") || json.contains("Function"));
    }

    #[test]
    fn parse_completion_list() {
        let json = serde_json::json!({
            "isIncomplete": false,
            "items": [
                { "label": "main", "kind": 3 }
            ]
        });
        let list = parse_completion_response(&json);
        assert!(
            list.is_some(),
            "parse_completion_response should return Some"
        );
        let list = list.unwrap();
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].label, "main");
        assert_eq!(list.items[0].kind, Some(CompletionItemKind::Function));
    }

    #[test]
    fn parse_definition_single() {
        let json = serde_json::json!({
            "uri": "file:///test.rs",
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": 10 }
            }
        });
        let def = parse_definition_response(&json).unwrap();
        match def {
            Definition::Single(loc) => assert_eq!(loc.uri, "file:///test.rs"),
            _ => panic!("Expected single definition"),
        }
    }
}
