//! 字符串工具函数。
//!
//! 本模块对齐 TS 字符串工具，提供字符串操作工具。

/// 将字符串截断到指定长度。
pub fn truncate(s: &str, max_len: usize) -> &str {
    if s.len() <= max_len { s } else { &s[..max_len] }
}

/// 将字符串截断到指定长度并添加省略号。
pub fn truncate_with_ellipsis(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_string()
    } else {
        format!("{}...", &s[..max_len - 3])
    }
}

/// 判断字符串是否以指定前缀开头。
pub fn starts_with(s: &str, prefix: &str) -> bool {
    s.starts_with(prefix)
}

/// 判断字符串是否以指定后缀结尾。
pub fn ends_with(s: &str, suffix: &str) -> bool {
    s.ends_with(suffix)
}

/// 将字符串转换为小写。
pub fn to_lower(s: &str) -> String {
    s.to_lowercase()
}

/// 将字符串转换为大写。
pub fn to_upper(s: &str) -> String {
    s.to_uppercase()
}

/// 去除字符串两端的空白字符。
pub fn trim(s: &str) -> &str {
    s.trim()
}

/// 去除字符串左侧的空白字符。
pub fn trim_start(s: &str) -> &str {
    s.trim_start()
}

/// 去除字符串右侧的空白字符。
pub fn trim_end(s: &str) -> &str {
    s.trim_end()
}

/// 将字符串按指定分隔符分割。
pub fn split<'a>(s: &'a str, delimiter: &str) -> Vec<&'a str> {
    s.split(delimiter).collect()
}

/// 将字符串按行分割。
pub fn split_lines(s: &str) -> Vec<&str> {
    s.lines().collect()
}

/// 将字符串数组连接为一个字符串。
pub fn join(arr: &[&str], separator: &str) -> String {
    arr.join(separator)
}

/// 判断字符串是否包含指定子串。
pub fn contains(s: &str, substring: &str) -> bool {
    s.contains(substring)
}

/// 替换字符串中的所有匹配项。
pub fn replace(s: &str, from: &str, to: &str) -> String {
    s.replace(from, to)
}

/// 重复字符串指定次数。
pub fn repeat(s: &str, count: usize) -> String {
    s.repeat(count)
}

/// 填充字符串到指定长度。
pub fn pad_start(s: &str, len: usize, pad_char: char) -> String {
    if s.len() >= len {
        s.to_string()
    } else {
        let padding = repeat(&pad_char.to_string(), len - s.len());
        format!("{}{}", padding, s)
    }
}

/// 填充字符串到指定长度（右侧）。
pub fn pad_end(s: &str, len: usize, pad_char: char) -> String {
    if s.len() >= len {
        s.to_string()
    } else {
        let padding = repeat(&pad_char.to_string(), len - s.len());
        format!("{}{}", s, padding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_truncate() {
        assert_eq!(truncate("hello world", 5), "hello");
        assert_eq!(truncate("hi", 5), "hi");
    }

    #[test]
    fn test_truncate_with_ellipsis() {
        assert_eq!(truncate_with_ellipsis("hello world", 8), "hello...");
        assert_eq!(truncate_with_ellipsis("hi", 8), "hi");
    }

    #[test]
    fn test_split_lines() {
        assert_eq!(
            split_lines("line1\nline2\nline3"),
            vec!["line1", "line2", "line3"]
        );
    }

    #[test]
    fn test_pad_start() {
        assert_eq!(pad_start("42", 5, '0'), "00042");
    }

    #[test]
    fn test_pad_end() {
        assert_eq!(pad_end("hi", 5, '.'), "hi...");
    }
}
