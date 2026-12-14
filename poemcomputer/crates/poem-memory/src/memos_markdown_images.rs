//! FileContentParser Markdown image extraction and contextual replacement.
use std::sync::LazyLock;
#[derive(Debug, Clone)]
pub struct ImageRequest {
    pub url: String,
    pub reference: String,
    pub byte_start: usize,
    pub byte_end: usize,
    pub character_position: usize,
    pub headings: Vec<String>,
}
#[derive(Debug)]
pub struct ImageFailure {
    pub byte_start: usize,
    pub reason: String,
}
#[derive(Debug)]
pub struct ProcessedDocument {
    pub text: String,
    pub failures: Vec<ImageFailure>,
}
pub fn extract(text: &str) -> Vec<ImageRequest> {
    static PATTERN: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"!\[([^\]]*)\]\(([^)]+)\)").unwrap());
    let headers = crate::memos_markdown_context::extract_headers(text);
    PATTERN
        .captures_iter(text)
        .map(|capture| {
            let matched = capture.get(0).unwrap();
            let position = text[..matched.start()].chars().count();
            ImageRequest {
                url: capture[2].into(),
                reference: matched.as_str().into(),
                byte_start: matched.start(),
                byte_end: matched.end(),
                character_position: position,
                headings: crate::memos_markdown_context::header_context(text, position, &headers),
            }
        })
        .collect()
}
/// Each occurrence receives its own result. At most ten callbacks run together.
pub fn process(
    text: &str,
    analyze: &(dyn Fn(&ImageRequest) -> Result<Vec<String>, String> + Sync),
) -> ProcessedDocument {
    let requests = extract(text);
    let mut results = Vec::new();
    for batch in requests.chunks(10) {
        results.extend(std::thread::scope(|scope| {
            let workers = batch
                .iter()
                .map(|request| {
                    scope.spawn(move || {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analyze(request)))
                            .unwrap_or_else(|_| Err("image analyzer panicked".into()))
                    })
                })
                .collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|_| Err("image worker panicked".into()))
                })
                .collect::<Vec<_>>()
        }));
    }
    let mut output = String::new();
    let mut failures = Vec::new();
    let mut cursor = 0;
    for (request, result) in requests.iter().zip(results) {
        output.push_str(&text[cursor..request.byte_start]);
        match result {
            Ok(values) => {
                let values = values
                    .into_iter()
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>();
                if !request.headings.is_empty() {
                    output.push_str(&format!("[Section: {}]\n\n", request.headings.join(" > ")));
                }
                if values.is_empty() {
                    output.push_str(&format!(
                        "[Image: {} - No content extracted]\n",
                        request.url
                    ));
                } else {
                    output.push_str(&format!(
                        "[Image Content from {}]:\n{}\n",
                        request.url,
                        values.join("\n")
                    ));
                }
            }
            Err(reason) => {
                output.push_str(&request.reference);
                failures.push(ImageFailure {
                    byte_start: request.byte_start,
                    reason,
                });
            }
        }
        cursor = request.byte_end;
    }
    output.push_str(&text[cursor..]);
    ProcessedDocument {
        text: output,
        failures,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_references_keep_independent_context_and_results() {
        let text = "# 中文\n## First\n![same](https://example.test/a)\n## Second\n![same](https://example.test/a)";
        let requests = extract(text);
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].headings, ["中文", "First"]);
        assert_eq!(requests[1].headings, ["中文", "Second"]);
        assert_eq!(
            requests[0].character_position,
            text[..requests[0].byte_start].chars().count()
        );
        let result = process(text, &|request| {
            Ok(vec![request.headings.last().unwrap().clone()])
        });
        assert!(result.failures.is_empty());
        assert_eq!(result.text.matches("Image Content from").count(), 2);
        assert!(result.text.contains("[Section: 中文 > First]"));
        assert!(result.text.contains("[Section: 中文 > Second]"));
    }
    #[test]
    fn failed_analysis_preserves_original_and_reports_failure() {
        let text = "before ![a](url) after";
        let result = process(text, &|_| Err("failed".into()));
        assert_eq!(result.text, text);
        assert_eq!(result.failures.len(), 1);
        assert_eq!(result.failures[0].byte_start, 7);
        let empty = process("unchanged", &|_| panic!("must not run"));
        assert_eq!(empty.text, "unchanged");
    }
}
