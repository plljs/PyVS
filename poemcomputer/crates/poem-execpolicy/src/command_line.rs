//! 面向执行策略匹配的类 Shell 命令分词。
//!
//! 本解析器刻意只处理前缀策略所需的词法边界。
//! Shell 操作符在此保持为令牌，既不执行也不解释；
//! 执行的权威仍属于平台 shell。

use crate::ExecPolicyError;

/// 将命令字符串切分为前缀规则和通配规则所见到的令牌。
///
/// 单引号和双引号用于分组空白；单引号外的反斜杠转义后续字符，并保留空引号参数。
/// 未闭合引号或末尾转义会被拒绝，因此格式错误的输入
/// 不会在不同于 shell 的分词方式下被评估。
pub fn tokenize_command_line(input: &str) -> Result<Vec<String>, ExecPolicyError> {
    tokenize_with_escape(input, '\\')
}

/// 为执行策略匹配切分 PowerShell 命令行。
///
/// PowerShell 使用反引号作为转义字符；反斜杠是
/// 普通路径字符，在策略匹配期间绝不能消失。
pub fn tokenize_powershell_command_line(input: &str) -> Result<Vec<String>, ExecPolicyError> {
    tokenize_with_escape(input, '`')
}

fn tokenize_with_escape(
    input: &str,
    escape_character: char,
) -> Result<Vec<String>, ExecPolicyError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut token_started = false;

    for character in input.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            token_started = true;
            continue;
        }

        match quote {
            Some('\'') => {
                if character == '\'' {
                    quote = None;
                } else {
                    current.push(character);
                }
                token_started = true;
            }
            Some('"') => {
                if character == '"' {
                    quote = None;
                } else if character == escape_character {
                    escaped = true;
                } else {
                    current.push(character);
                }
                token_started = true;
            }
            Some(other) => {
                return Err(ExecPolicyError::InvalidRule(format!(
                    "command tokenizer entered an invalid quote state: {other}"
                )));
            }
            None => match character {
                '\'' | '"' => {
                    quote = Some(character);
                    token_started = true;
                }
                value if value == escape_character => {
                    escaped = true;
                    token_started = true;
                }
                value if value.is_whitespace() => {
                    if token_started {
                        tokens.push(std::mem::take(&mut current));
                        token_started = false;
                    }
                }
                value => {
                    current.push(value);
                    token_started = true;
                }
            },
        }
    }

    if escaped {
        return Err(ExecPolicyError::InvalidRule(
            "command line ends with an incomplete escape".to_string(),
        ));
    }
    if let Some(quote) = quote {
        return Err(ExecPolicyError::InvalidRule(format!(
            "command line contains an unterminated {quote} quote"
        )));
    }
    if token_started {
        tokens.push(current);
    }
    Ok(tokens)
}

/// 返回命令是否包含可引入其他命令、展开、重定向或第二执行阶段的语法。
///
/// 前缀规则只描述一个 argv 向量。因此这类语法需要
/// 显式的全命令通配规则或交互式审批。
pub fn contains_shell_control_syntax(input: &str, powershell: bool) -> bool {
    let escape_character = if powershell { '`' } else { '\\' };
    let mut quote = None;
    let mut escaped = false;
    let mut characters = input.chars().peekable();

    while let Some(character) = characters.next() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') => {
                if character == '\'' {
                    quote = None;
                }
            }
            Some('"') => {
                if character == '"' {
                    quote = None;
                } else if character == escape_character {
                    escaped = true;
                } else if character == '$' && characters.peek() == Some(&'(') {
                    return true;
                } else if !powershell && character == '`' {
                    return true;
                }
            }
            // 无效的内部引号状态必须要求审查，而不是允许
            // 在可能不同的分词下执行命令。
            Some(_) => return true,
            None => match character {
                '\'' | '"' => quote = Some(character),
                value if value == escape_character => escaped = true,
                ';' | '|' | '&' | '<' | '>' | '\n' | '\r' => return true,
                '$' if characters.peek() == Some(&'(') => return true,
                '`' if !powershell => return true,
                _ => {}
            },
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_quoted_and_empty_arguments() {
        assert_eq!(
            tokenize_command_line("git commit -m 'release candidate' --author=\"A B\" \"\"")
                .unwrap(),
            [
                "git",
                "commit",
                "-m",
                "release candidate",
                "--author=A B",
                ""
            ]
        );
    }

    #[test]
    fn supports_escaped_whitespace_and_quotes() {
        assert_eq!(
            tokenize_command_line(r#"tool path\ with\ spaces \"quoted\""#).unwrap(),
            ["tool", "path with spaces", "\"quoted\""]
        );
    }

    #[test]
    fn rejects_incomplete_lexical_input() {
        assert!(tokenize_command_line("tool 'unfinished").is_err());
        assert!(tokenize_command_line("tool trailing\\").is_err());
    }

    #[test]
    fn powershell_preserves_backslashes_and_honors_backtick_escape() {
        assert_eq!(
            tokenize_powershell_command_line(r#"Get-Item C:\work\file.txt name` with` spaces"#)
                .unwrap(),
            ["Get-Item", r#"C:\work\file.txt"#, "name with spaces"]
        );
    }

    #[test]
    fn identifies_compound_and_expanding_shell_syntax() {
        assert!(contains_shell_control_syntax(
            "git status && rm -rf .",
            false
        ));
        assert!(contains_shell_control_syntax("cat file > output", false));
        assert!(contains_shell_control_syntax("echo $(dangerous)", false));
        assert!(contains_shell_control_syntax(
            "Write-Output $(Invoke-Expression x)",
            true
        ));
        assert!(!contains_shell_control_syntax(
            "git commit -m 'literal && text'",
            false
        ));
    }
}
