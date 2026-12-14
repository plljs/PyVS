//! PoemAI 搜索工具模块。
//!
//! 提供Glob和Grep搜索功能。
//!
//! 文件名称：ignore.rs
//! 作者：JensenLi
//! 时间：2026/6

use std::path::Path;

/// 忽略规则条目类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnorePattern {
    /// 路径片段匹配（包含即忽略）。
    Fragment(String),
    /// 前缀匹配（以指定前缀开头即忽略）。
    Prefix(String),
    /// 后缀匹配（以指定后缀结尾即忽略）。
    Suffix(String),
    /// 通配符模式（简化的 glob 匹配）。
    Glob(String),
    /// 取反规则，按 .gitignore 顺序重新包含已忽略路径。
    Negated(Box<IgnorePattern>),
}

/// Ignore 规则。
///
/// 支持路径片段忽略、.gitignore 文件解析和 .ignore 文件解析。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IgnoreRules {
    /// 忽略模式列表。
    pub patterns: Vec<IgnorePattern>,
    /// 忽略片段列表（向后兼容）。
    pub fragments: Vec<String>,
}

impl IgnoreRules {
    /// 创建空 ignore 规则。
    ///
    /// 返回值不会忽略任何路径。
    pub fn new() -> Self {
        Self {
            patterns: Vec::new(),
            fragments: Vec::new(),
        }
    }

    /// 添加忽略片段。
    ///
    /// `fragment` 是路径片段；空片段会被忽略。
    pub fn with_fragment(mut self, fragment: impl Into<String>) -> Self {
        let fragment = fragment.into();
        if !fragment.is_empty() {
            let normalized = fragment.replace('\\', "/");
            self.fragments.push(normalized.clone());
            self.patterns.push(IgnorePattern::Fragment(normalized));
        }
        self
    }

    /// 添加前缀匹配规则。
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        let prefix = prefix.into();
        if !prefix.is_empty() {
            self.patterns
                .push(IgnorePattern::Prefix(prefix.replace('\\', "/")));
        }
        self
    }

    /// 添加后缀匹配规则。
    pub fn with_suffix(mut self, suffix: impl Into<String>) -> Self {
        let suffix = suffix.into();
        if !suffix.is_empty() {
            self.patterns
                .push(IgnorePattern::Suffix(suffix.replace('\\', "/")));
        }
        self
    }

    /// 从 ignore 文本构造规则。
    ///
    /// `text` 是换行分隔的规则；空行和 `#` 注释会被忽略。
    /// 支持 .gitignore 格式的规则：
    /// - `#` 注释
    /// - `!` 取反（按顺序重新包含已忽略路径）
    /// - 以 `/` 结尾的目录规则
    /// - `*` 通配符
    pub fn parse(text: &str) -> Self {
        let mut rules = Self::new();
        for line in text.lines() {
            let line = line.trim();
            // 跳过空行和注释
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let negated = line.starts_with('!');
            let line = if negated { &line[1..] } else { line };
            // 移除尾部斜杠（目录标记）
            let pattern = line.trim_end_matches('/').to_string();
            if pattern.is_empty() {
                continue;
            }
            // 判断是否包含通配符
            let ignore_pattern = if pattern.contains('*') || pattern.contains('?') {
                IgnorePattern::Glob(pattern.replace('\\', "/"))
            } else {
                IgnorePattern::Fragment(pattern.replace('\\', "/"))
            };
            if negated {
                rules
                    .patterns
                    .push(IgnorePattern::Negated(Box::new(ignore_pattern)));
            } else {
                if let IgnorePattern::Fragment(fragment) = &ignore_pattern {
                    rules.fragments.push(fragment.clone());
                }
                rules.patterns.push(ignore_pattern);
            }
        }
        rules
    }

    /// 从 .gitignore 文件加载规则。
    ///
    /// `dir` 是包含 .gitignore 的目录；返回值是解析后的规则。
    /// 如果文件不存在，返回空规则。
    pub fn from_gitignore(dir: &Path) -> Self {
        let gitignore_path = dir.join(".gitignore");
        match std::fs::read_to_string(&gitignore_path) {
            Ok(content) => Self::parse(&content),
            Err(_) => Self::new(),
        }
    }

    /// 从 .ignore 文件加载规则。
    ///
    /// `dir` 是包含 .ignore 的目录；返回值是解析后的规则。
    /// 如果文件不存在，返回空规则。
    pub fn from_ignore_file(dir: &Path) -> Self {
        let ignore_path = dir.join(".ignore");
        match std::fs::read_to_string(&ignore_path) {
            Ok(content) => Self::parse(&content),
            Err(_) => Self::new(),
        }
    }

    /// 从目录加载所有忽略规则。
    ///
    /// `dir` 是根目录；返回值合并 .gitignore 和 .ignore 的规则。
    pub fn from_directory(dir: &Path) -> Self {
        let mut rules = Self::new();
        // 加载 .gitignore
        let gitignore = Self::from_gitignore(dir);
        rules.patterns.extend(gitignore.patterns);
        rules.fragments.extend(gitignore.fragments);
        // 加载 .ignore
        let ignore = Self::from_ignore_file(dir);
        rules.patterns.extend(ignore.patterns);
        rules.fragments.extend(ignore.fragments);
        rules
    }

    /// 判断路径是否被忽略。
    ///
    /// `path` 是待检查路径；返回值表示是否应该被忽略。
    pub fn ignores(&self, path: &Path) -> bool {
        let text = path.to_string_lossy().replace('\\', "/");
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        let mut ignored = false;
        for pattern in &self.patterns {
            match pattern {
                IgnorePattern::Negated(inner)
                    if ignore_pattern_matches(inner, &text, &file_name) =>
                {
                    ignored = false;
                }
                IgnorePattern::Negated(_) => {}
                pattern if ignore_pattern_matches(pattern, &text, &file_name) => {
                    ignored = true;
                }
                _ => {}
            }
        }
        ignored
    }
}

/// 判断单条 ignore pattern 是否命中。
fn ignore_pattern_matches(pattern: &IgnorePattern, text: &str, file_name: &str) -> bool {
    match pattern {
        IgnorePattern::Fragment(fragment) => text.contains(fragment.as_str()),
        IgnorePattern::Prefix(prefix) => text.starts_with(prefix.as_str()),
        IgnorePattern::Suffix(suffix) => text.ends_with(suffix.as_str()),
        IgnorePattern::Glob(glob) => glob_matches(glob, text, file_name),
        IgnorePattern::Negated(inner) => ignore_pattern_matches(inner, text, file_name),
    }
}

/// 简化的 glob 匹配。
///
/// 支持 `*` 匹配任意字符序列，`?` 匹配单字符。
fn glob_matches(pattern: &str, text: &str, file_name: &str) -> bool {
    // 如果模式不含路径分隔符，只匹配文件名
    let target = if pattern.contains('/') {
        text
    } else {
        file_name
    };
    simple_glob_match(pattern, target)
}

/// 简单通配符匹配。
fn simple_glob_match(pattern: &str, text: &str) -> bool {
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let text_chars: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star = None;
    let mut match_index = 0;
    while ti < text_chars.len() {
        if pi < pattern_chars.len()
            && (pattern_chars[pi] == '?' || pattern_chars[pi] == text_chars[ti])
        {
            pi += 1;
            ti += 1;
        } else if pi < pattern_chars.len() && pattern_chars[pi] == '*' {
            star = Some(pi);
            match_index = ti;
            pi += 1;
        } else if let Some(star_index) = star {
            pi = star_index + 1;
            match_index += 1;
            ti = match_index;
        } else {
            return false;
        }
    }
    while pi < pattern_chars.len() && pattern_chars[pi] == '*' {
        pi += 1;
    }
    pi == pattern_chars.len()
}
