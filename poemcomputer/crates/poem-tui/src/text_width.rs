//! 终端显示宽度工具。
//!
//! 所有渲染路径统一走这里，避免 ANSI、组合字符、ZWJ emoji 和 CJK 宽字符
//! 在不同组件里被不同算法测量，导致列错位或旧字符残留。

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 截断文本到指定显示宽度，保留 ANSI 控制序列且不切断 grapheme。
pub fn truncate_display_width(text: &str, width: usize) -> String {
    let mut result = String::new();
    let mut current_width = 0;
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    let grapheme_ranges = grapheme_char_ranges(text);
    let mut range_index = 0usize;

    while index < chars.len() {
        if let Some(sequence_end) = ansi_escape_sequence_end_at_chars(&chars, index) {
            result.extend(chars[index..sequence_end].iter());
            index = sequence_end;
            while range_index < grapheme_ranges.len() && grapheme_ranges[range_index].0 < index {
                range_index += 1;
            }
            continue;
        }

        while range_index < grapheme_ranges.len() && grapheme_ranges[range_index].0 < index {
            range_index += 1;
        }
        let Some((offset, grapheme)) = grapheme_ranges.get(range_index).copied() else {
            break;
        };
        if offset != index {
            break;
        }
        let grapheme_width = display_width_grapheme(grapheme);
        if current_width + grapheme_width > width {
            break;
        }
        result.push_str(grapheme);
        current_width += grapheme_width;
        index += grapheme.chars().count();
        range_index += 1;
    }

    result
}

/// 把纯文本按终端显示宽度折行，返回各行（不含末尾换行）。
///
/// 与 `truncate_display_width` 不同，本函数不丢弃超宽内容，而是把溢出部分
/// 续到下一行。算法按 grapheme 累计宽度：尽量在空格处换行（保留词边界），
/// 当单个词/Token 自身比行宽更长时（如长 URL、JSON 片段）允许硬切，避免
/// 一行内容被永远截断而看不到。`width` 为 0 时退化为按单字符逐字折行。
///
/// 入参应为不含 ANSI 控制序列的纯文本（样式由渲染层在每行重新注入）。
pub fn wrap_display_width(text: &str, width: usize) -> Vec<String> {
    let line_width = width.max(1);
    let graphemes = text_graphemes(text);
    if graphemes.is_empty() {
        return vec![String::new()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;

    let flush = |lines: &mut Vec<String>, current: &mut String, current_width: &mut usize| {
        lines.push(std::mem::take(current));
        *current_width = 0;
    };

    for grapheme in graphemes {
        let is_break_space = grapheme.chars().all(|c| c == ' ');

        // 显式换行符：结束当前行。
        if grapheme == "\n" {
            flush(&mut lines, &mut current, &mut current_width);
            continue;
        }

        let gw = display_width_grapheme(grapheme);

        // 普通空格：仅当当前行已有内容时计入；行首前导空格丢弃以免缩进错位。
        if is_break_space {
            if current_width == 0 {
                continue;
            }
            // 空格本身能放下就缓存到行尾，否则换行。
            if current_width + gw > line_width {
                flush(&mut lines, &mut current, &mut current_width);
            } else {
                current.push_str(grapheme);
                current_width += gw;
            }
            continue;
        }

        // 当前 grapheme 放不进当前行：换行。
        if current_width + gw > line_width && current_width > 0 {
            // 去掉上一行末尾因换行残留的空格。
            while current.ends_with(' ') {
                current.pop();
                current_width = current_width.saturating_sub(1);
            }
            flush(&mut lines, &mut current, &mut current_width);
        }

        current.push_str(grapheme);
        current_width += gw;
    }

    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

/// 把文本拆成 grapheme 列表（无 ANSI 处理；纯文本场景）。
/// Wrap source/output without dropping indentation or spaces at soft breaks.
/// Tabs use fixed four-column stops; CRLF is normalized before measuring cells.
pub fn wrap_source_display_width(text: &str, width: usize) -> Vec<String> {
    let budget = width.max(1);
    let mut rows = Vec::new();
    for logical in text.replace("\r\n", "\n").split('\n') {
        let mut expanded = String::new();
        let mut column = 0;
        for grapheme in logical.graphemes(true) {
            if grapheme == "\t" {
                let spaces = 4 - column % 4;
                expanded.push_str(&" ".repeat(spaces));
                column += spaces;
            } else {
                expanded.push_str(grapheme);
                column += display_width_grapheme(grapheme);
            }
        }
        let mut row = String::new();
        let mut cells = 0;
        for grapheme in expanded.graphemes(true) {
            let size = display_width_grapheme(grapheme);
            if cells + size > budget && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                cells = 0;
            }
            row.push_str(grapheme);
            cells += size;
        }
        rows.push(row);
    }
    rows
}

fn text_graphemes(text: &str) -> Vec<&str> {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).collect()
}

/// 截取指定显示列范围，不切断 grapheme；范围按半开区间处理。
pub fn slice_display_width(text: &str, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    let mut output = String::new();
    let mut column = 0usize;
    for grapheme in text.graphemes(true) {
        let width = display_width_grapheme(grapheme);
        let next = column.saturating_add(width);
        if next > start && column < end {
            output.push_str(grapheme);
        }
        column = next;
        if column >= end {
            break;
        }
    }
    output
}

/// 计算文本的终端显示宽度，ANSI 控制序列按 0 宽处理。
pub fn text_display_width(text: &str) -> usize {
    display_width_between(text, 0, text.chars().count())
}

/// 计算 char 索引区间的终端显示宽度。
pub fn display_width_between(text: &str, start: usize, end: usize) -> usize {
    let mut width = 0usize;
    let mut index = start.min(text.chars().count());
    let grapheme_ranges = grapheme_char_ranges(text);

    while index < end {
        if let Some(sequence_end) = ansi_escape_sequence_end_at(text, index) {
            index = sequence_end.min(end);
            continue;
        }
        let Some((offset, grapheme)) = grapheme_ranges
            .iter()
            .copied()
            .find(|(offset, _)| *offset == index)
        else {
            break;
        };
        let grapheme_end = offset + grapheme.chars().count();
        if grapheme_end > end {
            break;
        }
        width += display_width_grapheme(grapheme);
        index = grapheme_end;
    }

    width
}

pub(crate) fn display_width_grapheme(grapheme: &str) -> usize {
    let mut chars = grapheme.chars();
    let Some(first) = chars.next() else {
        return 0;
    };
    let first_cp = first as u32;

    if (0x1f1e6..=0x1f1ff).contains(&first_cp) {
        let count = 1 + chars.count();
        return if count == 1 { 1 } else { 2 };
    }

    if grapheme.chars().count() == 2 {
        let mut chars = grapheme.chars();
        let first = chars.next().unwrap_or_default() as u32;
        let second = chars.next().unwrap_or_default() as u32;
        if second == 0xfe0f && ((0x30..=0x39).contains(&first) || first == 0x23 || first == 0x2a) {
            return 1;
        }
    }

    let non_zero_width_chars: Vec<char> = grapheme
        .chars()
        .filter(|ch| !is_zero_width_codepoint(*ch as u32))
        .collect();
    if non_zero_width_chars.is_empty() {
        return 0;
    }
    if non_zero_width_chars.len() == 1 {
        return UnicodeWidthChar::width(non_zero_width_chars[0]).unwrap_or(0);
    }

    UnicodeWidthStr::width(grapheme)
}

fn is_zero_width_codepoint(codepoint: u32) -> bool {
    if (0x20..0x7f).contains(&codepoint) {
        return false;
    }
    if (0xa0..0x0300).contains(&codepoint) {
        return codepoint == 0x00ad;
    }

    if codepoint <= 0x1f || (0x7f..=0x9f).contains(&codepoint) {
        return true;
    }

    if (0x200b..=0x200d).contains(&codepoint)
        || codepoint == 0xfeff
        || (0x2060..=0x2064).contains(&codepoint)
    {
        return true;
    }

    if (0xfe00..=0xfe0f).contains(&codepoint) || (0xe0100..=0xe01ef).contains(&codepoint) {
        return true;
    }

    if (0x0300..=0x036f).contains(&codepoint)
        || (0x1ab0..=0x1aff).contains(&codepoint)
        || (0x1dc0..=0x1dff).contains(&codepoint)
        || (0x20d0..=0x20ff).contains(&codepoint)
        || (0xfe20..=0xfe2f).contains(&codepoint)
    {
        return true;
    }

    if (0x0900..=0x0d4f).contains(&codepoint) {
        let offset = codepoint & 0x7f;
        if offset <= 0x03
            || (0x3a..=0x4f).contains(&offset)
            || (0x51..=0x57).contains(&offset)
            || (0x62..=0x63).contains(&offset)
        {
            return true;
        }
    }

    if codepoint == 0x0e31
        || (0x0e34..=0x0e3a).contains(&codepoint)
        || (0x0e47..=0x0e4e).contains(&codepoint)
        || codepoint == 0x0eb1
        || (0x0eb4..=0x0ebc).contains(&codepoint)
        || (0x0ec8..=0x0ecd).contains(&codepoint)
    {
        return true;
    }

    if (0x0600..=0x0605).contains(&codepoint)
        || codepoint == 0x06dd
        || codepoint == 0x070f
        || codepoint == 0x08e2
    {
        return true;
    }

    (0xd800..=0xdfff).contains(&codepoint) || (0xe0000..=0xe007f).contains(&codepoint)
}

pub(crate) fn grapheme_char_ranges(text: &str) -> Vec<(usize, &str)> {
    text.grapheme_indices(true)
        .map(|(byte_offset, grapheme)| (text[..byte_offset].chars().count(), grapheme))
        .collect()
}

fn ansi_escape_sequence_end_at(text: &str, cursor: usize) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    ansi_escape_sequence_end_at_chars(&chars, cursor)
}

pub(crate) fn ansi_escape_sequence_end_at_chars(chars: &[char], cursor: usize) -> Option<usize> {
    let first = *chars.get(cursor)?;
    if first == '\u{9b}' {
        return control_sequence_end(chars, cursor + 1);
    }
    if first == '\u{9d}' {
        return string_sequence_end(chars, cursor + 1);
    }
    if matches!(first, '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}') {
        return string_sequence_end(chars, cursor + 1);
    }

    if first != '\x1b' {
        return None;
    }
    let second = *chars.get(cursor + 1)?;
    match second {
        '[' => control_sequence_end(chars, cursor + 2),
        ']' => string_sequence_end(chars, cursor + 2),
        'P' | 'X' | '^' | '_' => string_sequence_end(chars, cursor + 2),
        '(' | ')' | '*' | '+' | '-' | '.' | '/' => Some((cursor + 3).min(chars.len())),
        '@'..='_' => Some((cursor + 2).min(chars.len())),
        _ => None,
    }
}

fn control_sequence_end(chars: &[char], start: usize) -> Option<usize> {
    for (index, ch) in chars.iter().enumerate().skip(start) {
        if ('@'..='~').contains(ch) {
            return Some(index + 1);
        }
    }
    Some(chars.len())
}

fn string_sequence_end(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start;
    while index < chars.len() {
        if chars[index] == '\u{7}' || chars[index] == '\u{9c}' {
            return Some(index + 1);
        }
        if chars[index] == '\x1b' && chars.get(index + 1) == Some(&'\\') {
            return Some(index + 2);
        }
        index += 1;
    }
    Some(chars.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_display_width_handles_cjk_combining_emoji_and_ansi() {
        assert_eq!(text_display_width("你好ab"), 6);
        assert_eq!(text_display_width("a\u{301}b"), 2);
        assert_eq!(text_display_width("👨‍👩‍👧‍👦x"), 3);
        assert_eq!(text_display_width("red \x1b[31mhot\x1b[0m"), 7);
    }

    #[test]
    fn truncate_display_width_preserves_graphemes_and_ansi() {
        assert_eq!(truncate_display_width("你好ab", 4), "你好");
        assert_eq!(truncate_display_width("a\u{301}b", 1), "a\u{301}");
        assert_eq!(truncate_display_width("👨‍👩‍👧‍👦x", 2), "👨‍👩‍👧‍👦");
        assert_eq!(
            truncate_display_width("red \x1b[31mhot\x1b[0m", 5),
            "red \x1b[31mh"
        );
    }

    #[test]
    fn wrap_display_width_keeps_all_content_within_width() {
        let wrapped = wrap_display_width("hello world this is a long line", 10);
        for line in &wrapped {
            assert!(
                text_display_width(line) <= 10,
                "line {line:?} exceeds width"
            );
        }
        // No content lost (空格在换行点被丢弃，所以不重新插入空格).
        let concatenated: String = wrapped.concat();
        assert!(concatenated.contains("hello"));
        assert!(concatenated.contains("world"));
        assert!(concatenated.contains("long"));
        assert!(concatenated.contains("line"));
    }

    #[test]
    fn wrap_display_width_hard_breaks_overlong_token() {
        // A single token longer than the width must be hard-broken, not truncated.
        let token = "abcdefghijklmnopqrstuvwxyz";
        let wrapped = wrap_display_width(token, 10);
        assert!(wrapped.len() > 1);
        for line in &wrapped {
            assert!(
                text_display_width(line) <= 10,
                "line {line:?} exceeds width"
            );
        }
        let rejoined = wrapped.concat();
        assert_eq!(rejoined, token);
    }

    #[test]
    fn wrap_display_width_handles_cjk_and_newlines() {
        let wrapped = wrap_display_width("你好世界\n第二行", 4);
        // \n splits into two logical groups; CJK chars are width-2 so each group
        // wraps further. Every emitted line must stay within the width budget.
        assert!(wrapped.len() >= 4);
        for line in &wrapped {
            assert!(text_display_width(line) <= 4, "line {line:?} exceeds width");
        }
        // 跨断点没有内容丢失。
        let rejoined: String = wrapped.iter().flat_map(|l| l.chars()).collect();
        assert!(rejoined.contains('你'));
        assert!(rejoined.contains('行'));
    }

    #[test]
    fn slice_display_width_uses_terminal_columns() {
        assert_eq!(slice_display_width("a你b", 1, 3), "你");
        assert_eq!(slice_display_width("👨‍👩‍👧‍👦x", 0, 2), "👨‍👩‍👧‍👦");
        assert_eq!(slice_display_width("a\u{301}b", 0, 1), "a\u{301}");
    }

    #[test]
    fn wrap_display_width_empty_input() {
        assert_eq!(wrap_display_width("", 10), vec!["".to_string()]);
    }
}
