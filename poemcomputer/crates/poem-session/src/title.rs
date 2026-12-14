//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：title.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 会话标题生成。
//!
//! 本模块复刻 TS `sessionTitle.ts`，从会话内容生成简短标题，
//! 用于会话列表显示。

/// 最大标题长度。
const MAX_TITLE_LENGTH: usize = 60;

/// 标题截断后缀。
const TRUNCATION_SUFFIX: &str = "...";

/// 从用户输入生成会话标题。
///
/// 对齐 TS `generateSessionTitle()`：
/// 1. 取第一条非空用户消息
/// 2. 截断到最大长度
/// 3. 清理特殊字符
pub fn generate_session_title(first_user_message: &str) -> String {
    let title = first_user_message.trim();

    if title.is_empty() {
        return "New session".to_string();
    }

    // 移除开头的前缀命令符号
    let title = title
        .strip_prefix('/')
        .map(str::trim_start)
        .unwrap_or(title);

    // 替换换行为空格
    let title = title
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    // 截断到最大长度
    truncate_title(&title)
}

/// 从用户输入中提取简短描述。
///
/// 对于多行输入，只取第一行；对于单行，截断。
pub fn extract_title_from_input(input: &str) -> String {
    let first_line = input
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");

    generate_session_title(first_line)
}

/// 截断标题到最大长度。
fn truncate_title(title: &str) -> String {
    if title.len() <= MAX_TITLE_LENGTH {
        return title.to_string();
    }

    // 按字符边界截断，避免截断多字节字符
    let mut end = MAX_TITLE_LENGTH - TRUNCATION_SUFFIX.len();
    while !title.is_char_boundary(end) && end > 0 {
        end -= 1;
    }

    format!("{}{}", &title[..end], TRUNCATION_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_title_from_short_message() {
        assert_eq!(
            generate_session_title("Fix the login bug"),
            "Fix the login bug"
        );
    }

    #[test]
    fn generates_default_title_for_empty_input() {
        assert_eq!(generate_session_title(""), "New session");
        assert_eq!(generate_session_title("   "), "New session");
    }

    #[test]
    fn removes_slash_prefix() {
        assert_eq!(
            generate_session_title("/debug the issue"),
            "debug the issue"
        );
    }

    #[test]
    fn joins_multiline_input() {
        assert_eq!(
            generate_session_title("Line 1\nLine 2\nLine 3"),
            "Line 1 Line 2 Line 3"
        );
    }

    #[test]
    fn truncates_long_title() {
        let long_title = "A".repeat(100);
        let result = generate_session_title(&long_title);
        assert!(result.len() <= MAX_TITLE_LENGTH + TRUNCATION_SUFFIX.len());
        assert!(result.ends_with(TRUNCATION_SUFFIX));
    }

    #[test]
    fn extract_title_uses_first_line() {
        assert_eq!(
            extract_title_from_input("First line\nSecond line"),
            "First line"
        );
    }

    #[test]
    fn extract_title_handles_empty_lines() {
        assert_eq!(
            extract_title_from_input("\n\nActual content"),
            "Actual content"
        );
    }

    #[test]
    fn truncate_preserves_multibyte_chars() {
        let chinese = "你好世界".repeat(20);
        let truncated = truncate_title(&chinese);
        // 确保没有截断在多字节字符中间
        assert!(String::from_utf8(truncated.into_bytes()).is_ok());
    }
}
