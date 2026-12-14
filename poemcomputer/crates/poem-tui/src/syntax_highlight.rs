//! 语法高亮模块。
//!
//! 提供基础语法高亮，支持 Rust、Python、JavaScript、TypeScript、Go、C/C++、Shell 等语言。
//! 使用 ANSI 颜色代码实现终端内高亮渲染。
//!
//! 高亮策略：
//! 1. 优先使用 `poem-highlight`（基于 syntect 的强大引擎）
//! 2. 如果失败或不支持，回退到内置的简单高亮器

use crate::text_width::text_display_width;
use crate::{TextStyle, TuiColor, UiNode};

/// 语法高亮令牌类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// 关键字。
    Keyword,
    /// 字符串字面量。
    String,
    /// 数字字面量。
    Number,
    /// 注释。
    Comment,
    /// 函数名。
    Function,
    /// 类型名。
    Type,
    /// 操作符。
    Operator,
    /// 标点符号。
    Punctuation,
    /// 属性/字段。
    Attribute,
    /// 普通文本。
    Plain,
    /// 宏。
    Macro,
    /// 生命周期/变量。
    Lifetime,
}

impl TokenKind {
    /// 返回令牌对应的样式。
    pub fn style(self) -> TextStyle {
        match self {
            TokenKind::Keyword => TextStyle::color(TuiColor::AnsiMagenta),
            TokenKind::String => TextStyle::color(TuiColor::Success),
            TokenKind::Number => TextStyle::color(TuiColor::AnsiCyan),
            TokenKind::Comment => TextStyle::color(TuiColor::Dim),
            TokenKind::Function => TextStyle::color(TuiColor::AnsiBlue),
            TokenKind::Type => TextStyle::color(TuiColor::AnsiCyan),
            TokenKind::Operator => TextStyle::color(TuiColor::Warning),
            TokenKind::Punctuation => TextStyle::color(TuiColor::Dim),
            TokenKind::Attribute => TextStyle::color(TuiColor::AnsiYellow),
            TokenKind::Macro => TextStyle::color(TuiColor::AnsiMagenta),
            TokenKind::Lifetime => TextStyle::color(TuiColor::Error),
            TokenKind::Plain => TextStyle::default(),
        }
    }
}

/// 高亮令牌。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightToken {
    /// 文本内容。
    pub text: String,
    /// 令牌类型。
    pub kind: TokenKind,
}

impl HighlightToken {
    pub fn new(text: impl Into<String>, kind: TokenKind) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}

/// 语言定义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Go,
    C,
    Cpp,
    Shell,
    Json,
    Toml,
    Yaml,
    Markdown,
    Html,
    Css,
    Unknown,
}

impl Language {
    /// 从文件扩展名推断语言。
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_ascii_lowercase().as_str() {
            "rs" => Language::Rust,
            "py" | "pyw" => Language::Python,
            "js" | "mjs" | "cjs" => Language::JavaScript,
            "ts" | "tsx" | "mts" => Language::TypeScript,
            "go" => Language::Go,
            "c" | "h" => Language::C,
            "cpp" | "cxx" | "cc" | "hpp" => Language::Cpp,
            "sh" | "bash" | "zsh" | "ps1" | "psm1" | "psd1" => Language::Shell,
            "json" => Language::Json,
            "toml" => Language::Toml,
            "yaml" | "yml" => Language::Yaml,
            "md" => Language::Markdown,
            "html" | "htm" => Language::Html,
            "css" => Language::Css,
            _ => Language::Unknown,
        }
    }

    /// 从语言名称字符串推断。
    pub fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Language::Rust,
            "python" | "py" => Language::Python,
            "javascript" | "js" => Language::JavaScript,
            "typescript" | "ts" => Language::TypeScript,
            "go" => Language::Go,
            "c" => Language::C,
            "c++" | "cpp" => Language::Cpp,
            "shell" | "bash" | "sh" | "zsh" | "powershell" | "pwsh" | "ps1" => Language::Shell,
            "json" => Language::Json,
            "toml" => Language::Toml,
            "yaml" | "yml" => Language::Yaml,
            "markdown" | "md" => Language::Markdown,
            "html" => Language::Html,
            "css" => Language::Css,
            _ => Language::Unknown,
        }
    }

    /// 获取语言的关键字列表。
    fn keywords(self) -> &'static [&'static str] {
        match self {
            Language::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct",
                "super", "trait", "true", "type", "unsafe", "use", "where", "while", "yield",
            ],
            Language::Python => &[
                "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if",
                "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise",
                "return", "True", "try", "while", "with", "yield",
            ],
            Language::JavaScript | Language::TypeScript => &[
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
                "false",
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
                "null",
                "of",
                "package",
                "private",
                "protected",
                "public",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "type",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
                "with",
                "yield",
            ],
            Language::Go => &[
                "break",
                "case",
                "chan",
                "const",
                "continue",
                "default",
                "defer",
                "else",
                "fallthrough",
                "for",
                "func",
                "go",
                "goto",
                "if",
                "import",
                "interface",
                "map",
                "package",
                "range",
                "return",
                "select",
                "struct",
                "switch",
                "type",
                "var",
            ],
            Language::C | Language::Cpp => &[
                "auto",
                "break",
                "case",
                "char",
                "const",
                "continue",
                "default",
                "do",
                "double",
                "else",
                "enum",
                "extern",
                "float",
                "for",
                "goto",
                "if",
                "inline",
                "int",
                "long",
                "register",
                "restrict",
                "return",
                "short",
                "signed",
                "sizeof",
                "static",
                "struct",
                "switch",
                "typedef",
                "union",
                "unsigned",
                "void",
                "volatile",
                "while",
                "class",
                "namespace",
                "template",
                "typename",
                "using",
                "virtual",
                "override",
                "nullptr",
                "true",
                "false",
                "public",
                "private",
                "protected",
            ],
            Language::Shell => &[
                "if", "then", "else", "elif", "fi", "case", "esac", "for", "while", "until", "do",
                "done", "in", "function", "select", "time", "export", "readonly", "local", "unset",
                "shift", "return", "exit", "exec", "source", "alias", "bg", "fg", "jobs", "wait",
                "kill", "cd", "pwd", "echo", "printf", "read", "test",
            ],
            _ => &[],
        }
    }

    /// 是否支持单行注释前缀。
    fn line_comment_prefix(self) -> Option<&'static str> {
        match self {
            Language::Rust
            | Language::Go
            | Language::C
            | Language::Cpp
            | Language::JavaScript
            | Language::TypeScript => Some("//"),
            Language::Python | Language::Shell | Language::Yaml => Some("#"),
            Language::Toml => Some("#"),
            _ => None,
        }
    }

    /// 是否支持块注释。
    #[allow(dead_code)]
    fn block_comment_delimiters(self) -> Option<(&'static str, &'static str)> {
        match self {
            Language::Rust
            | Language::Go
            | Language::C
            | Language::Cpp
            | Language::JavaScript
            | Language::TypeScript => Some(("/*", "*/")),
            _ => None,
        }
    }

    /// 字符串分隔符。
    fn string_delimiters(self) -> &'static [char] {
        match self {
            Language::Rust => &['"', '\''],
            Language::Python => &['"', '\''],
            Language::JavaScript | Language::TypeScript => &['"', '\'', '`'],
            Language::Go | Language::C | Language::Cpp => &['"', '\''],
            Language::Shell => &['"', '\''],
            _ => &['"'],
        }
    }
}

/// 语法高亮器。
pub struct SyntaxHighlighter {
    /// 当前语言。
    language: Language,
}

impl SyntaxHighlighter {
    /// 创建高亮器。
    pub fn new(language: Language) -> Self {
        Self { language }
    }

    /// 高亮代码行。
    pub fn highlight_line(&self, line: &str) -> Vec<HighlightToken> {
        if self.language == Language::Unknown {
            return vec![HighlightToken::new(line, TokenKind::Plain)];
        }

        let mut tokens = Vec::new();
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();
        let mut i = 0;

        // 检查行注释
        if let Some(prefix) = self.language.line_comment_prefix() {
            let trimmed = line.trim_start();
            if trimmed.starts_with(prefix) {
                return vec![HighlightToken::new(line, TokenKind::Comment)];
            }
        }

        while i < len {
            // 跳过空白
            if chars[i].is_whitespace() {
                let start = i;
                while i < len && chars[i].is_whitespace() {
                    i += 1;
                }
                tokens.push(HighlightToken::new(&line[start..i], TokenKind::Plain));
                continue;
            }

            // 字符串
            if self.language.string_delimiters().contains(&chars[i]) {
                let delim = chars[i];
                let start = i;
                i += 1;
                while i < len && chars[i] != delim {
                    if chars[i] == '\\' && i + 1 < len {
                        i += 1;
                    }
                    i += 1;
                }
                if i < len {
                    i += 1; // 包含结束引号
                }
                tokens.push(HighlightToken::new(&line[start..i], TokenKind::String));
                continue;
            }

            // 数字
            if chars[i].is_ascii_digit() {
                let start = i;
                while i < len && (chars[i].is_ascii_digit() || chars[i] == '_' || chars[i] == '.') {
                    i += 1;
                }
                // 检查十六进制/二进制前缀
                if i < len && (chars[i] == 'x' || chars[i] == 'b' || chars[i] == 'o') {
                    i += 1;
                    while i < len && (chars[i].is_ascii_hexdigit() || chars[i] == '_') {
                        i += 1;
                    }
                }
                tokens.push(HighlightToken::new(&line[start..i], TokenKind::Number));
                continue;
            }

            // 标识符/关键字
            if chars[i].is_alphabetic() || chars[i] == '_' {
                let start = i;
                while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word = &line[start..i];
                let kind = if self.language.keywords().contains(&word) {
                    TokenKind::Keyword
                } else if i < len && chars[i] == '(' {
                    TokenKind::Function
                } else if word
                    .chars()
                    .next()
                    .map(|c| c.is_uppercase())
                    .unwrap_or(false)
                    && word.len() > 1
                {
                    TokenKind::Type
                } else if word.starts_with('\'') {
                    TokenKind::Lifetime
                } else if word.starts_with('@') || word.starts_with('$') {
                    TokenKind::Macro
                } else {
                    TokenKind::Plain
                };
                tokens.push(HighlightToken::new(word, kind));
                continue;
            }

            // 操作符
            if "+-*/%=<>!&|^~?:".contains(chars[i]) {
                let start = i;
                while i < len && "+-*/%=<>!&|^~?:".contains(chars[i]) {
                    i += 1;
                }
                tokens.push(HighlightToken::new(&line[start..i], TokenKind::Operator));
                continue;
            }

            // 标点
            if "{}()[];,.".contains(chars[i]) {
                tokens.push(HighlightToken::new(
                    chars[i].to_string(),
                    TokenKind::Punctuation,
                ));
                i += 1;
                continue;
            }

            // 其他
            let start = i;
            i += 1;
            tokens.push(HighlightToken::new(&line[start..i], TokenKind::Plain));
        }

        tokens
    }

    /// 高亮整个代码块，返回带行号的 UI 节点列表。
    pub fn highlight_block(&self, code: &str, show_line_numbers: bool) -> Vec<UiNode> {
        let lines: Vec<&str> = code.lines().collect();
        let max_line_num = lines.len();
        let num_width = if show_line_numbers {
            max_line_num.to_string().len()
        } else {
            0
        };

        let mut rows = Vec::new();

        for (i, line) in lines.iter().enumerate() {
            let mut row_nodes = Vec::new();

            // 行号
            if show_line_numbers {
                let line_num = format!("{:>width$} │ ", i + 1, width = num_width);
                row_nodes.push(UiNode::styled_text(
                    line_num,
                    TextStyle::color(TuiColor::Dim),
                ));
            }

            // 高亮内容
            let tokens = self.highlight_line(line);
            for token in &tokens {
                row_nodes.push(UiNode::styled_text(&token.text, token.kind.style()));
            }

            rows.push(UiNode::row(row_nodes));
        }

        rows
    }
}

/// 高亮代码块并渲染为 UI 节点。
pub fn render_code_block(code: &str, language: Option<&str>, show_line_numbers: bool) -> UiNode {
    let lang_name = language.unwrap_or("text");

    // 尝试使用 poem-highlight（更强大的 syntect 后端）
    // 如果失败或不支持，回退到内置的简单高亮器
    if let Some(rows) = render_with_poem_highlight(code, lang_name, show_line_numbers) {
        return UiNode::column(rows);
    }

    // 回退到内置高亮器
    let lang = language
        .map(Language::from_name)
        .unwrap_or(Language::Unknown);

    let highlighter = SyntaxHighlighter::new(lang);
    let rows = highlighter.highlight_block(code, show_line_numbers);
    UiNode::column(rows)
}

/// Highlight one source line without adding a code-block header or line number.
/// Command/progress renderers use this to keep their own hanging prefixes.
pub fn render_highlighted_line(line: &str, language: &str) -> UiNode {
    let tokens = poem_highlight::highlight(language, line);
    if tokens.is_empty() {
        return UiNode::text(line);
    }
    UiNode::row(
        tokens
            .into_iter()
            .map(|token| {
                UiNode::styled_text(
                    token.text,
                    TextStyle::color(poem_highlight_token_to_color(token.kind)),
                )
            })
            .collect(),
    )
}

/// Render highlighted source with a fixed hanging prefix and terminal-width wrapping.
/// Re-highlighting each physical segment keeps the API small while preserving the
/// syntect-backed colors used by Markdown, Thought commands and tool details.
pub fn render_code_lines_with_prefix(
    code: &str,
    language: &str,
    prefix: &str,
    wrap_width: usize,
) -> Vec<UiNode> {
    let clipped_prefix = if wrap_width == 0 {
        prefix.to_owned()
    } else {
        crate::text_width::truncate_display_width(prefix, wrap_width.saturating_sub(2))
    };
    let prefix = clipped_prefix.as_str();
    let budget = if wrap_width == 0 {
        usize::MAX
    } else {
        wrap_width.saturating_sub(text_display_width(prefix)).max(1)
    };
    let mut rows = Vec::new();
    let normalized = code.replace("\r\n", "\n");
    for logical_line in normalized.split('\n') {
        let mut segments = crate::text_width::wrap_source_display_width(logical_line, budget);
        if segments.is_empty() {
            segments.push(String::new());
        }
        for segment in segments {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, TextStyle::color(TuiColor::Dim)),
                render_highlighted_line(&segment, language),
            ]));
        }
    }
    if rows.is_empty() {
        rows.push(UiNode::styled_text(prefix, TextStyle::color(TuiColor::Dim)));
    }
    rows
}

/// 使用 poem-highlight 进行语法高亮（如果可用）
fn render_with_poem_highlight(
    code: &str,
    language: &str,
    show_line_numbers: bool,
) -> Option<Vec<UiNode>> {
    let mut rows = Vec::new();
    let lines: Vec<&str> = code.lines().collect();
    let line_num_width = if show_line_numbers {
        lines.len().to_string().len().max(1)
    } else {
        0
    };

    for (line_idx, line) in lines.iter().enumerate() {
        let mut row_nodes = Vec::new();

        // 行号
        if show_line_numbers {
            let line_num = format!("{:>width$} │ ", line_idx + 1, width = line_num_width);
            row_nodes.push(UiNode::styled_text(
                line_num,
                TextStyle::color(TuiColor::Dim),
            ));
        }

        // 每次高亮一个物理行。`column` 是行本地的，因此这保留了确切的
        // token 边界，无需从整个文件的 token 流中重建行号。
        let tokens = poem_highlight::highlight(language, line);
        if tokens.is_empty() {
            row_nodes.push(UiNode::text(line.to_string()));
        } else {
            for token in tokens {
                row_nodes.push(UiNode::styled_text(
                    token.text,
                    TextStyle::color(poem_highlight_token_to_color(token.kind)),
                ));
            }
        }

        rows.push(UiNode::row(row_nodes));
    }

    if rows.is_empty() {
        rows.push(UiNode::text(String::new()));
    }

    Some(rows)
}

/// 将 poem-highlight 的 TokenKind 映射到 TuiColor
fn poem_highlight_token_to_color(kind: poem_highlight::TokenKind) -> TuiColor {
    use poem_highlight::TokenKind as PTK;
    match kind {
        PTK::Keyword => TuiColor::AnsiMagenta,
        PTK::String => TuiColor::Success,
        PTK::Comment => TuiColor::Dim,
        PTK::Number => TuiColor::AnsiCyan,
        PTK::Function => TuiColor::AnsiBlue,
        PTK::TypeName => TuiColor::AnsiCyan,
        PTK::Operator => TuiColor::Warning,
        PTK::Punctuation => TuiColor::Dim,
        PTK::Text => TuiColor::Text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_from_extension() {
        assert_eq!(Language::from_extension("rs"), Language::Rust);
        assert_eq!(Language::from_extension("py"), Language::Python);
        assert_eq!(Language::from_extension("ts"), Language::TypeScript);
        assert_eq!(Language::from_extension("go"), Language::Go);
        assert_eq!(Language::from_extension("xyz"), Language::Unknown);
    }

    #[test]
    fn language_from_name() {
        assert_eq!(Language::from_name("rust"), Language::Rust);
        assert_eq!(Language::from_name("Python"), Language::Python);
        assert_eq!(Language::from_name("JS"), Language::JavaScript);
        assert_eq!(Language::from_name("PowerShell"), Language::Shell);
        assert_eq!(Language::from_extension("ps1"), Language::Shell);
        assert_eq!(Language::from_name("unknown"), Language::Unknown);
    }

    #[test]
    fn highlight_rust_keyword() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let tokens = highlighter.highlight_line("fn main() {");
        assert!(!tokens.is_empty());
        assert_eq!(tokens[0].kind, TokenKind::Keyword);
        assert_eq!(tokens[0].text, "fn");
    }

    #[test]
    fn poem_highlight_tokens_are_applied_to_rendered_code() {
        let node = render_code_block("fn main() { let value = 42; }", Some("rust"), false);
        let UiNode::Box { children, .. } = node else {
            panic!("expected code block column");
        };
        let UiNode::Box {
            children: spans, ..
        } = &children[0]
        else {
            panic!("expected highlighted code row");
        };
        assert!(spans.len() > 1, "syntect tokens must not be flattened");
        assert!(spans.iter().any(|span| matches!(
            span,
            UiNode::Text(text) if text.style.color != Some(TuiColor::Text)
        )));
    }

    #[test]
    fn highlight_rust_string() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let tokens = highlighter.highlight_line(r#"let s = "hello";"#);
        let string_token = tokens.iter().find(|t| t.kind == TokenKind::String);
        assert!(string_token.is_some());
        assert_eq!(string_token.unwrap().text, r#""hello""#);
    }

    #[test]
    fn highlight_rust_number() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let tokens = highlighter.highlight_line("let x = 42;");
        let num_token = tokens.iter().find(|t| t.kind == TokenKind::Number);
        assert!(num_token.is_some());
        assert_eq!(num_token.unwrap().text, "42");
    }

    #[test]
    fn highlight_rust_comment() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let tokens = highlighter.highlight_line("// this is a comment");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].kind, TokenKind::Comment);
    }

    #[test]
    fn highlight_rust_function() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let tokens = highlighter.highlight_line("println!(\"hi\")");
        // println! is a macro - println gets tagged as Plain (not followed directly by '(')
        // but we can verify the string and operator are highlighted
        let string_token = tokens.iter().find(|t| t.kind == TokenKind::String);
        assert!(string_token.is_some());
        assert_eq!(string_token.unwrap().text, "\"hi\"");
    }

    #[test]
    fn highlight_python_keyword() {
        let highlighter = SyntaxHighlighter::new(Language::Python);
        let tokens = highlighter.highlight_line("def hello():");
        assert_eq!(tokens[0].kind, TokenKind::Keyword);
        assert_eq!(tokens[0].text, "def");
    }

    #[test]
    fn highlight_python_comment() {
        let highlighter = SyntaxHighlighter::new(Language::Python);
        let tokens = highlighter.highlight_line("# comment");
        assert_eq!(tokens[0].kind, TokenKind::Comment);
    }

    #[test]
    fn highlight_shell_keyword() {
        let highlighter = SyntaxHighlighter::new(Language::Shell);
        let tokens = highlighter.highlight_line("if [ -f file ]; then");
        assert_eq!(tokens[0].kind, TokenKind::Keyword);
    }

    #[test]
    fn highlight_unknown_language() {
        let highlighter = SyntaxHighlighter::new(Language::Unknown);
        let tokens = highlighter.highlight_line("some text");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].kind, TokenKind::Plain);
    }

    #[test]
    fn highlight_block_with_line_numbers() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let rows = highlighter.highlight_block("fn main() {\n    println!(\"hi\");\n}", true);
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn highlight_block_without_line_numbers() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let rows = highlighter.highlight_block("let x = 1;", false);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn token_kind_styles_differ() {
        let keyword_style = TokenKind::Keyword.style();
        let string_style = TokenKind::String.style();
        let comment_style = TokenKind::Comment.style();
        // 至少确保不是全部相同
        assert!(keyword_style != string_style || string_style != comment_style);
    }

    #[test]
    fn render_code_block_integration() {
        let node = render_code_block("fn main() {}", Some("rust"), true);
        // 应该返回一个 Box 节点
        match node {
            UiNode::Box { .. } => {}
            _ => panic!("Expected Box node"),
        }
    }

    #[test]
    fn highlight_rust_type() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let tokens = highlighter.highlight_line("let s: String = String::new();");
        let type_token = tokens.iter().find(|t| t.kind == TokenKind::Type);
        assert!(type_token.is_some());
    }

    #[test]
    fn highlight_rust_operator() {
        let highlighter = SyntaxHighlighter::new(Language::Rust);
        let tokens = highlighter.highlight_line("x += 1;");
        let op_token = tokens.iter().find(|t| t.kind == TokenKind::Operator);
        assert!(op_token.is_some());
    }

    #[test]
    fn highlight_json() {
        let highlighter = SyntaxHighlighter::new(Language::Json);
        let tokens = highlighter.highlight_line(r#"{"key": "value"}"#);
        let string_token = tokens.iter().find(|t| t.kind == TokenKind::String);
        assert!(string_token.is_some());
    }
}
