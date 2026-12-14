//! PoemAI Shell执行工具模块。
//!
//! 提供Shell命令执行和脚本运行功能。
//!
//! 文件名称：quoting.rs
//! 作者：JensenLi
//! 时间：2026/6

//! Shell 引用工具。
//!
//! 本模块对齐 TS `utils/bash/shellQuote.ts` 和 `shellQuoting.ts` 的引用功能。

use crate::ShellKind;

/// 引用样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteStyle {
    /// 单引号（bash）。
    Single,
    /// 双引号（bash）。
    Double,
    /// 无引号（仅当安全时）。
    None,
}

/// Shell 引用工具。
#[derive(Debug, Clone)]
pub struct ShellQuoter {
    /// Shell 类型。
    pub shell: ShellKind,
}

impl ShellQuoter {
    /// 创建引用工具。
    pub fn new(shell: ShellKind) -> Self {
        Self { shell }
    }

    /// 引用参数。
    pub fn quote_arg(&self, arg: &str) -> String {
        if arg.is_empty() {
            return "''".to_string();
        }

        // 检查是否需要引用
        if self.needs_quoting(arg) {
            match self.shell {
                ShellKind::Bash => self.quote_bash(arg),
                ShellKind::PowerShell => self.quote_powershell(arg),
                ShellKind::Cmd => self.quote_cmd(arg),
                ShellKind::System => {
                    if cfg!(windows) {
                        self.quote_powershell(arg)
                    } else {
                        self.quote_bash(arg)
                    }
                }
            }
        } else {
            arg.to_string()
        }
    }

    /// 引用命令行。
    pub fn quote_command(&self, command: &str, args: &[&str]) -> String {
        let mut parts = vec![self.quote_arg(command)];
        for arg in args {
            parts.push(self.quote_arg(arg));
        }
        parts.join(" ")
    }

    /// 转义特殊字符。
    pub fn escape(&self, input: &str) -> String {
        match self.shell {
            ShellKind::Bash => self.escape_bash(input),
            ShellKind::PowerShell => self.escape_powershell(input),
            ShellKind::Cmd => self.escape_cmd(input),
            ShellKind::System => {
                if cfg!(windows) {
                    self.escape_powershell(input)
                } else {
                    self.escape_bash(input)
                }
            }
        }
    }

    fn needs_quoting(&self, arg: &str) -> bool {
        arg.is_empty()
            || arg.contains(' ')
            || arg.contains('\t')
            || arg.contains('\n')
            || arg.contains('"')
            || arg.contains('\'')
            || arg.contains('\\')
            || arg.contains('(')
            || arg.contains(')')
            || arg.contains('[')
            || arg.contains(']')
            || arg.contains('{')
            || arg.contains('}')
            || arg.contains('$')
            || arg.contains('!')
            || arg.contains('#')
            || arg.contains('&')
            || arg.contains('|')
            || arg.contains(';')
            || arg.contains('<')
            || arg.contains('>')
            || arg.contains('?')
            || arg.contains('*')
            || arg.contains('~')
    }

    fn quote_bash(&self, arg: &str) -> String {
        let escaped = arg.replace('\'', "'\\''");
        format!("'{}'", escaped)
    }

    fn quote_powershell(&self, arg: &str) -> String {
        let escaped = arg.replace('\'', "''");
        format!("'{}'", escaped)
    }

    fn quote_cmd(&self, arg: &str) -> String {
        if arg.contains(' ') || arg.contains('\t') {
            let escaped = arg.replace('"', "\\\"");
            format!("\"{}\"", escaped)
        } else {
            arg.to_string()
        }
    }

    fn escape_bash(&self, input: &str) -> String {
        let mut result = String::with_capacity(input.len());
        for ch in input.chars() {
            match ch {
                '\'' | '"' | '\\' | ' ' | '(' | ')' | '[' | ']' | '{' | '}' | '$' | '!' | '#'
                | '&' | '|' | ';' | '<' | '>' | '?' | '*' | '~' => {
                    result.push('\\');
                    result.push(ch);
                }
                _ => result.push(ch),
            }
        }
        result
    }

    fn escape_powershell(&self, input: &str) -> String {
        let mut result = String::with_capacity(input.len());
        for ch in input.chars() {
            match ch {
                '\'' | '"' | '`' | '$' => {
                    result.push('`');
                    result.push(ch);
                }
                _ => result.push(ch),
            }
        }
        result
    }

    fn escape_cmd(&self, input: &str) -> String {
        let mut result = String::with_capacity(input.len());
        for ch in input.chars() {
            match ch {
                '"' | '^' | '&' | '|' | '<' | '>' => {
                    result.push('^');
                    result.push(ch);
                }
                _ => result.push(ch),
            }
        }
        result
    }
}

/// 检查命令是否包含管道。
pub fn has_pipe(command: &str) -> bool {
    // 简单检查：不在引号内的 |
    let mut in_single = false;
    let mut in_double = false;
    let mut prev = '\0';

    for ch in command.chars() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '|' if !in_single && !in_double && prev != '\\' => return true,
            _ => {}
        }
        prev = ch;
    }
    false
}

/// 检查命令是否包含重定向。
pub fn has_redirect(command: &str) -> bool {
    command.contains('>') || command.contains('<')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoter_bash_simple() {
        let quoter = ShellQuoter::new(ShellKind::Bash);
        assert_eq!(quoter.quote_arg("hello"), "hello");
        assert_eq!(quoter.quote_arg("hello world"), "'hello world'");
    }

    #[test]
    fn quoter_bash_special_chars() {
        let quoter = ShellQuoter::new(ShellKind::Bash);
        assert_eq!(quoter.quote_arg("it's"), "'it'\\''s'");
        assert_eq!(quoter.quote_arg("$HOME"), "'$HOME'");
    }

    #[test]
    fn quoter_powershell() {
        let quoter = ShellQuoter::new(ShellKind::PowerShell);
        assert_eq!(quoter.quote_arg("hello world"), "'hello world'");
        assert_eq!(quoter.quote_arg("it's"), "'it''s'");
    }

    #[test]
    fn quoter_empty() {
        let quoter = ShellQuoter::new(ShellKind::Bash);
        assert_eq!(quoter.quote_arg(""), "''");
    }

    #[test]
    fn escape_bash_special() {
        let quoter = ShellQuoter::new(ShellKind::Bash);
        assert_eq!(quoter.escape("hello world"), "hello\\ world");
        assert_eq!(quoter.escape("$HOME"), "\\$HOME");
    }

    #[test]
    fn has_pipe_detection() {
        assert!(has_pipe("echo hello | grep h"));
        assert!(!has_pipe("echo hello"));
        assert!(has_pipe("cat file | wc -l"));
    }

    #[test]
    fn has_redirect_detection() {
        assert!(has_redirect("echo hello > file"));
        assert!(has_redirect("cat < input"));
        assert!(!has_redirect("echo hello"));
    }
}
