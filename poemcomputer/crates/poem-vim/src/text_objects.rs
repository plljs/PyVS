//! Vim 文本对象查找。
//!
//! 查找文本对象边界（iw, aw, i", a(, 等）。

use crate::motions::{is_vim_punctuation, is_vim_whitespace, is_vim_word_char};
use crate::types::TextObjectRange;

/// 分隔符对。
const PAIRS: &[(char, char, char)] = &[
    ('(', '(', ')'),
    (')', '(', ')'),
    ('b', '(', ')'),
    ('[', '[', ']'),
    (']', '[', ']'),
    ('{', '{', '}'),
    ('}', '{', '}'),
    ('B', '{', '}'),
    ('<', '<', '>'),
    ('>', '<', '>'),
];

/// 查找文本对象。
pub fn find_text_object(
    text: &str,
    offset: usize,
    object_type: char,
    is_inner: bool,
) -> Option<TextObjectRange> {
    if !text.is_char_boundary(offset) {
        return None;
    }
    if object_type == 'w' {
        return find_word_object(text, offset, is_inner, is_vim_word_char);
    }
    if object_type == 'W' {
        return find_word_object(text, offset, is_inner, |ch| !is_vim_whitespace(ch));
    }

    // 引号
    if object_type == '"' || object_type == '\'' || object_type == '`' {
        return find_quote_object(text, offset, object_type, is_inner);
    }

    // 括号
    if let Some((_, open, close)) = PAIRS.iter().find(|(k, _, _)| *k == object_type) {
        return find_bracket_object(text, offset, *open, *close, is_inner);
    }

    None
}

/// 查找单词文本对象。
fn find_word_object(
    text: &str,
    offset: usize,
    is_inner: bool,
    is_word_char: fn(char) -> bool,
) -> Option<TextObjectRange> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.is_empty() {
        return None;
    }

    // 找到 offset 对应的字符索引
    let mut char_idx = chars.len() - 1;
    for (i, (pos, _)) in chars.iter().enumerate() {
        let next_start = chars.get(i + 1).map_or(text.len(), |(p, _)| *p);
        if offset >= *pos && offset < next_start {
            char_idx = i;
            break;
        }
    }

    let ch = chars[char_idx].1;

    let mut start_idx = char_idx;
    let mut end_idx = char_idx;

    if is_word_char(ch) && !is_vim_whitespace(ch) {
        while start_idx > 0
            && is_word_char(chars[start_idx - 1].1)
            && !is_vim_whitespace(chars[start_idx - 1].1)
        {
            start_idx -= 1;
        }
        while end_idx < chars.len()
            && is_word_char(chars[end_idx].1)
            && !is_vim_whitespace(chars[end_idx].1)
        {
            end_idx += 1;
        }
    } else if is_vim_whitespace(ch) {
        while start_idx > 0 && is_vim_whitespace(chars[start_idx - 1].1) {
            start_idx -= 1;
        }
        while end_idx < chars.len() && is_vim_whitespace(chars[end_idx].1) {
            end_idx += 1;
        }
        return Some(TextObjectRange {
            start: chars[start_idx].0,
            end: chars.get(end_idx).map_or(text.len(), |(pos, _)| *pos),
        });
    } else if is_vim_punctuation(ch) {
        while start_idx > 0 && is_vim_punctuation(chars[start_idx - 1].1) {
            start_idx -= 1;
        }
        while end_idx < chars.len() && is_vim_punctuation(chars[end_idx].1) {
            end_idx += 1;
        }
    }

    if !is_inner {
        // 包含周围空白
        if end_idx < chars.len() && is_vim_whitespace(chars[end_idx].1) {
            while end_idx < chars.len() && is_vim_whitespace(chars[end_idx].1) {
                end_idx += 1;
            }
        } else if start_idx > 0 && is_vim_whitespace(chars[start_idx - 1].1) {
            while start_idx > 0 && is_vim_whitespace(chars[start_idx - 1].1) {
                start_idx -= 1;
            }
        }
    }

    Some(TextObjectRange {
        start: chars[start_idx].0,
        end: chars.get(end_idx).map_or(text.len(), |(pos, _)| *pos),
    })
}

/// 查找引号文本对象。
fn find_quote_object(
    text: &str,
    offset: usize,
    quote: char,
    is_inner: bool,
) -> Option<TextObjectRange> {
    let line_start = text[..offset].rfind('\n').map_or(0, |pos| pos + 1);
    let line_end = text[offset..]
        .find('\n')
        .map_or(text.len(), |pos| offset + pos);
    let line = &text[line_start..line_end];
    let pos_in_line = offset - line_start;

    let positions: Vec<usize> = line
        .char_indices()
        .filter(|(_, ch)| *ch == quote)
        .map(|(i, _)| i)
        .collect();

    // 配对引号：0-1, 2-3, 4-5, ...
    let mut i = 0;
    while i + 1 < positions.len() {
        let qs = positions[i];
        let qe = positions[i + 1];
        if qs <= pos_in_line && pos_in_line <= qe {
            return Some(if is_inner {
                TextObjectRange {
                    start: line_start + qs + quote.len_utf8(),
                    end: line_start + qe,
                }
            } else {
                TextObjectRange {
                    start: line_start + qs,
                    end: line_start + qe + quote.len_utf8(),
                }
            });
        }
        i += 2;
    }

    None
}

/// 查找括号文本对象。
fn find_bracket_object(
    text: &str,
    offset: usize,
    open: char,
    close: char,
    is_inner: bool,
) -> Option<TextObjectRange> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let cursor = chars
        .iter()
        .position(|(pos, _)| *pos == offset)
        .unwrap_or(chars.len());

    // 从 offset 向前找 open
    let mut depth = 0i32;
    let mut start = None;
    let mut i = cursor;
    loop {
        if i < chars.len() {
            if chars[i].1 == close && i != cursor {
                depth += 1;
            } else if chars[i].1 == open {
                if depth == 0 {
                    start = Some(i);
                    break;
                }
                depth -= 1;
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }

    let start_idx = start?;

    // 从 start 向后找 close
    depth = 0;
    let mut end = None;
    for (j, &(_, b)) in chars.iter().enumerate().skip(start_idx + 1) {
        if b == open {
            depth += 1;
        } else if b == close {
            if depth == 0 {
                end = Some(j);
                break;
            }
            depth -= 1;
        }
    }

    let end_idx = end?;

    let start_offset = chars[start_idx].0;
    let end_offset = chars[end_idx].0 + close.len_utf8();

    Some(if is_inner {
        TextObjectRange {
            start: start_offset + open.len_utf8(),
            end: chars[end_idx].0,
        }
    } else {
        TextObjectRange {
            start: start_offset,
            end: end_offset,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_word_inner() {
        let text = "hello world";
        let range = find_text_object(text, 0, 'w', true).unwrap();
        assert_eq!(range.start, 0);
        assert_eq!(range.end, 5);
    }

    #[test]
    fn test_find_word_around() {
        let text = "hello world";
        let range = find_text_object(text, 0, 'w', false).unwrap();
        assert_eq!(range.start, 0);
        assert_eq!(range.end, 6); // include space
    }

    #[test]
    fn test_find_quote_inner() {
        let text = "say \"hello\" now";
        let range = find_text_object(text, 6, '"', true).unwrap();
        assert_eq!(range.start, 5); // after first "
        assert_eq!(range.end, 10); // before second "
    }

    #[test]
    fn test_find_quote_around() {
        let text = "say \"hello\" now";
        let range = find_text_object(text, 6, '"', false).unwrap();
        assert_eq!(range.start, 4); // first "
        assert_eq!(range.end, 11); // after second "
    }

    #[test]
    fn test_find_bracket_inner() {
        let text = "foo(bar)";
        let range = find_text_object(text, 4, '(', true).unwrap();
        assert_eq!(range.start, 4);
        assert_eq!(range.end, 7);
    }

    #[test]
    fn test_find_bracket_around() {
        let text = "foo(bar)";
        let range = find_text_object(text, 4, '(', false).unwrap();
        assert_eq!(range.start, 3);
        assert_eq!(range.end, 8);
    }

    #[test]
    fn test_find_brace_inner() {
        let text = "{x: 1}";
        let range = find_text_object(text, 2, '{', true).unwrap();
        assert_eq!(range.start, 1);
        assert_eq!(range.end, 5);
    }

    #[test]
    fn test_find_text_object_none() {
        let text = "hello";
        assert!(find_text_object(text, 0, 'z', true).is_none());
    }
}
