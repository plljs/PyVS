//! FileContentParser Markdown heading and document context helpers.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub level: usize,
    pub title: String,
    pub position: usize,
}
pub fn extract_headers(text: &str) -> BTreeMap<usize, Header> {
    static PATTERN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(#{1,6})\s+(.+)$").unwrap());
    let mut headers = BTreeMap::new();
    let mut position = 0;
    for (line_number, line) in text.split('\n').enumerate() {
        if let Some(matched) = PATTERN.captures(line.trim()) {
            headers.insert(
                line_number,
                Header {
                    level: matched[1].len(),
                    title: matched[2].trim().into(),
                    position,
                },
            );
        }
        position += line.chars().count() + 1;
    }
    headers
}
pub fn document_context(headers: &BTreeMap<usize, Header>, filename: &str) -> Option<String> {
    let mut seen = BTreeSet::new();
    let titles = headers
        .values()
        .filter(|header| {
            header.level == 1 && !header.title.is_empty() && seen.insert(header.title.clone())
        })
        .map(|header| header.title.as_str())
        .collect::<Vec<_>>();
    if filename.is_empty() && titles.is_empty() {
        return None;
    }
    let mut lines=vec!["Document-level context for disambiguation only. Do not create memories from this context unless the current chunk supports them.".to_string()];
    if !filename.is_empty() {
        lines.push(format!("Filename: {filename}"));
    }
    if !titles.is_empty() {
        lines.push("Top-level Markdown headings:".into());
        lines.extend(titles.into_iter().map(|title| format!("- {title}")));
    }
    Some(lines.join("\n"))
}
/// Position is a Unicode code-point offset, matching Python string indexes.
pub fn header_context(
    text: &str,
    position: usize,
    headers: &BTreeMap<usize, Header>,
) -> Vec<String> {
    let line = text.chars().take(position).filter(|ch| *ch == '\n').count();
    let mut stack: Vec<&Header> = Vec::new();
    for (_, header) in headers.range(..line) {
        while stack
            .last()
            .is_some_and(|previous| previous.level >= header.level)
        {
            stack.pop();
        }
        stack.push(header);
    }
    stack
        .into_iter()
        .map(|header| header.title.clone())
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_positions_and_hierarchy() {
        let text = "# 文档\n## 第一节\ntext😀\n### Detail\n![image](x)\n## Next\nlast image";
        let headers = extract_headers(text);
        assert_eq!(headers[&1].position, 5);
        let position = text[..text.find("![image]").unwrap()].chars().count();
        assert_eq!(
            header_context(text, position, &headers),
            ["文档", "第一节", "Detail"]
        );
        assert_eq!(
            header_context(text, text.chars().count(), &headers),
            ["文档", "Next"]
        );
    }
    #[test]
    fn context_deduplicates_top_titles_and_preserves_disambiguation_notice() {
        let headers = extract_headers("# Title\n## Sub\n# Title\n# Other");
        let context = document_context(&headers, "report.md").unwrap();
        assert!(context.contains("Do not create memories"));
        assert!(context.contains("Filename: report.md"));
        assert_eq!(context.matches("- Title").count(), 1);
        assert!(!context.contains("Sub"));
        assert!(document_context(&BTreeMap::new(), "").is_none());
    }
}
