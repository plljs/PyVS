use crate::LspError;
use poem_i18n::t;

/// LSP 位置。
///
/// 位置使用零基行列号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// 行号。
    pub line: u32,
    /// 字符列。
    pub character: u32,
}

/// LSP 范围。
///
/// 范围包含开始和结束位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// 开始位置。
    pub start: Position,
    /// 结束位置。
    pub end: Position,
}

/// 文本文档。
///
/// 文档保存 URI、语言 ID、版本和全文内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDocument {
    /// 文档 URI。
    pub uri: String,
    /// 语言 ID。
    pub language_id: String,
    /// 文档版本。
    pub version: i32,
    /// 文档文本。
    pub text: String,
}

impl TextDocument {
    /// 创建文本文档。
    ///
    /// `uri` 是文档 URI；`text` 是全文内容。
    pub fn new(
        uri: impl Into<String>,
        language_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<Self, LspError> {
        let uri = uri.into();
        if uri.trim().is_empty() {
            return Err(LspError::InvalidInput {
                reason: t("lsp.types.uriEmpty"),
            });
        }
        Ok(Self {
            uri,
            language_id: language_id.into(),
            version: 1,
            text: text.into(),
        })
    }

    /// 返回指定行文本。
    ///
    /// `line` 是零基行号；返回值是对应行。
    pub fn line(&self, line: u32) -> Option<&str> {
        self.text.lines().nth(line as usize)
    }

    /// 返回文档行数。
    pub fn line_count(&self) -> u32 {
        self.text.lines().count() as u32
    }
}
