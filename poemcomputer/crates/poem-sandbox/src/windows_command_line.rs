pub fn build_windows_command_line(program: &str, args: &[String]) -> String {
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .map(quote_windows_argument)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn quote_windows_argument(argument: &str) -> String {
    if !argument.is_empty()
        && !argument
            .chars()
            .any(|character| character.is_whitespace() || character == '"')
    {
        return argument.to_string();
    }

    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('"');
    let mut backslashes = 0usize;
    for character in argument.chars() {
        if character == '\\' {
            backslashes += 1;
            continue;
        }
        if character == '"' {
            quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
            quoted.push('"');
        } else {
            quoted.extend(std::iter::repeat_n('\\', backslashes));
            quoted.push(character);
        }
        backslashes = 0;
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(windows)]
pub fn build_windows_command_line_wide(
    program: &std::ffi::OsStr,
    args: &[std::ffi::OsString],
) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    // cmd parses the command tail itself; CRT escaping turns a script's quotes
    // into literal backslash-quote pairs. /S gives the outer quote pair a
    // predictable meaning while preserving the script verbatim.
    if std::path::Path::new(program)
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
    {
        if let Some(index) = args.len().checked_sub(2).filter(|&index| {
            args[index].eq_ignore_ascii_case("/C") || args[index].eq_ignore_ascii_case("/K")
        }) {
            let mut prefix = args[..index].to_vec();
            prefix.push("/S".into());
            prefix.push(args[index].clone());
            let mut command_line = build_windows_crt_command_line_wide(program, &prefix);
            command_line.pop();
            command_line.extend([b' ' as u16, b'"' as u16]);
            command_line.extend(args[index + 1].encode_wide());
            command_line.extend([b'"' as u16, 0]);
            return command_line;
        }
    }
    build_windows_crt_command_line_wide(program, args)
}

#[cfg(windows)]
fn build_windows_crt_command_line_wide(
    program: &std::ffi::OsStr,
    args: &[std::ffi::OsString],
) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    let mut command_line = Vec::new();
    for (index, argument) in std::iter::once(program)
        .chain(args.iter().map(std::ffi::OsString::as_os_str))
        .enumerate()
    {
        if index > 0 {
            command_line.push(b' ' as u16);
        }
        command_line.extend(quote_windows_argument_wide(
            &argument.encode_wide().collect::<Vec<_>>(),
        ));
    }
    command_line.push(0);
    command_line
}

#[cfg(windows)]
fn quote_windows_argument_wide(argument: &[u16]) -> Vec<u16> {
    const BACKSLASH: u16 = b'\\' as u16;
    const QUOTE: u16 = b'"' as u16;
    let requires_quotes = argument.is_empty()
        || argument
            .iter()
            .any(|unit| matches!(*unit, 0x09 | 0x0A | 0x0B | 0x0C | 0x0D | 0x20 | QUOTE));
    if !requires_quotes {
        return argument.to_vec();
    }

    let mut quoted = Vec::with_capacity(argument.len() + 2);
    quoted.push(QUOTE);
    let mut backslashes = 0usize;
    for unit in argument {
        if *unit == BACKSLASH {
            backslashes += 1;
            continue;
        }
        if *unit == QUOTE {
            quoted.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2 + 1));
            quoted.push(QUOTE);
        } else {
            quoted.extend(std::iter::repeat_n(BACKSLASH, backslashes));
            quoted.push(*unit);
        }
        backslashes = 0;
    }
    quoted.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2));
    quoted.push(QUOTE);
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_empty_whitespace_and_embedded_quotes() {
        assert_eq!(quote_windows_argument("plain"), "plain");
        assert_eq!(quote_windows_argument(""), "\"\"");
        assert_eq!(quote_windows_argument("two words"), "\"two words\"");
        assert_eq!(quote_windows_argument("say\"hello"), "\"say\\\"hello\"");
        assert_eq!(
            quote_windows_argument(r#"C:\path with space\"#),
            r#""C:\path with space\\""#
        );
    }

    #[test]
    fn builds_program_and_arguments_with_windows_rules() {
        assert_eq!(
            build_windows_command_line(
                r#"C:\Program Files\Poem\helper.exe"#,
                &["plain".to_string(), "two words".to_string()],
            ),
            r#""C:\Program Files\Poem\helper.exe" plain "two words""#
        );
    }

    #[cfg(windows)]
    #[test]
    fn wide_builder_preserves_unpaired_surrogates() {
        use std::os::windows::ffi::OsStringExt;

        let argument = std::ffi::OsString::from_wide(&[0xD800, b' ' as u16, b'x' as u16]);
        let wide = build_windows_command_line_wide(
            std::ffi::OsStr::new("helper.exe"),
            std::slice::from_ref(&argument),
        );
        assert!(wide.contains(&0xD800));
        assert_eq!(wide.last(), Some(&0));
    }
}
