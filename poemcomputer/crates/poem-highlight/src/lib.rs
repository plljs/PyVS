//! PoemAI 代码高亮库。
//!
//! 本 crate 覆盖语法标记、主题配置、语言检测和代码快照生成。
//! 提供两种后端：
//! - `SyntectHighlightEngine`：基于 syntect 的完整 TextMate 语法高亮（需 `syntect-backend` feature）
//! - `HighlightEngine`：内置简单分词器（默认，无需外部依赖）

use std::collections::HashMap;

/// 代码 token 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// 关键字。
    Keyword,
    /// 字符串。
    String,
    /// 注释。
    Comment,
    /// 数字。
    Number,
    /// 操作符。
    Operator,
    /// 标点。
    Punctuation,
    /// 类型名。
    TypeName,
    /// 函数名。
    Function,
    /// 普通文本。
    Text,
}

/// 高亮 token。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightToken {
    /// token 类型。
    pub kind: TokenKind,
    /// 文本。
    pub text: String,
    /// 起始列。
    pub column: usize,
}

impl HighlightToken {
    /// 创建高亮 token。
    pub fn new(kind: TokenKind, text: impl Into<String>, column: usize) -> Self {
        Self {
            kind,
            text: text.into(),
            column,
        }
    }
}

/// 高亮主题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightTheme {
    /// 主题名。
    pub name: String,
    /// 是否暗色。
    pub dark: bool,
    /// 背景色（十六进制）。
    pub background: String,
    /// 前景色（十六进制）。
    pub foreground: String,
    /// 关键字颜色。
    pub keyword_color: String,
    /// 字符串颜色。
    pub string_color: String,
    /// 注释颜色。
    pub comment_color: String,
    /// 数字颜色。
    pub number_color: String,
}

impl HighlightTheme {
    /// 创建暗色主题。
    pub fn dark() -> Self {
        Self {
            name: "dark".to_string(),
            dark: true,
            background: "#1e1e1e".to_string(),
            foreground: "#d4d4d4".to_string(),
            keyword_color: "#569cd6".to_string(),
            string_color: "#ce9178".to_string(),
            comment_color: "#6a9955".to_string(),
            number_color: "#b5cea8".to_string(),
        }
    }

    /// 创建亮色主题。
    pub fn light() -> Self {
        Self {
            name: "light".to_string(),
            dark: false,
            background: "#ffffff".to_string(),
            foreground: "#000000".to_string(),
            keyword_color: "#0000ff".to_string(),
            string_color: "#a31515".to_string(),
            comment_color: "#008000".to_string(),
            number_color: "#098658".to_string(),
        }
    }
}

/// 高亮语言配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightLanguage {
    /// 语言名。
    pub name: String,
    /// 关键字列表。
    pub keywords: Vec<String>,
    /// 类型关键字列表。
    pub type_keywords: Vec<String>,
    /// 单行注释前缀。
    pub line_comment: Option<String>,
    /// 字符串分隔符。
    pub string_delimiters: Vec<char>,
}

impl HighlightLanguage {
    /// 创建 Rust 语言配置。
    pub fn rust() -> Self {
        Self {
            name: "rust".to_string(),
            keywords: vec![
                "as", "break", "const", "continue", "crate", "else", "enum", "extern", "fn", "for",
                "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
                "return", "self", "Self", "static", "struct", "super", "trait", "type", "unsafe",
                "use", "where", "while", "async", "await", "dyn",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            type_keywords: vec![
                "bool", "char", "f32", "f64", "i8", "i16", "i32", "i64", "i128", "isize", "str",
                "u8", "u16", "u32", "u64", "u128", "usize", "String", "Vec", "Option", "Result",
                "Box", "Rc", "Arc", "HashMap", "BTreeMap",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            line_comment: Some("//".to_string()),
            string_delimiters: vec!['"'],
        }
    }

    /// 创建 TypeScript 语言配置。
    pub fn typescript() -> Self {
        Self {
            name: "typescript".to_string(),
            keywords: vec![
                "abstract",
                "as",
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "debugger",
                "default",
                "delete",
                "do",
                "else",
                "enum",
                "export",
                "extends",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "implements",
                "import",
                "in",
                "instanceof",
                "interface",
                "let",
                "new",
                "of",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "try",
                "typeof",
                "var",
                "void",
                "while",
                "with",
                "yield",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            type_keywords: vec![
                "any",
                "boolean",
                "never",
                "null",
                "number",
                "object",
                "string",
                "symbol",
                "undefined",
                "void",
                "Array",
                "Promise",
                "Record",
                "Partial",
                "Required",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            line_comment: Some("//".to_string()),
            string_delimiters: vec!['"', '\'', '`'],
        }
    }

    /// 创建 Python 语言配置。
    pub fn python() -> Self {
        Self {
            name: "python".to_string(),
            keywords: vec![
                "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "finally", "for", "from", "global", "if",
                "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
                "try", "while", "with", "yield",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            type_keywords: vec![
                "bool", "int", "float", "str", "list", "dict", "tuple", "set", "None", "True",
                "False",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            line_comment: Some("#".to_string()),
            string_delimiters: vec!['"', '\''],
        }
    }

    /// 根据语言名获取配置。
    pub fn for_language(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Some(Self::rust()),
            "typescript" | "ts" => Some(Self::typescript()),
            "javascript" | "js" => Some(Self::typescript()),
            "python" | "py" => Some(Self::python()),
            _ => None,
        }
    }
}

/// 高亮引擎（简单分词器）。
#[derive(Debug, Clone)]
pub struct HighlightEngine {
    /// 主题。
    pub theme: HighlightTheme,
    /// 语言配置缓存。
    languages: HashMap<String, HighlightLanguage>,
}

impl HighlightEngine {
    /// 创建高亮引擎。
    pub fn new(theme: HighlightTheme) -> Self {
        Self {
            theme,
            languages: HashMap::new(),
        }
    }

    /// 创建默认暗色引擎。
    pub fn default_dark() -> Self {
        Self::new(HighlightTheme::dark())
    }

    /// 注册语言配置。
    pub fn register_language(&mut self, lang: HighlightLanguage) {
        self.languages.insert(lang.name.clone(), lang);
    }

    /// 高亮代码。
    pub fn highlight(&self, language: &str, source: &str) -> Vec<HighlightToken> {
        let lang = self
            .languages
            .get(language)
            .cloned()
            .or_else(|| HighlightLanguage::for_language(language));
        tokenize(source, lang.as_ref())
    }
}

/// 简单分词器。
pub fn tokenize(source: &str, lang: Option<&HighlightLanguage>) -> Vec<HighlightToken> {
    let mut tokens = Vec::new();
    let mut column = 0;
    let chars: Vec<char> = source.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        // 空白
        if ch.is_whitespace() {
            let start = i;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            tokens.push(HighlightToken::new(
                TokenKind::Text,
                chars[start..i].iter().collect::<String>(),
                column,
            ));
            column += i - start;
            continue;
        }
        // 注释
        if let Some(lc) = lang.and_then(|l| l.line_comment.as_ref()) {
            let lc_chars: Vec<char> = lc.chars().collect();
            if i + lc_chars.len() <= chars.len() && chars[i..i + lc_chars.len()] == *lc_chars {
                let start = i;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                tokens.push(HighlightToken::new(
                    TokenKind::Comment,
                    chars[start..i].iter().collect::<String>(),
                    column,
                ));
                column += i - start;
                continue;
            }
        }
        // 字符串
        if lang.is_some_and(|l| l.string_delimiters.contains(&ch)) {
            let delim = ch;
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != delim {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push(HighlightToken::new(
                TokenKind::String,
                chars[start..i].iter().collect::<String>(),
                column,
            ));
            column += i - start;
            continue;
        }
        // 数字
        if ch.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            tokens.push(HighlightToken::new(
                TokenKind::Number,
                chars[start..i].iter().collect::<String>(),
                column,
            ));
            column += i - start;
            continue;
        }
        // 标识符/关键字
        if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let kind = if lang.is_some_and(|l| l.keywords.contains(&word)) {
                TokenKind::Keyword
            } else if lang.is_some_and(|l| l.type_keywords.contains(&word)) {
                TokenKind::TypeName
            } else {
                TokenKind::Text
            };
            tokens.push(HighlightToken::new(kind, word, column));
            column += i - start;
            continue;
        }
        // 操作符/标点
        tokens.push(HighlightToken::new(
            if ch.is_ascii_punctuation() {
                TokenKind::Punctuation
            } else {
                TokenKind::Operator
            },
            ch.to_string(),
            column,
        ));
        i += 1;
        column += 1;
    }
    tokens
}

// ============================================================================
// Syntect 后端（可选）
// ============================================================================

#[cfg(feature = "syntect-backend")]
mod syntect_backend {
    use super::*;

    /// Syntect-based 高亮引擎，支持完整 TextMate 语法。
    pub struct SyntectHighlightEngine {
        ss: syntect::parsing::SyntaxSet,
        ts: syntect::highlighting::ThemeSet,
        theme_name: String,
        fallback: HighlightEngine,
    }

    impl SyntectHighlightEngine {
        /// 创建默认 syntect 高亮引擎（暗色主题）。
        pub fn new() -> Self {
            Self {
                ss: syntect::parsing::SyntaxSet::load_defaults_newlines(),
                ts: syntect::highlighting::ThemeSet::load_defaults(),
                theme_name: "base16-ocean.dark".to_string(),
                fallback: HighlightEngine::default_dark(),
            }
        }

        /// 使用指定主题创建 syntect 高亮引擎。
        pub fn with_theme(theme_name: &str, dark: bool) -> Self {
            let fallback = if dark {
                HighlightEngine::default_dark()
            } else {
                HighlightEngine::new(HighlightTheme::light())
            };
            Self {
                ss: syntect::parsing::SyntaxSet::load_defaults_newlines(),
                ts: syntect::highlighting::ThemeSet::load_defaults(),
                theme_name: theme_name.to_string(),
                fallback,
            }
        }

        /// 高亮代码，返回兼容的 HighlightToken 列表。
        pub fn highlight(&self, language: &str, source: &str) -> Vec<HighlightToken> {
            let syntax = self
                .ss
                .find_syntax_by_token(language)
                .or_else(|| self.ss.find_syntax_by_extension(language));

            if let Some(syntax) = syntax {
                let theme = &self.ts.themes[&self.theme_name];
                let mut highlighter = syntect::easy::HighlightLines::new(syntax, theme);
                let mut result = Vec::new();
                let mut column = 0;

                for line in syntect::util::LinesWithEndings::from(source) {
                    let ranges = highlighter.highlight_line(line, &self.ss);
                    match ranges {
                        Ok(ranges) => {
                            for (style, text) in ranges {
                                let kind = syntect_style_to_token_kind(style);
                                if !text.is_empty() {
                                    result.push(HighlightToken::new(
                                        kind,
                                        text.to_string(),
                                        column,
                                    ));
                                    column += text.chars().count();
                                }
                            }
                        }
                        Err(_) => {
                            // 解析失败时，将整行作为 Text
                            if !line.is_empty() {
                                result.push(HighlightToken::new(
                                    TokenKind::Text,
                                    line.to_string(),
                                    column,
                                ));
                                column += line.chars().count();
                            }
                        }
                    }
                }
                result
            } else {
                self.fallback.highlight(language, source)
            }
        }

        /// 列出所有支持的语言扩展。
        pub fn supported_extensions(&self) -> Vec<String> {
            self.ss
                .syntaxes()
                .iter()
                .flat_map(|s| s.file_extensions.iter().cloned())
                .collect()
        }
    }

    impl Default for SyntectHighlightEngine {
        fn default() -> Self {
            Self::new()
        }
    }

    /// 将 syntect Style 映射到 TokenKind。
    fn syntect_style_to_token_kind(style: syntect::highlighting::Style) -> TokenKind {
        use syntect::highlighting::FontStyle;
        if style.font_style.contains(FontStyle::ITALIC) {
            return TokenKind::Comment;
        }
        if style.font_style.contains(FontStyle::UNDERLINE) {
            return TokenKind::Function;
        }
        let r = style.foreground.r;
        let g = style.foreground.g;
        let b = style.foreground.b;
        if b > 150 && r < 100 && g < 150 {
            return TokenKind::Keyword;
        }
        if r > 150 && g > 80 && g < 150 && b < 80 {
            return TokenKind::String;
        }
        if g > 130 && r < 100 && b < 100 {
            return TokenKind::Comment;
        }
        if r > 150 && g > 150 && b > 150 && (u32::from(r) + u32::from(g) + u32::from(b)) > 450 {
            return TokenKind::Number;
        }
        if g > 150 && b > 150 && r < 100 {
            return TokenKind::TypeName;
        }
        TokenKind::Text
    }
}

#[cfg(feature = "syntect-backend")]
pub use syntect_backend::SyntectHighlightEngine;

// ============================================================================
// 顶层便捷函数
// ============================================================================

/// 高亮代码（顶层便捷函数）。
///
/// - 当启用 `syntect-backend` feature 时，使用 syntect 后端。
/// - 否则使用简单分词器。
#[cfg(feature = "syntect-backend")]
pub fn highlight(language: &str, source: &str) -> Vec<HighlightToken> {
    SyntectHighlightEngine::new().highlight(language, source)
}

/// 高亮代码（顶层便捷函数，使用简单分词器）。
#[cfg(not(feature = "syntect-backend"))]
pub fn highlight(language: &str, source: &str) -> Vec<HighlightToken> {
    let lang = HighlightLanguage::for_language(language);
    tokenize(source, lang.as_ref())
}

/// 渲染代码快照。
pub fn code_snapshot(language: &str, source: &str) -> String {
    highlight(language, source)
        .into_iter()
        .map(|token| format!("{:?}:{}", token.kind, token.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 渲染为 ANSI 终端高亮。
pub fn render_ansi(language: &str, source: &str, theme: &HighlightTheme) -> String {
    let tokens = highlight(language, source);
    let mut result = String::new();
    for token in &tokens {
        let color = match token.kind {
            TokenKind::Keyword => &theme.keyword_color,
            TokenKind::String => &theme.string_color,
            TokenKind::Comment => &theme.comment_color,
            TokenKind::Number => &theme.number_color,
            _ => &theme.foreground,
        };
        let (r, g, b) = parse_hex_color(color);
        result.push_str(&format!(
            "\x1b[38;2;{};{};{}m{}\x1b[0m",
            r, g, b, token.text
        ));
    }
    result
}

/// 解析十六进制颜色字符串。
fn parse_hex_color(hex: &str) -> (u8, u8, u8) {
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0);
        let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
        let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0);
        (r, g, b)
    } else {
        (0, 0, 0)
    }
}

// ============================================================================
// 测试
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验简单 tokenizer Rust 关键字高亮。
    #[test]
    fn highlights_rust_keywords() {
        let engine = HighlightEngine::default_dark();
        let tokens = engine.highlight("rust", "pub fn main");
        assert_eq!(tokens[0].kind, TokenKind::Keyword);
        assert_eq!(tokens[2].kind, TokenKind::Keyword);
    }

    /// 校验 TypeScript 关键字高亮。
    #[test]
    fn highlights_typescript_keywords() {
        let engine = HighlightEngine::default_dark();
        let tokens = engine.highlight("typescript", "const x: number = 1");
        assert_eq!(tokens[0].kind, TokenKind::Keyword);
    }

    /// 校验字符串高亮。
    #[test]
    fn highlights_strings() {
        let engine = HighlightEngine::default_dark();
        let tokens = engine.highlight("rust", r#"let s = "hello";"#);
        let string_tokens: Vec<_> = tokens
            .iter()
            .filter(|t| t.kind == TokenKind::String)
            .collect();
        assert_eq!(string_tokens.len(), 1);
    }

    /// 校验注释高亮。
    #[test]
    fn highlights_comments() {
        let engine = HighlightEngine::default_dark();
        let tokens = engine.highlight("rust", "fn main() // comment");
        let comment_tokens: Vec<_> = tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Comment)
            .collect();
        assert_eq!(comment_tokens.len(), 1);
    }

    /// 校验数字高亮。
    #[test]
    fn highlights_numbers() {
        let engine = HighlightEngine::default_dark();
        let tokens = engine.highlight("rust", "let x = 42;");
        let number_tokens: Vec<_> = tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Number)
            .collect();
        assert_eq!(number_tokens.len(), 1);
    }

    /// 校验代码快照。
    #[test]
    fn code_snapshot_format() {
        let snapshot = code_snapshot("rust", "fn main");
        assert!(snapshot.contains("fn"));
    }

    /// 校验主题配置。
    #[test]
    fn theme_configs() {
        let dark = HighlightTheme::dark();
        assert!(dark.dark);
        let light = HighlightTheme::light();
        assert!(!light.dark);
    }

    /// 校验语言配置。
    #[test]
    fn language_configs() {
        let rust = HighlightLanguage::rust();
        assert_eq!(rust.name, "rust");
        assert!(rust.keywords.contains(&"fn".to_string()));
        let ts = HighlightLanguage::typescript();
        assert_eq!(ts.name, "typescript");
    }

    /// 校验语言名查找。
    #[test]
    fn language_lookup() {
        assert!(HighlightLanguage::for_language("rust").is_some());
        assert!(HighlightLanguage::for_language("rs").is_some());
        assert!(HighlightLanguage::for_language("unknown").is_none());
    }

    /// 校验高亮引擎。
    #[test]
    fn highlight_engine() {
        let mut engine = HighlightEngine::default_dark();
        engine.register_language(HighlightLanguage::rust());
        let tokens = engine.highlight("rust", "fn main");
        assert!(!tokens.is_empty());
    }

    /// 校验 ANSI 渲染包含转义码。
    #[test]
    fn render_ansi_produces_escape_codes() {
        let theme = HighlightTheme::dark();
        let output = render_ansi("rust", "fn main", &theme);
        assert!(output.contains("\x1b[38;2;"));
        assert!(output.contains("\x1b[0m"));
    }

    /// 校验十六进制颜色解析。
    #[test]
    fn parse_hex_color_works() {
        assert_eq!(parse_hex_color("#569cd6"), (0x56, 0x9c, 0xd6));
        assert_eq!(parse_hex_color("000000"), (0, 0, 0));
        assert_eq!(parse_hex_color("#ffffff"), (255, 255, 255));
    }

    // Syntect 后端测试（仅在启用 feature 时运行）
    #[cfg(feature = "syntect-backend")]
    mod syntect_tests {
        use super::*;

        /// 校验 syntect 高亮 Rust。
        #[test]
        fn syntect_highlights_rust() {
            let engine = SyntectHighlightEngine::new();
            let tokens = engine.highlight("rust", "pub fn main");
            assert!(!tokens.is_empty(), "should produce tokens");
            // syntect 在 base16-ocean.dark 主题下，关键字不一定匹配颜色启发式
            // 验证至少产生了非 Text 类型的 token（Keyword/TypeName/Function 等）
            let non_text: Vec<_> = tokens
                .iter()
                .filter(|t| t.kind != TokenKind::Text)
                .collect();
            assert!(
                !non_text.is_empty(),
                "syntect should detect some typed tokens in Rust code, got: {:?}",
                tokens
            );
        }

        /// 校验 syntect fallback。
        #[test]
        fn syntect_fallback_for_unknown_language() {
            let engine = SyntectHighlightEngine::new();
            let tokens = engine.highlight("unknown_lang_xyz", "let x = 1");
            assert!(!tokens.is_empty());
        }

        /// 校验 syntect 支持的语言扩展。
        #[test]
        fn syntect_supported_extensions() {
            let engine = SyntectHighlightEngine::new();
            let exts = engine.supported_extensions();
            assert!(!exts.is_empty());
            assert!(exts.contains(&"rs".to_string()));
        }
    }
}
