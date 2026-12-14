//! Small dependency-free HTML-to-text reader used for local/remote document input.
//! It keeps text order, decodes common entities, and inserts boundaries for
//! block elements so adjacent paragraphs do not run together.

pub fn looks_like_html(input: &str) -> bool {
    let lower = input
        .trim_start()
        .get(..256.min(input.trim_start().len()))
        .unwrap_or("")
        .to_ascii_lowercase();
    lower.starts_with("<!doctype html")
        || [
            "<html", "<body", "<head", "<p", "<div", "<article", "<main", "<h1", "<h2", "<table",
        ]
        .iter()
        .any(|tag| lower.starts_with(tag))
}

pub fn extract(input: &str) -> Result<String, String> {
    if input.len() > 10 * 1024 * 1024 {
        return Err("HTML input exceeds 10 MiB".into());
    }
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len().min(1024 * 1024));
    let mut i = 0;
    let mut skip_until: Option<&'static str> = None;
    while i < bytes.len() {
        if skip_until.is_some() && bytes[i] != b'<' {
            i += input[i..].find('<').unwrap_or(bytes.len() - i);
            continue;
        }
        if bytes[i] == b'<' {
            let end = bytes[i..]
                .iter()
                .position(|b| *b == b'>')
                .map(|n| i + n + 1);
            let Some(end) = end else {
                output.push_str(&input[i..]);
                break;
            };
            let raw = input[i + 1..end - 1].trim();
            let closing = raw.starts_with('/');
            let name = raw
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if let Some(tag) = skip_until {
                if closing && name == tag {
                    skip_until = None;
                }
                i = end;
                continue;
            }
            if !closing
                && matches!(
                    name.as_str(),
                    "script" | "style" | "head" | "title" | "noscript"
                )
            {
                skip_until = Some(match name.as_str() {
                    "script" => "script",
                    "style" => "style",
                    "head" => "head",
                    "title" => "title",
                    _ => "noscript",
                });
                i = end;
                continue;
            }
            if matches!(
                name.as_str(),
                "script" | "style" | "head" | "title" | "noscript" | "meta" | "link"
            ) {
                i = end;
                continue;
            }
            if matches!(
                name.as_str(),
                "br" | "hr"
                    | "p"
                    | "div"
                    | "section"
                    | "article"
                    | "header"
                    | "footer"
                    | "li"
                    | "ul"
                    | "ol"
                    | "tr"
                    | "table"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "blockquote"
            ) {
                push_boundary(&mut output);
            }
            i = end;
        } else if bytes[i] == b'&' {
            if let Some(relative) = input[i..].find(';').filter(|n| *n <= 12) {
                let entity = &input[i + 1..i + relative];
                if let Some(ch) = decode_entity(entity) {
                    output.push(ch);
                    i += relative + 1;
                    continue;
                }
            }
            output.push('&');
            i += 1;
        } else {
            let ch = input[i..]
                .chars()
                .next()
                .ok_or("invalid HTML text boundary")?;
            output.push(ch);
            i += ch.len_utf8();
        }
        if output.len() > 10 * 1024 * 1024 {
            return Err("HTML extracted text exceeds 10 MiB".into());
        }
    }
    Ok(output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n"))
}

fn push_boundary(output: &mut String) {
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
}

fn decode_entity(entity: &str) -> Option<char> {
    Some(match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" | "#39" => '\'',
        "nbsp" => ' ',
        value if value.starts_with("#x") || value.starts_with("#X") => {
            char::from_u32(u32::from_str_radix(&value[2..], 16).ok()?)?
        }
        value if value.starts_with('#') => char::from_u32(value[1..].parse().ok()?)?,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_readable_html_and_entities_without_script_noise() {
        let html = "<!doctype html><html><head><title>ignored</title><style>x</style></head><body><h1>Hello&nbsp;world</h1><p>A &amp; B &#x1F642;</p><script>secret()</script><div>End</div></body></html>";
        assert!(looks_like_html(html));
        assert_eq!(extract(html).unwrap(), "Hello world\nA & B 🙂\nEnd");
    }

    #[test]
    fn leaves_non_html_plain_text_alone() {
        assert!(!looks_like_html("<not-a-document>raw"));
        assert_eq!(extract("plain\ntext").unwrap(), "plain\ntext");
    }
}
