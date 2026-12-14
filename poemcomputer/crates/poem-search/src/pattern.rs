//! PoemAI 搜索工具模块。
//!
//! 提供Glob和Grep搜索功能。
//!
//! 文件名称：pattern.rs
//! 作者：JensenLi
//! 时间：2026/6

/// 搜索模式类型。
///
use regex::Regex;

/// 当前支持字面量、大小写无关字面量、真实正则和轻量正则形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchPatternKind {
    /// 字面量匹配。
    Literal,
    /// 大小写无关字面量匹配。
    CaseInsensitiveLiteral,
    /// 真实正则匹配。
    Regex,
    /// 轻量正则匹配，支持 `^`、`$`、`.` 和 `.*`。
    RegexLike,
}

/// 搜索模式。
///
/// 该结构把查询文本和匹配语义绑定，供 grep 和后续搜索工具复用。
#[derive(Debug, Clone)]
pub struct SearchPattern {
    /// 原始模式文本。
    pub text: String,
    /// 模式类型。
    pub kind: SearchPatternKind,
    /// 已编译正则。
    compiled: Option<Regex>,
}

impl SearchPattern {
    /// 创建字面量模式。
    ///
    /// `text` 是查询文本；返回值区分大小写。
    pub fn literal(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: SearchPatternKind::Literal,
            compiled: None,
        }
    }

    /// 创建大小写无关字面量模式。
    ///
    /// `text` 是查询文本；返回值匹配时会转换为小写。
    pub fn case_insensitive(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: SearchPatternKind::CaseInsensitiveLiteral,
            compiled: None,
        }
    }

    /// 创建真实正则模式。
    ///
    /// `text` 是正则表达式；`case_insensitive` 控制 `-i` 语义；
    /// `dot_matches_new_line` 控制 TS/ripgrep multiline dotall 语义。
    pub fn regex(
        text: impl Into<String>,
        case_insensitive: bool,
        dot_matches_new_line: bool,
    ) -> Result<Self, String> {
        let text = text.into();
        // A common model-generated never-match sentinel. Rust regex excludes
        // look-around, but the equivalent contradiction needs no backtracking.
        let compiled_text = if text == "(?!)" { r"\b\B" } else { &text };
        let compiled = regex::RegexBuilder::new(compiled_text)
            .case_insensitive(case_insensitive)
            .dot_matches_new_line(dot_matches_new_line)
            .build()
            .map_err(|error| format!("{error}; Grep uses Rust regex syntax; look-around and backreferences are unsupported. Use a simpler expression or a literal search."))?;
        Ok(Self {
            text,
            kind: SearchPatternKind::Regex,
            compiled: Some(compiled),
        })
    }

    /// 创建轻量正则模式。
    ///
    /// `text` 支持 `^`、`$`、`.` 和 `.*`，不依赖外部 regex crate。
    pub fn regex_like(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            kind: SearchPatternKind::RegexLike,
            compiled: None,
        }
    }

    /// 判断一行文本是否命中。
    ///
    /// `line` 是候选行；返回值表示模式是否匹配。
    pub fn is_match(&self, line: &str) -> bool {
        match self.kind {
            SearchPatternKind::Literal => line.contains(&self.text),
            SearchPatternKind::CaseInsensitiveLiteral => {
                line.to_lowercase().contains(&self.text.to_lowercase())
            }
            SearchPatternKind::Regex => self
                .compiled
                .as_ref()
                .is_some_and(|compiled| compiled.is_match(line)),
            SearchPatternKind::RegexLike => regex_like_match(&self.text, line),
        }
    }

    /// 返回文本中所有匹配起点。
    ///
    /// `text` 是候选文本；返回值用于 multiline content/count 模式定位行号。
    pub fn match_starts(&self, text: &str) -> Vec<usize> {
        match self.kind {
            SearchPatternKind::Literal => text
                .match_indices(&self.text)
                .map(|(index, _)| index)
                .collect(),
            SearchPatternKind::CaseInsensitiveLiteral => {
                // Lowercasing can expand a character (e.g. İ), so offsets in
                // the transformed string must be mapped back to the original.
                let mut lowered = String::new();
                let mut original_offsets = Vec::new();
                for (index, character) in text.char_indices() {
                    for lower in character.to_lowercase() {
                        original_offsets.extend(std::iter::repeat_n(index, lower.len_utf8()));
                        lowered.push(lower);
                    }
                }
                let needle = self.text.to_lowercase();
                let mut starts: Vec<usize> = lowered
                    .match_indices(&needle)
                    .map(|(index, _)| original_offsets.get(index).copied().unwrap_or(text.len()))
                    .collect();
                starts.dedup();
                starts
            }
            SearchPatternKind::Regex => self
                .compiled
                .as_ref()
                .map(|compiled| compiled.find_iter(text).map(|item| item.start()).collect())
                .unwrap_or_default(),
            SearchPatternKind::RegexLike => {
                if regex_like_match(&self.text, text) {
                    vec![0]
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// 判断模式是否为空。
    ///
    /// 返回值用于输入校验。
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// 执行轻量正则匹配。
///
/// `pattern` 是简化正则；`line` 是候选行。
/// 实现覆盖本阶段常用 `^`、`$`、`.` 和 `.*`，复杂正则留给后续步骤接入正式引擎。
pub fn regex_like_match(pattern: &str, line: &str) -> bool {
    let anchored_start = pattern.starts_with('^');
    let anchored_end = pattern.ends_with('$') && !pattern.ends_with("\\$");
    let mut body = pattern
        .trim_start_matches('^')
        .trim_end_matches('$')
        .to_string();
    body = body.replace("\\.", "\u{0}");
    let parts: Vec<String> = body
        .split(".*")
        .map(|part| part.replace('.', "?").replace('\u{0}', "."))
        .collect();
    if parts.is_empty() {
        return true;
    }
    let mut position = 0usize;
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        let Some(found) = find_part(&line[position..], part) else {
            return false;
        };
        if anchored_start && index == 0 && found != 0 {
            return false;
        }
        position += found + part.chars().count();
    }
    if anchored_end && let Some(last) = parts.iter().rev().find(|part| !part.is_empty()) {
        return line.ends_with(&last.replace('?', ""));
    }
    true
}

/// 查找带 `?` 单字符通配的片段。
fn find_part(line: &str, part: &str) -> Option<usize> {
    let line_chars: Vec<char> = line.chars().collect();
    let part_chars: Vec<char> = part.chars().collect();
    if part_chars.len() > line_chars.len() {
        return None;
    }
    (0..=line_chars.len() - part_chars.len()).find(|&start| {
        part_chars
            .iter()
            .enumerate()
            .all(|(offset, expected)| *expected == '?' || *expected == line_chars[start + offset])
    })
}

#[cfg(test)]
mod tests {
    use super::SearchPattern;

    /// 校验轻量正则覆盖锚点和任意片段。
    #[test]
    fn regex_like_matches_common_shapes() {
        assert!(SearchPattern::regex_like("^hello.*ai$").is_match("hello poem ai"));
        assert!(SearchPattern::regex_like("p.em").is_match("poem"));
        assert!(!SearchPattern::regex_like("^ai").is_match("poem ai"));
    }
}

#[cfg(test)]
mod reported_regex_regressions {
    use super::SearchPattern;
    #[test]
    fn never_match_sentinel_has_no_matches_including_empty_and_unicode() {
        let pattern = SearchPattern::regex("(?!)", false, false).unwrap();
        for text in ["", "hello", "中文", "line1\nline2"] {
            assert!(!pattern.is_match(text));
            assert!(pattern.match_starts(text).is_empty());
        }
    }
    #[test]
    fn unsupported_lookaround_has_actionable_error() {
        assert!(
            SearchPattern::regex("foo(?=bar)", false, false)
                .unwrap_err()
                .contains("Rust regex")
        );
    }
}
