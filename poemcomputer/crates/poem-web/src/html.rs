/// 清理 HTML。
///
/// `html` 是原始 HTML；返回值移除 script/style 块和尖括号标签。
pub fn sanitize_html(html: &str) -> String {
    let without_script = remove_block(html, "script");
    let without_style = remove_block(&without_script, "style");
    strip_tags(&without_style)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// HTML 转 Markdown。
///
/// `html` 是原始 HTML；返回值用简化 Markdown 表达标题、段落、链接、列表和代码块。
pub fn html_to_markdown(html: &str) -> String {
    let without_script = remove_block(html, "script");
    let without_style = remove_block(&without_script, "style");
    let mut text = without_style;

    // 标题
    for level in (1..=6).rev() {
        let open_tag = format!("<h{level}");
        let close_tag = format!("</h{level}>");
        let prefix = "#".repeat(level);
        text = replace_tag_pair(&text, &open_tag, &close_tag, &format!("{prefix} "), "\n\n");
    }

    // 段落和换行
    text = text
        .replace("<p>", "")
        .replace("</p>", "\n\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");

    // 粗体和斜体
    text = text.replace("<b>", "**").replace("</b>", "**");
    text = text.replace("<strong>", "**").replace("</strong>", "**");
    text = text.replace("<em>", "*").replace("</em>", "*");
    text = text.replace("<i>", "*").replace("</i>", "*");

    // 行内代码
    text = text.replace("<code>", "`").replace("</code>", "`");

    // 代码块
    text = replace_tag_pair(&text, "<pre>", "</pre>", "```\n", "\n```");
    text = replace_tag_pair(&text, "<pre><code>", "</code></pre>", "```\n", "\n```");

    // 链接: <a href="url">text</a> -> [text](url)
    text = convert_links(&text);

    // 图片: <img src="url" alt="text"> -> ![text](url)
    text = convert_images(&text);

    // 列表项
    text = text.replace("<li>", "- ").replace("</li>", "\n");

    // 引用
    text = text
        .replace("<blockquote>", "> ")
        .replace("</blockquote>", "\n");

    // 水平线
    text = text.replace("<hr>", "\n---\n").replace("<hr/>", "\n---\n");

    // 移除剩余标签
    text = strip_tags(&text);

    // 清理多余空行
    text.lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
        .split("\n\n")
        .map(|block| block.trim())
        .filter(|block| !block.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 替换标签对。
fn replace_tag_pair(
    input: &str,
    open_pattern: &str,
    close_tag: &str,
    prefix: &str,
    suffix: &str,
) -> String {
    let lower = input.to_lowercase();
    let open_pos = lower.find(&open_pattern.to_lowercase());
    let Some(start) = open_pos else {
        return input.to_string();
    };
    let open_end = start + find_closing_bracket(&input[start..]).unwrap_or(open_pattern.len());
    let close_lower = close_tag.to_lowercase();
    let Some(relative_close) = lower[open_end..].find(&close_lower) else {
        return input.to_string();
    };
    let close_start = open_end + relative_close;
    let close_end = close_start + close_tag.len();
    let content = &input[open_end..close_start];
    format!(
        "{}{}{}{}{}",
        &input[..start],
        prefix,
        content.trim(),
        suffix,
        &input[close_end..]
    )
}

/// 找到 '>' 的位置。
fn find_closing_bracket(input: &str) -> Option<usize> {
    input.find('>')
}

/// 转换链接标签。
fn convert_links(html: &str) -> String {
    let mut result = String::new();
    let mut remaining = html;
    while let Some(start) = remaining.find("<a ") {
        result.push_str(&remaining[..start]);
        let tag_end = remaining[start..].find('>').map(|i| start + i + 1);
        let Some(end) = tag_end else {
            result.push_str(&remaining[start..]);
            return result;
        };
        let tag = &remaining[start..end];
        let href = extract_attr(tag, "href");
        let close_start = remaining[end..].find("</a>").map(|i| end + i);
        let Some(close) = close_start else {
            result.push_str(&remaining[start..]);
            return result;
        };
        let link_text = &remaining[end..close].trim();
        if let Some(url) = href {
            result.push_str(&format!("[{link_text}]({url})"));
        } else {
            result.push_str(link_text);
        }
        remaining = &remaining[close + 4..];
    }
    result.push_str(remaining);
    result
}

/// 转换图片标签。
fn convert_images(html: &str) -> String {
    let mut result = String::new();
    let mut remaining = html;
    while let Some(start) = remaining.find("<img ") {
        result.push_str(&remaining[..start]);
        let tag_end = remaining[start..].find('>').map(|i| start + i + 1);
        let Some(end) = tag_end else {
            result.push_str(&remaining[start..]);
            return result;
        };
        let tag = &remaining[start..end];
        let src = extract_attr(tag, "src");
        let alt = extract_attr(tag, "alt").unwrap_or_default();
        if let Some(url) = src {
            result.push_str(&format!("![{alt}]({url})"));
        }
        remaining = &remaining[end..];
    }
    result.push_str(remaining);
    result
}

/// 从标签中提取属性值。
fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let pattern = format!("{name}=");
    let start = lower.find(&pattern)?;
    let rest = &tag[start + pattern.len()..];
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        Some(stripped[..end].to_string())
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        let end = stripped.find('\'')?;
        Some(stripped[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// 移除指定标签块。
fn remove_block(input: &str, tag: &str) -> String {
    let mut output = input.to_string();
    loop {
        let lower = output.to_lowercase();
        let Some(start) = lower.find(&format!("<{tag}")) else {
            break;
        };
        let Some(end) = lower[start..].find(&format!("</{tag}>")) else {
            break;
        };
        let end = start + end + tag.len() + 3;
        output.replace_range(start..end, "");
    }
    output
}

/// 移除 HTML 标签。
fn strip_tags(input: &str) -> String {
    let mut output = String::new();
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => output.push(ch),
            _ => {}
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::{html_to_markdown, sanitize_html};

    /// 校验 HTML 清理会移除脚本。
    #[test]
    fn sanitize_removes_script() {
        assert_eq!(sanitize_html("<p>Hello</p><script>x()</script>"), "Hello");
    }

    /// 校验 HTML 可以转换成简化 Markdown。
    #[test]
    fn converts_heading_to_markdown() {
        let md = html_to_markdown("<h1>Title</h1><p>Body</p>");
        assert!(md.starts_with("# Title"), "got: {md}");
        assert!(md.contains("Body"));
    }

    /// 校验链接转换。
    #[test]
    fn converts_links() {
        let md = html_to_markdown(r#"<a href="https://example.com">Click here</a>"#);
        assert_eq!(md, "[Click here](https://example.com)");
    }

    /// 校验图片转换。
    #[test]
    fn converts_images() {
        let md = html_to_markdown(r#"<img src="pic.png" alt="Photo">"#);
        assert_eq!(md, "![Photo](pic.png)");
    }

    /// 校验列表项转换。
    #[test]
    fn converts_list_items() {
        let md = html_to_markdown("<ul><li>Item 1</li><li>Item 2</li></ul>");
        assert!(md.contains("- Item 1"), "got: {md}");
        assert!(md.contains("- Item 2"));
    }

    /// 校验粗体和斜体转换。
    #[test]
    fn converts_bold_italic() {
        let md = html_to_markdown("<b>bold</b> and <i>italic</i>");
        assert_eq!(md, "**bold** and *italic*");
    }

    /// 校验代码块转换。
    #[test]
    fn converts_code_blocks() {
        let md = html_to_markdown("<pre><code>fn main() {}</code></pre>");
        assert!(md.contains("```"), "got: {md}");
        assert!(md.contains("fn main() {}"));
    }

    /// 校验多级标题。
    #[test]
    fn converts_multiple_heading_levels() {
        let md = html_to_markdown("<h2>Sub</h2><h3>SubSub</h3>");
        assert!(md.contains("## Sub"), "got: {md}");
        assert!(md.contains("### SubSub"));
    }
}
