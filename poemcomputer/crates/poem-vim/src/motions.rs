//! Vim 运动函数。
//!
//! 纯函数，将 vim 运动解析为文本中的偏移量。

/// 检查字符是否是 vim 单词字符（字母、数字、下划线）。
pub fn is_vim_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// 检查字符是否是空白。
pub fn is_vim_whitespace(ch: char) -> bool {
    ch.is_whitespace()
}

/// 检查字符是否是标点。
pub fn is_vim_punctuation(ch: char) -> bool {
    !is_vim_word_char(ch) && !is_vim_whitespace(ch)
}

/// 向左移动一个字符。
pub fn motion_h(text: &str, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    // 找到前一个字符边界
    let mut prev = offset - 1;
    while prev > 0 && !text.is_char_boundary(prev) {
        prev -= 1;
    }
    prev
}

/// 向右移动一个字符。
pub fn motion_l(text: &str, offset: usize) -> usize {
    if offset >= text.len() {
        return text.len();
    }
    let mut next = offset + 1;
    while next < text.len() && !text.is_char_boundary(next) {
        next += 1;
    }
    next
}

/// 获取行首偏移量。
pub fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |pos| pos + 1)
}

/// 获取行尾偏移量（不含换行符）。
pub fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |pos| offset + pos)
}

/// 向下移动一行。
pub fn motion_j(text: &str, offset: usize) -> usize {
    let current_line_start = line_start(text, offset);
    let col = text[current_line_start..offset].chars().count();
    let current_line_end = line_end(text, offset);

    if current_line_end >= text.len() {
        return offset; // 已在最后一行
    }

    let next_line_start = current_line_end + 1; // 跳过换行符
    let next_line_end = line_end(text, next_line_start);
    next_line_start + character_column_offset(&text[next_line_start..next_line_end], col)
}

/// 向上移动一行。
pub fn motion_k(text: &str, offset: usize) -> usize {
    let current_line_start = line_start(text, offset);
    if current_line_start == 0 {
        return offset; // 已在第一行
    }

    let col = text[current_line_start..offset].chars().count();
    let prev_line_end = current_line_start - 1; // 前一行的换行符位置
    let prev_line_start = line_start(text, prev_line_end);
    prev_line_start + character_column_offset(&text[prev_line_start..prev_line_end], col)
}

/// Keep a character column across lines, clamping to the last character.
fn character_column_offset(line: &str, column: usize) -> usize {
    line.char_indices()
        .nth(column)
        .or_else(|| line.char_indices().next_back())
        .map_or(0, |(offset, _)| offset)
}

/// 移动到下一个 vim 单词开头。
pub fn motion_w(text: &str, offset: usize) -> usize {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let char_idx = chars.iter().position(|(pos, _)| *pos == offset);
    let idx = match char_idx {
        Some(i) => i,
        None => return text.len(),
    };

    if idx >= chars.len() {
        return text.len();
    }

    let mut i = idx;
    let (_, ch) = chars[i];

    // 跳过当前单词类
    if is_vim_word_char(ch) {
        while i < chars.len() && is_vim_word_char(chars[i].1) {
            i += 1;
        }
    } else if is_vim_punctuation(ch) {
        while i < chars.len() && is_vim_punctuation(chars[i].1) {
            i += 1;
        }
    }

    // 跳过空白
    while i < chars.len() && is_vim_whitespace(chars[i].1) {
        i += 1;
    }

    if i < chars.len() {
        chars[i].0
    } else {
        text.len()
    }
}

/// 移动到上一个 vim 单词开头。
pub fn motion_b(text: &str, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }

    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let char_idx = chars.iter().position(|(pos, _)| *pos == offset);
    let mut i = match char_idx {
        Some(idx) => idx,
        None => chars.len(),
    };

    if i == 0 {
        return 0;
    }

    i -= 1;

    // 跳过空白
    while i > 0 && is_vim_whitespace(chars[i].1) {
        i -= 1;
    }

    if i == 0 && is_vim_whitespace(chars[0].1) {
        return 0;
    }

    // 跳过当前单词类
    let ch = chars[i].1;
    if is_vim_word_char(ch) {
        while i > 0 && is_vim_word_char(chars[i - 1].1) {
            i -= 1;
        }
    } else if is_vim_punctuation(ch) {
        while i > 0 && is_vim_punctuation(chars[i - 1].1) {
            i -= 1;
        }
    }

    chars[i].0
}

/// 移动到当前/下一个单词结尾。
pub fn motion_e(text: &str, offset: usize) -> usize {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let char_idx = chars.iter().position(|(pos, _)| *pos == offset);
    let idx = match char_idx {
        Some(i) => i,
        None => {
            if chars.is_empty() {
                return 0;
            }
            return chars.last().map_or(0, |(pos, _)| *pos);
        }
    };

    if idx >= chars.len().saturating_sub(1) {
        return chars.last().map_or(0, |(pos, _)| *pos);
    }

    let mut i = idx + 1;

    // 跳过空白
    while i < chars.len() && is_vim_whitespace(chars[i].1) {
        i += 1;
    }

    if i >= chars.len() {
        return chars.last().map_or(0, |(pos, _)| *pos);
    }

    // 移动到单词结尾
    let ch = chars[i].1;
    if is_vim_word_char(ch) {
        while i + 1 < chars.len() && is_vim_word_char(chars[i + 1].1) {
            i += 1;
        }
    } else if is_vim_punctuation(ch) {
        while i + 1 < chars.len() && is_vim_punctuation(chars[i + 1].1) {
            i += 1;
        }
    }

    chars[i].0
}

/// 移动到行首第一个非空白字符。
pub fn motion_caret(text: &str, offset: usize) -> usize {
    let start = line_start(text, offset);
    let end = line_end(text, offset);
    text[start..end]
        .char_indices()
        .find(|(_, ch)| !ch.is_whitespace())
        .map_or(start, |(i, _)| start + i)
}

/// 移动到行尾。
pub fn motion_dollar(text: &str, offset: usize) -> usize {
    line_end(text, offset)
}

/// 移动到文件最后一行。
pub fn motion_g(text: &str, _offset: usize) -> usize {
    // G 移动到最后一行开头
    text.rfind('\n').map_or(0, |pos| pos + 1)
}

/// 移动到文件第一行。
pub fn motion_gg(_text: &str, _offset: usize) -> usize {
    0
}

/// 移动到第 N 行。
pub fn motion_go_to_line(text: &str, line: u32) -> usize {
    let mut current_line = 1;
    for (i, ch) in text.char_indices() {
        if current_line == line {
            return i;
        }
        if ch == '\n' {
            current_line += 1;
        }
    }
    text.len()
}

/// 解析运动到目标偏移量。
pub fn resolve_motion(key: &str, text: &str, offset: usize, count: u32) -> usize {
    let mut result = offset;
    for _ in 0..count {
        let start = line_start(text, result);
        let next = match key {
            "h" => motion_h(text, result),
            "l" => motion_l(text, result),
            "j" => motion_j(text, result),
            "k" => motion_k(text, result),
            "w" => motion_w(text, result),
            "b" => motion_b(text, result),
            "e" => motion_e(text, result),
            "0" => start,
            "^" => motion_caret(text, result),
            "$" => motion_dollar(text, result),
            "G" => motion_g(text, result),
            "gg" => motion_gg(text, result),
            _ => result,
        };
        if next == result && key != "G" && key != "gg" {
            break;
        }
        result = next;
    }
    result
}

/// 检查运动是否是包含的（包含目标字符）。
pub fn is_inclusive_motion(key: &str) -> bool {
    matches!(key, "e" | "E" | "$")
}

/// 检查运动是否是逐行的。
pub fn is_linewise_motion(key: &str) -> bool {
    matches!(key, "j" | "k" | "G" | "gg")
}

/// 查找字符（f/F/t/T 动作）。
pub fn find_char(
    text: &str,
    offset: usize,
    ch: char,
    find_type: crate::types::FindType,
    count: u32,
) -> Option<usize> {
    use crate::types::FindType;

    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let idx = chars.iter().position(|(pos, _)| *pos == offset)?;

    let mut found = 0u32;

    match find_type {
        FindType::F => {
            for (i, &(_, c)) in chars.iter().enumerate().skip(idx + 1) {
                if c == ch {
                    found += 1;
                    if found == count {
                        return Some(chars[i].0);
                    }
                }
            }
        }
        FindType::T => {
            for (i, &(_, c)) in chars.iter().enumerate().skip(idx + 1) {
                if c == ch {
                    found += 1;
                    if found == count {
                        // t 停在目标字符之前
                        return if i > 0 {
                            Some(chars[i - 1].0)
                        } else {
                            Some(chars[i].0)
                        };
                    }
                }
            }
        }
        FindType::FBack => {
            if idx == 0 {
                return None;
            }
            for i in (0..idx).rev() {
                if chars[i].1 == ch {
                    found += 1;
                    if found == count {
                        return Some(chars[i].0);
                    }
                }
            }
        }
        FindType::TBack => {
            if idx == 0 {
                return None;
            }
            for i in (0..idx).rev() {
                if chars[i].1 == ch {
                    found += 1;
                    if found == count {
                        // T 停在目标字符之后
                        return if i + 1 < chars.len() {
                            Some(chars[i + 1].0)
                        } else {
                            Some(chars[i].0)
                        };
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_line_start_end() {
        let text = "hello\nworld\nfoo";
        assert_eq!(line_start(text, 0), 0);
        assert_eq!(line_start(text, 3), 0);
        assert_eq!(line_start(text, 6), 6);
        assert_eq!(line_start(text, 12), 12);
        assert_eq!(line_end(text, 0), 5);
        assert_eq!(line_end(text, 6), 11);
    }

    #[test]
    fn test_motion_h_l() {
        let text = "hello";
        assert_eq!(motion_h(text, 0), 0);
        assert_eq!(motion_h(text, 3), 2);
        assert_eq!(motion_l(text, 3), 4);
        assert_eq!(motion_l(text, 5), 5);
    }

    #[test]
    fn test_motion_j_k() {
        let text = "aaa\nbbb\nccc";
        // 在第一行
        assert_eq!(motion_j(text, 1), 5); // col 1 → 第二行 col 1
        // 在第二行
        assert_eq!(motion_j(text, 5), 9); // col 1 → 第三行 col 1
        // 在第三行
        assert_eq!(motion_j(text, 9), 9); // 已在最后一行

        assert_eq!(motion_k(text, 5), 1); // 第二行 → 第一行
        assert_eq!(motion_k(text, 0), 0); // 已在第一行
    }

    #[test]
    fn test_motion_w() {
        let text = "hello world foo";
        assert_eq!(motion_w(text, 0), 6); // → "world"
        assert_eq!(motion_w(text, 6), 12); // → "foo"
        assert_eq!(motion_w(text, 12), 15); // → end
    }

    #[test]
    fn test_motion_b() {
        let text = "hello world foo";
        assert_eq!(motion_b(text, 15), 12); // → "foo"
        assert_eq!(motion_b(text, 12), 6); // → "world"
        assert_eq!(motion_b(text, 6), 0); // → "hello"
    }

    #[test]
    fn test_motion_e() {
        let text = "hello world";
        assert_eq!(motion_e(text, 0), 4); // → "o" in hello
        assert_eq!(motion_e(text, 4), 10); // → "d" in world
    }

    #[test]
    fn test_motion_caret() {
        let text = "  hello";
        assert_eq!(motion_caret(text, 0), 2);
        assert_eq!(motion_caret(text, 5), 2);
    }

    #[test]
    fn test_motion_dollar() {
        let text = "hello\nworld";
        assert_eq!(motion_dollar(text, 0), 5);
        assert_eq!(motion_dollar(text, 6), 11);
    }

    #[test]
    fn test_resolve_motion() {
        let text = "aaa bbb ccc";
        assert_eq!(resolve_motion("w", text, 0, 1), 4);
        assert_eq!(resolve_motion("w", text, 0, 2), 8);
    }

    #[test]
    fn test_find_char_forward() {
        use crate::types::FindType;
        let text = "hello world";
        assert_eq!(find_char(text, 0, 'o', FindType::F, 1), Some(4));
        assert_eq!(find_char(text, 0, 'o', FindType::F, 2), Some(7));
    }

    #[test]
    fn test_inclusive_linewise() {
        assert!(is_inclusive_motion("e"));
        assert!(is_inclusive_motion("$"));
        assert!(!is_inclusive_motion("w"));
        assert!(is_linewise_motion("j"));
        assert!(is_linewise_motion("G"));
        assert!(!is_linewise_motion("w"));
    }
}
