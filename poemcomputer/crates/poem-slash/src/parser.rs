use crate::{SlashCommand, SlashError};
use poem_i18n::t;

/// 解析 slash 命令。
///
/// `input` 是 REPL 输入；返回值是结构化 slash 命令。
pub fn parse_slash_command(input: &str) -> Result<SlashCommand, SlashError> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return Err(SlashError::InvalidInput {
            reason: t("slash.mustStartWithSlash"),
        });
    }
    let body = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let first_space = body.find(char::is_whitespace);
    let first_word = first_space.map_or(body, |idx| &body[..idx]);
    if first_word.is_empty() {
        return Err(SlashError::InvalidInput {
            reason: t("slash.commandNameEmpty"),
        });
    }

    let mut name = first_word.to_string();
    let mut args_start = first_space.map_or(body.len(), |idx| {
        idx + body[idx..].chars().next().unwrap().len_utf8()
    });
    let mut is_mcp = false;

    let after_name = &body[args_start..];
    if after_name.starts_with("(MCP)") && after_name.get(5..6).is_none_or(|ch| ch == " ") {
        name.push_str(" (MCP)");
        is_mcp = true;
        args_start += "(MCP)".len();
        if body.get(args_start..args_start + 1) == Some(" ") {
            args_start += 1;
        }
    }

    let args_raw = body.get(args_start..).unwrap_or_default().to_string();
    let args =
        split_command_args(&args_raw).map_err(|reason| SlashError::InvalidInput { reason })?;
    Ok(SlashCommand {
        name,
        args,
        args_raw,
        is_mcp,
        raw: trimmed.to_string(),
    })
}

/// Tokenize command arguments without executing shell syntax.
pub fn split_command_args(input: &str) -> Result<Vec<String>, String> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        let windows_path = current.starts_with(r"\\") || current.as_bytes().get(1) == Some(&b':');
        let closes_windows_path =
            windows_path && chars.clone().nth(1).is_none_or(char::is_whitespace);
        if ch == '\\'
            && !closes_windows_path
            && chars.peek().is_some_and(|next| Some(*next) == quote)
        {
            current.push(chars.next().unwrap());
            started = true;
            continue;
        }
        if let Some(expected) = quote {
            if ch == expected {
                quote = None;
            } else {
                current.push(ch);
            }
            started = true;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                started = true;
            }
            ch if ch.is_whitespace() => {
                if started {
                    values.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            _ => {
                current.push(ch);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err("slash command contains an unterminated quote".into());
    }
    if started {
        values.push(current);
    }
    Ok(values)
}

#[cfg(test)]
mod argument_tests {
    use super::*;
    #[test]
    fn unicode_whitespace_does_not_split_utf8_characters() {
        for separator in ['\u{3000}', '\u{00a0}', '\t', ' '] {
            let parsed = parse_slash_command(&format!("/plan{separator}检查 工作区")).unwrap();
            assert_eq!(parsed.name, "plan");
            assert_eq!(parsed.args, vec!["检查", "工作区"]);
        }
    }
    #[test]
    fn preserves_windows_paths_empty_values_and_whitespace() {
        assert_eq!(
            split_command_args(r#"set key "" "two words" C:\work\src \\server\share"#).unwrap(),
            vec![
                "set",
                "key",
                "",
                "two words",
                r"C:\work\src",
                r"\\server\share"
            ]
        );
        assert_eq!(
            parse_slash_command("/config\tget model").unwrap().args,
            vec!["get", "model"]
        );
        assert_eq!(
            split_command_args(r#""C:\My path\" next"#).unwrap(),
            vec![r"C:\My path\", "next"]
        );
        assert!(split_command_args("\"unterminated").is_err());
    }
}
