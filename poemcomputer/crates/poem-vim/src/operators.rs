//! Vim 操作符函数。
//!
//! 纯函数，执行 vim 操作符（删除、更改、复制等）。

use crate::motions::{
    find_char, is_inclusive_motion, is_linewise_motion, is_vim_word_char, line_start,
    resolve_motion,
};
use crate::text_objects::find_text_object;
use crate::types::*;

/// 获取文本中某个偏移量之后下一个字符的偏移量。
fn next_char_offset(text: &str, offset: usize) -> usize {
    text[offset..]
        .chars()
        .next()
        .map_or(text.len(), |ch| offset + ch.len_utf8())
}

/// A normal-mode cursor must point to a character, even after deleting EOF.
fn normal_cursor_offset(text: &str, offset: usize) -> usize {
    let last = text.char_indices().next_back().map_or(0, |(pos, _)| pos);
    let mut offset = offset.min(last);
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// 操作符上下文。
pub struct OperatorContext<'a> {
    pub text: &'a str,
    pub offset: usize,
}

/// 操作符结果。
pub struct OperatorOutput {
    pub text: String,
    pub offset: usize,
    pub register_content: String,
    pub register_is_linewise: bool,
    pub enter_insert: bool,
    pub recorded_change: RecordedChange,
}

/// 获取操作符范围。
fn get_operator_range(
    cursor_offset: usize,
    target_offset: usize,
    motion: &str,
    op: Operator,
    count: u32,
    text: &str,
) -> (usize, usize, bool) {
    let mut from = cursor_offset.min(target_offset);
    let mut to = cursor_offset.max(target_offset);
    let mut linewise = false;

    // cw/cW 特殊处理：改到单词结尾而非下一个单词开头
    if op == Operator::Change
        && (motion == "w" || motion == "W")
        && text[cursor_offset..]
            .chars()
            .next()
            .is_some_and(|ch| !ch.is_whitespace())
    {
        let mut word_offset = cursor_offset;
        for _ in 0..count.saturating_sub(1) {
            word_offset = resolve_motion(motion, text, word_offset, 1);
        }
        // cw includes the current word even when the cursor is already on its
        // last character; e alone would advance to the following word.
        let first = text[word_offset..].chars().next();
        let word_end = text[word_offset..]
            .char_indices()
            .take_while(|(_, ch)| {
                !ch.is_whitespace()
                    && (motion == "W"
                        || first
                            .is_some_and(|first| is_vim_word_char(first) == is_vim_word_char(*ch)))
            })
            .last()
            .map_or(word_offset, |(pos, _)| word_offset + pos);
        to = next_char_offset(text, word_end);
    } else if is_linewise_motion(motion) {
        linewise = true;
        let next_newline = text[to..].find('\n');
        match next_newline {
            Some(pos) => to = to + pos + 1,
            None => {
                to = text.len();
                if from > 0 && text.as_bytes()[from - 1] == b'\n' {
                    from -= 1;
                }
            }
        }
    } else if is_inclusive_motion(motion) && cursor_offset <= target_offset {
        // 包含运动包含目标字符
        to = next_char_offset(text, to);
    }

    (from, to, linewise)
}

/// 应用操作符到范围。
fn apply_operator(
    op: Operator,
    from: usize,
    to: usize,
    text: &str,
    linewise: bool,
) -> OperatorOutput {
    let content = &text[from..to];
    let content_str = if linewise && !content.ends_with('\n') {
        format!("{content}\n")
    } else {
        content.to_string()
    };

    match op {
        Operator::Yank => OperatorOutput {
            text: text.to_string(),
            offset: from,
            register_content: content_str,
            register_is_linewise: linewise,
            enter_insert: false,
            recorded_change: RecordedChange::Operator {
                op,
                motion: String::new(),
                count: 1,
            },
        },
        Operator::Delete => {
            let new_text = format!("{}{}", &text[..from], &text[to..]);
            OperatorOutput {
                offset: normal_cursor_offset(&new_text, from),
                text: new_text,
                register_content: content_str,
                register_is_linewise: linewise,
                enter_insert: false,
                recorded_change: RecordedChange::Operator {
                    op,
                    motion: String::new(),
                    count: 1,
                },
            }
        }
        Operator::Change => {
            let new_text = format!("{}{}", &text[..from], &text[to..]);
            OperatorOutput {
                offset: from,
                text: new_text,
                register_content: content_str,
                register_is_linewise: linewise,
                enter_insert: true,
                recorded_change: RecordedChange::Operator {
                    op,
                    motion: String::new(),
                    count: 1,
                },
            }
        }
    }
}

/// 用简单运动执行操作符。
pub fn execute_operator_motion(
    op: Operator,
    motion: &str,
    count: u32,
    ctx: &OperatorContext,
) -> Option<OperatorOutput> {
    if count == 0 || ctx.text.is_empty() {
        return None;
    }
    let target = resolve_motion(motion, ctx.text, ctx.offset, count);
    if target == ctx.offset
        && !is_inclusive_motion(motion)
        && !(op == Operator::Change && matches!(motion, "w" | "W"))
    {
        return None;
    }

    let (from, to, linewise) = get_operator_range(ctx.offset, target, motion, op, count, ctx.text);
    let mut output = apply_operator(op, from, to, ctx.text, linewise);
    output.recorded_change = RecordedChange::Operator {
        op,
        motion: motion.to_string(),
        count,
    };
    Some(output)
}

/// 用查找运动执行操作符。
pub fn execute_operator_find(
    op: Operator,
    find_type: FindType,
    ch: char,
    count: u32,
    ctx: &OperatorContext,
) -> Option<OperatorOutput> {
    let target = find_char(ctx.text, ctx.offset, ch, find_type, count)?;
    let from = ctx.offset.min(target);
    let max_offset = ctx.offset.max(target);
    // 查找运动都是包含的
    let to = next_char_offset(ctx.text, max_offset);

    let mut output = apply_operator(op, from, to, ctx.text, false);
    output.recorded_change = RecordedChange::OperatorFind {
        op,
        find: find_type,
        char: ch.to_string(),
        count,
    };
    Some(output)
}

/// 用文本对象执行操作符。
pub fn execute_operator_text_obj(
    op: Operator,
    scope: TextObjScope,
    obj_type: char,
    count: u32,
    ctx: &OperatorContext,
) -> Option<OperatorOutput> {
    let is_inner = scope == TextObjScope::Inner;
    let range = find_text_object(ctx.text, ctx.offset, obj_type, is_inner)?;
    let mut output = apply_operator(op, range.start, range.end, ctx.text, false);
    output.recorded_change = RecordedChange::OperatorTextObj {
        op,
        obj_type: obj_type.to_string(),
        scope,
        count,
    };
    Some(output)
}

/// 执行行操作（dd, cc, yy）。
pub fn execute_line_op(op: Operator, count: u32, ctx: &OperatorContext) -> Option<OperatorOutput> {
    let text = ctx.text;
    let lines: Vec<&str> = text.split('\n').collect();
    let current_line = text[..ctx.offset].matches('\n').count();
    let lines_to_affect = count.min((lines.len() - current_line) as u32) as usize;
    let line_start_offset = line_start(text, ctx.offset);

    let mut line_end_offset = line_start_offset;
    for _ in 0..lines_to_affect {
        match text[line_end_offset..].find('\n') {
            Some(pos) => line_end_offset += pos + 1,
            None => {
                line_end_offset = text.len();
                break;
            }
        }
    }

    let content = &text[line_start_offset..line_end_offset];
    let content_str = if content.ends_with('\n') {
        content.to_string()
    } else {
        format!("{content}\n")
    };

    match op {
        Operator::Yank => Some(OperatorOutput {
            text: text.to_string(),
            offset: line_start_offset,
            register_content: content_str,
            register_is_linewise: true,
            enter_insert: false,
            recorded_change: RecordedChange::Operator {
                op,
                motion: op.key().to_string(),
                count,
            },
        }),
        Operator::Delete => {
            let mut delete_start = line_start_offset;
            let delete_end = line_end_offset;

            if delete_end == text.len()
                && delete_start > 0
                && text.as_bytes()[delete_start - 1] == b'\n'
            {
                delete_start -= 1;
            }

            let new_text = format!("{}{}", &text[..delete_start], &text[delete_end..]);
            Some(OperatorOutput {
                offset: normal_cursor_offset(&new_text, delete_start),
                text: if new_text.is_empty() {
                    String::new()
                } else {
                    new_text
                },
                register_content: content_str,
                register_is_linewise: true,
                enter_insert: false,
                recorded_change: RecordedChange::Operator {
                    op,
                    motion: op.key().to_string(),
                    count,
                },
            })
        }
        Operator::Change => {
            if lines.len() == 1 {
                Some(OperatorOutput {
                    offset: 0,
                    text: String::new(),
                    register_content: content_str,
                    register_is_linewise: true,
                    enter_insert: true,
                    recorded_change: RecordedChange::Operator {
                        op,
                        motion: op.key().to_string(),
                        count,
                    },
                })
            } else {
                let before: Vec<&str> = lines[..current_line].to_vec();
                let after: Vec<&str> = lines[current_line + lines_to_affect..].to_vec();
                let new_lines: Vec<&str> = [before.as_slice(), &[""], after.as_slice()].concat();
                let new_text = new_lines.join("\n");
                Some(OperatorOutput {
                    offset: line_start_offset,
                    text: new_text,
                    register_content: content_str,
                    register_is_linewise: true,
                    enter_insert: true,
                    recorded_change: RecordedChange::Operator {
                        op,
                        motion: op.key().to_string(),
                        count,
                    },
                })
            }
        }
    }
}

/// 执行 x 命令（删除字符）。
pub fn execute_x(count: u32, ctx: &OperatorContext) -> Option<OperatorOutput> {
    if ctx.offset >= ctx.text.len() {
        return None;
    }

    let mut end = ctx.offset;
    for _ in 0..count {
        if end >= ctx.text.len() {
            break;
        }
        end = next_char_offset(ctx.text, end);
    }

    let deleted = &ctx.text[ctx.offset..end];
    let new_text = format!("{}{}", &ctx.text[..ctx.offset], &ctx.text[end..]);
    Some(OperatorOutput {
        offset: normal_cursor_offset(&new_text, ctx.offset),
        text: new_text,
        register_content: deleted.to_string(),
        register_is_linewise: false,
        enter_insert: false,
        recorded_change: RecordedChange::X { count },
    })
}

/// 执行 r 命令（替换字符）。
pub fn execute_replace(ch: char, count: u32, ctx: &OperatorContext) -> Option<OperatorOutput> {
    let mut offset = ctx.offset;
    let mut new_text = ctx.text.to_string();

    for _ in 0..count {
        if offset >= new_text.len() {
            break;
        }
        let grapheme_len = new_text[offset..]
            .chars()
            .next()
            .map_or(1, |c| c.len_utf8());
        new_text = format!(
            "{}{}{}",
            &new_text[..offset],
            ch,
            &new_text[offset + grapheme_len..]
        );
        offset += ch.len_utf8();
    }

    Some(OperatorOutput {
        offset: offset.saturating_sub(ch.len_utf8()),
        text: new_text,
        register_content: String::new(),
        register_is_linewise: false,
        enter_insert: false,
        recorded_change: RecordedChange::Replace {
            char: ch.to_string(),
            count,
        },
    })
}

/// 执行 ~ 命令（切换大小写）。
pub fn execute_toggle_case(count: u32, ctx: &OperatorContext) -> Option<OperatorOutput> {
    if ctx.offset >= ctx.text.len() {
        return None;
    }

    let mut result = String::with_capacity(ctx.text.len());
    let mut toggled = 0u32;
    let mut past_start = false;
    let mut final_offset = ctx.offset;

    for (byte_pos, ch) in ctx.text.char_indices() {
        if byte_pos >= ctx.offset {
            past_start = true;
        }
        if past_start && toggled < count {
            let toggled_ch = if ch.is_uppercase() {
                ch.to_lowercase().next().unwrap_or(ch)
            } else {
                ch.to_uppercase().next().unwrap_or(ch)
            };
            result.push(toggled_ch);
            toggled += 1;
            final_offset = byte_pos + toggled_ch.len_utf8();
        } else {
            result.push(ch);
        }
    }

    Some(OperatorOutput {
        offset: final_offset,
        text: result,
        register_content: String::new(),
        register_is_linewise: false,
        enter_insert: false,
        recorded_change: RecordedChange::ToggleCase { count },
    })
}

/// 执行 J 命令（连接行）。
pub fn execute_join(count: u32, ctx: &OperatorContext) -> Option<OperatorOutput> {
    let text = ctx.text;
    let lines: Vec<&str> = text.split('\n').collect();
    let current_line = text[..ctx.offset].matches('\n').count();

    if current_line >= lines.len() - 1 {
        return None;
    }

    let lines_to_join = count.min((lines.len() - current_line - 1) as u32) as usize;
    let mut joined_line = lines[current_line].to_string();
    let cursor_pos = joined_line.len();

    for i in 1..=lines_to_join {
        let next_line = lines.get(current_line + i).unwrap_or(&"").trim_start();
        if !next_line.is_empty() {
            if !joined_line.ends_with(' ') && !joined_line.is_empty() {
                joined_line.push(' ');
            }
            joined_line.push_str(next_line);
        }
    }

    let mut new_lines: Vec<String> = lines[..current_line]
        .iter()
        .map(|s| s.to_string())
        .collect();
    new_lines.push(joined_line);
    new_lines.extend(
        lines[current_line + lines_to_join + 1..]
            .iter()
            .map(|s| s.to_string()),
    );

    let new_text = new_lines.join("\n");
    let line_start_offset =
        new_lines[..current_line].join("\n").len() + if current_line > 0 { 1 } else { 0 };

    Some(OperatorOutput {
        offset: line_start_offset + cursor_pos,
        text: new_text,
        register_content: String::new(),
        register_is_linewise: false,
        enter_insert: false,
        recorded_change: RecordedChange::Join { count },
    })
}

/// 执行粘贴（p/P 命令）。
pub fn execute_paste(
    after: bool,
    count: u32,
    register: &str,
    _register_is_linewise: bool,
    ctx: &OperatorContext,
) -> Option<OperatorOutput> {
    if register.is_empty() {
        return None;
    }

    let is_linewise = register.ends_with('\n');
    let content = if is_linewise {
        &register[..register.len() - 1]
    } else {
        register
    };

    if is_linewise {
        let text = ctx.text;
        let lines: Vec<&str> = text.split('\n').collect();
        let current_line = text[..ctx.offset].matches('\n').count();
        let insert_line = if after {
            current_line + 1
        } else {
            current_line
        };
        let content_lines: Vec<&str> = content.split('\n').collect();
        let mut repeated_lines: Vec<&str> = Vec::new();
        for _ in 0..count {
            repeated_lines.extend(content_lines.iter());
        }

        let mut new_lines: Vec<&str> = lines[..insert_line].to_vec();
        new_lines.extend(repeated_lines);
        new_lines.extend(lines[insert_line..].iter());

        let new_text = new_lines.join("\n");
        let offset =
            new_lines[..insert_line].join("\n").len() + if insert_line > 0 { 1 } else { 0 };

        Some(OperatorOutput {
            offset,
            text: new_text,
            register_content: register.to_string(),
            register_is_linewise: false,
            enter_insert: false,
            recorded_change: RecordedChange::Insert {
                text: register.to_string(),
            },
        })
    } else {
        let text_to_insert = content.repeat(count as usize);
        let insert_point = if after && ctx.offset < ctx.text.len() {
            next_char_offset(ctx.text, ctx.offset)
        } else {
            ctx.offset
        };

        let new_text = format!(
            "{}{}{}",
            &ctx.text[..insert_point],
            text_to_insert,
            &ctx.text[insert_point..]
        );
        let new_offset = insert_point
            + text_to_insert
                .char_indices()
                .next_back()
                .map_or(0, |(pos, _)| pos);

        Some(OperatorOutput {
            offset: insert_point.max(new_offset),
            text: new_text,
            register_content: register.to_string(),
            register_is_linewise: false,
            enter_insert: false,
            recorded_change: RecordedChange::Insert {
                text: register.to_string(),
            },
        })
    }
}

/// 执行缩进（>> / <<）。
pub fn execute_indent(dir: IndentDir, count: u32, ctx: &OperatorContext) -> Option<OperatorOutput> {
    let text = ctx.text;
    let lines: Vec<String> = text.split('\n').map(String::from).collect();
    let current_line = text[..ctx.offset].matches('\n').count();
    let lines_to_affect = count.min((lines.len() - current_line) as u32) as usize;
    let indent = "  ";

    let mut new_lines = lines.clone();
    for i in 0..lines_to_affect {
        let line_idx = current_line + i;
        let line = &new_lines[line_idx];

        match dir {
            IndentDir::Right => {
                new_lines[line_idx] = format!("{indent}{line}");
            }
            IndentDir::Left => {
                if let Some(stripped) = line.strip_prefix(indent) {
                    new_lines[line_idx] = stripped.to_string();
                } else if let Some(stripped) = line.strip_prefix('\t') {
                    new_lines[line_idx] = stripped.to_string();
                } else {
                    let trimmed = line.trim_start();
                    let removed = line.len() - trimmed.len();
                    let to_remove = removed.min(indent.len());
                    new_lines[line_idx] = line[to_remove..].to_string();
                }
            }
        }
    }

    let new_text = new_lines.join("\n");
    let current_line_text = &new_lines[current_line];
    let first_non_blank = current_line_text.len() - current_line_text.trim_start().len();
    let line_start_offset =
        new_lines[..current_line].join("\n").len() + if current_line > 0 { 1 } else { 0 };

    Some(OperatorOutput {
        offset: line_start_offset + first_non_blank,
        text: new_text,
        register_content: String::new(),
        register_is_linewise: false,
        enter_insert: false,
        recorded_change: RecordedChange::Indent { dir, count },
    })
}

/// 执行 o/O 命令（开行）。
pub fn execute_open_line(direction: OpenLineDir, ctx: &OperatorContext) -> Option<OperatorOutput> {
    let text = ctx.text;
    let lines: Vec<&str> = text.split('\n').collect();
    let current_line = text[..ctx.offset].matches('\n').count();

    let insert_line = match direction {
        OpenLineDir::Below => current_line + 1,
        OpenLineDir::Above => current_line,
    };

    let mut new_lines: Vec<String> = lines[..insert_line].iter().map(|s| s.to_string()).collect();
    new_lines.push(String::new());
    new_lines.extend(lines[insert_line..].iter().map(|s| s.to_string()));

    let new_text = new_lines.join("\n");
    let offset = new_lines[..insert_line].join("\n").len() + if insert_line > 0 { 1 } else { 0 };

    Some(OperatorOutput {
        offset,
        text: new_text,
        register_content: String::new(),
        register_is_linewise: false,
        enter_insert: true,
        recorded_change: RecordedChange::OpenLine { direction },
    })
}

/// 执行 dG（删除到文件末尾）。
pub fn execute_operator_g(
    op: Operator,
    count: u32,
    ctx: &OperatorContext,
) -> Option<OperatorOutput> {
    let target = if count == 1 {
        // 到文件末尾
        ctx.text.len()
    } else {
        // 到第 N 行
        let mut line = 1u32;
        let mut pos = 0;
        for (i, ch) in ctx.text.char_indices() {
            if line == count {
                pos = i;
                break;
            }
            if ch == '\n' {
                line += 1;
            }
            pos = ctx.text.len();
        }
        pos
    };

    if target == ctx.offset {
        return None;
    }

    let (from, to, linewise) = get_operator_range(ctx.offset, target, "G", op, count, ctx.text);
    let mut output = apply_operator(op, from, to, ctx.text, linewise);
    output.recorded_change = RecordedChange::Operator {
        op,
        motion: "G".to_string(),
        count,
    };
    Some(output)
}

/// 执行 dgg（删除到文件开头）。
pub fn execute_operator_gg(
    op: Operator,
    count: u32,
    ctx: &OperatorContext,
) -> Option<OperatorOutput> {
    let target = if count == 1 {
        0
    } else {
        let mut line = 1u32;
        for (i, ch) in ctx.text.char_indices() {
            if line == count {
                return Some({
                    let (from, to, linewise) =
                        get_operator_range(ctx.offset, i, "gg", op, count, ctx.text);
                    let mut output = apply_operator(op, from, to, ctx.text, linewise);
                    output.recorded_change = RecordedChange::Operator {
                        op,
                        motion: "gg".to_string(),
                        count,
                    };
                    output
                });
            }
            if ch == '\n' {
                line += 1;
            }
        }
        0
    };

    if target == ctx.offset {
        return None;
    }

    let (from, to, linewise) = get_operator_range(ctx.offset, target, "gg", op, count, ctx.text);
    let mut output = apply_operator(op, from, to, ctx.text, linewise);
    output.recorded_change = RecordedChange::Operator {
        op,
        motion: "gg".to_string(),
        count,
    };
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(text: &str, offset: usize) -> OperatorContext<'_> {
        OperatorContext { text, offset }
    }

    #[test]
    fn test_delete_word() {
        let c = ctx("hello world", 0);
        let result = execute_operator_motion(Operator::Delete, "w", 1, &c).unwrap();
        assert_eq!(result.text, "world");
        assert_eq!(result.offset, 0);
    }

    #[test]
    fn test_yank_word() {
        let c = ctx("hello world", 0);
        let result = execute_operator_motion(Operator::Yank, "w", 1, &c).unwrap();
        assert_eq!(result.text, "hello world"); // unchanged
        assert_eq!(result.register_content, "hello ");
    }

    #[test]
    fn test_change_word() {
        // cw changes to end of word (like ce), not start of next word
        let c = ctx("hello world", 0);
        let result = execute_operator_motion(Operator::Change, "w", 1, &c).unwrap();
        assert!(result.enter_insert);
        assert_eq!(result.text, " world");
    }

    #[test]
    fn test_delete_line() {
        let c = ctx("aaa\nbbb\nccc", 4);
        let result = execute_line_op(Operator::Delete, 1, &c).unwrap();
        assert_eq!(result.text, "aaa\nccc");
        assert!(result.register_is_linewise);
    }

    #[test]
    fn test_yank_line() {
        let c = ctx("aaa\nbbb\nccc", 4);
        let result = execute_line_op(Operator::Yank, 1, &c).unwrap();
        assert_eq!(result.text, "aaa\nbbb\nccc");
        assert_eq!(result.register_content, "bbb\n");
    }

    #[test]
    fn test_x_delete_char() {
        let c = ctx("hello", 0);
        let result = execute_x(1, &c).unwrap();
        assert_eq!(result.text, "ello");
        assert_eq!(result.register_content, "h");
    }

    #[test]
    fn test_replace_char() {
        let c = ctx("hello", 0);
        let result = execute_replace('x', 2, &c).unwrap();
        assert_eq!(result.text, "xxllo");
    }

    #[test]
    fn test_toggle_case() {
        let c = ctx("Hello", 0);
        let result = execute_toggle_case(2, &c).unwrap();
        assert_eq!(result.text, "hEllo");
        assert_eq!(result.offset, 2);
    }

    #[test]
    fn test_join_lines() {
        let c = ctx("hello\nworld", 0);
        let result = execute_join(1, &c).unwrap();
        assert_eq!(result.text, "hello world");
    }

    #[test]
    fn test_paste_after() {
        let c = ctx("hello", 2);
        let result = execute_paste(true, 1, "XX", false, &c).unwrap();
        assert_eq!(result.text, "helXXlo");
    }

    #[test]
    fn test_indent_right() {
        let c = ctx("hello", 0);
        let result = execute_indent(IndentDir::Right, 1, &c).unwrap();
        assert_eq!(result.text, "  hello");
    }

    #[test]
    fn test_open_line_below() {
        let c = ctx("aaa\nhello", 7);
        let result = execute_open_line(OpenLineDir::Below, &c).unwrap();
        assert_eq!(result.text, "aaa\nhello\n");
        assert!(result.enter_insert);
    }

    #[test]
    fn test_text_obj_delete() {
        let c = ctx("foo(bar)", 4);
        let result =
            execute_operator_text_obj(Operator::Delete, TextObjScope::Inner, '(', 1, &c).unwrap();
        assert_eq!(result.text, "foo()");
    }
}
