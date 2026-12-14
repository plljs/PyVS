//! Native port of MemOS BaseChunker URL protection and SimpleTextSplitter.
//! Character counts intentionally follow Python Unicode code points, not bytes.
use regex::Regex;
use std::sync::LazyLock;
static URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^\s<>"{}|\\^`\[\]]+"#).unwrap());
static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"__URL_(?:[0-9a-f]+_)?\d+__").unwrap());
static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(.+)$").unwrap());

/// Matches MemOS MarkdownChunker's heuristic, including its small-document rule.
pub fn detect_malformed_headers(text: &str) -> bool {
    let levels: Vec<usize> = text
        .split('\n')
        .filter_map(|line| HEADER.captures(line.trim()).map(|capture| capture[1].len()))
        .collect();
    let total = levels.len();
    if total == 0 {
        return false;
    }
    let first_level = levels.iter().filter(|&&level| level == 1).count();
    if total > 5 {
        first_level as f64 / total as f64 > 0.9
    } else {
        first_level == total
    }
}

/// Preserve the first valid heading; increase subsequent levels, capped at six.
/// Like upstream, this scans all lines, including fenced code. It is deliberately
/// separate from Markdown parsing so consumers can disable automatic correction.
pub fn fix_header_hierarchy(text: &str) -> String {
    let mut first = true;
    text.split('\n')
        .map(|line| {
            if let Some(capture) = HEADER.captures(line.trim()) {
                let level = if first {
                    first = false;
                    capture[1].len()
                } else {
                    (capture[1].len() + 1).min(6)
                };
                format!("{} {}", "#".repeat(level), &capture[2])
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn prepare_markdown(text: &str, auto_fix_headers: bool) -> (String, Vec<(String, String)>) {
    let (protected, urls) = protect_urls(text);
    let prepared = if auto_fix_headers && detect_malformed_headers(&protected) {
        fix_header_hierarchy(&protected)
    } else {
        protected
    };
    (prepared, urls)
}

#[derive(Clone, Debug)]
pub struct MarkdownSection {
    pub content: String,
    /// Insertion order is significant: MemOS prefixes the ordered header values.
    pub headers: Vec<(String, String)>,
}

pub struct MarkdownHeaderSplitter {
    headers: Vec<(String, String)>,
    strip_headers: bool,
}
pub struct MarkdownChunker {
    headers: MarkdownHeaderSplitter,
    recursive: Option<(usize, usize)>,
    pub auto_fix_headers: bool,
}
impl MarkdownChunker {
    /// Constructor used by upstream multimodal utilities without a config object.
    /// Unlike MarkdownChunkerConfig, this path keeps headers by default.
    pub fn new(size: usize, overlap: usize, recursive: bool) -> Result<Self, &'static str> {
        let recursive = if recursive {
            crate::memos_recursive_chunker::RecursiveCharacterSplitter::new(size, overlap)?;
            Some((size, overlap))
        } else {
            None
        };
        let headers = vec![
            ("#".into(), "Header 1".into()),
            ("##".into(), "Header 2".into()),
            ("###".into(), "Header 3".into()),
        ];
        Ok(Self {
            headers: MarkdownHeaderSplitter::new(headers, false)?,
            recursive,
            auto_fix_headers: true,
        })
    }
    pub fn from_config(
        config: &poem_config::memos_reader_config::ChunkerConfigFactory,
    ) -> Result<Self, &'static str> {
        if config.backend != "markdown" {
            return Err("MarkdownChunker requires markdown backend");
        }
        let options = config
            .markdown
            .as_ref()
            .ok_or("missing markdown settings")?;
        let recursive = if options.recursive {
            let size = usize::try_from(config.common.chunk_size)
                .map_err(|_| "chunk_size must be positive")?;
            let overlap = usize::try_from(config.common.chunk_overlap)
                .map_err(|_| "chunk_overlap must be non-negative")?;
            crate::memos_recursive_chunker::RecursiveCharacterSplitter::new(size, overlap)?;
            Some((size, overlap))
        } else {
            None
        };
        Ok(Self {
            headers: MarkdownHeaderSplitter::new(
                options.headers_to_split_on.clone(),
                options.strip_headers,
            )?,
            recursive,
            auto_fix_headers: true,
        })
    }
    pub fn chunk(&self, text: &str) -> Vec<String> {
        match self.recursive {
            Some((size, overlap)) => self
                .headers
                .chunk_recursive(text, self.auto_fix_headers, size, overlap)
                .expect("sizes validated during construction"),
            None => self
                .headers
                .chunk_non_recursive(text, self.auto_fix_headers),
        }
    }
}
impl Default for MarkdownChunker {
    fn default() -> Self {
        Self::new(1000, 200, false).expect("valid upstream defaults")
    }
}

/// Native splitter pair used by MemOS read_multi_modal utilities.
/// Environment is explicit to avoid importing mutable global process settings.
pub struct DocumentTextSplitters {
    markdown: MarkdownChunker,
    plain: CharacterTextChunker,
}
impl DocumentTextSplitters {
    pub fn from_environment(
        environment: &std::collections::BTreeMap<String, String>,
    ) -> Result<Self, &'static str> {
        let parse = |name: &str, default| -> Result<usize, &'static str> {
            environment
                .get(name)
                .map(|value| {
                    value
                        .trim()
                        .parse()
                        .map_err(|_| "invalid file parser chunk setting")
                })
                .unwrap_or(Ok(default))
        };
        Self::new(
            parse("FILE_PARSER_CHUNK_SIZE", 1280)?,
            parse("FILE_PARSER_CHUNK_OVERLAP", 200)?,
        )
    }
    pub fn new(size: usize, overlap: usize) -> Result<Self, &'static str> {
        Ok(Self {
            markdown: MarkdownChunker::new(size, overlap, true)?,
            plain: CharacterTextChunker::new(size, overlap)?,
        })
    }
    pub fn chunk(&self, text: &str, is_markdown: bool) -> Vec<String> {
        if is_markdown {
            self.markdown.chunk(text)
        } else {
            self.plain.chunk(text)
        }
    }
}
impl MarkdownHeaderSplitter {
    pub fn new(
        mut headers: Vec<(String, String)>,
        strip_headers: bool,
    ) -> Result<Self, &'static str> {
        if headers.iter().any(|(separator, _)| separator.is_empty()) {
            return Err("header separator must not be empty");
        }
        headers.sort_by_key(|(separator, _)| std::cmp::Reverse(separator.chars().count()));
        Ok(Self {
            headers,
            strip_headers,
        })
    }
    /// Native MarkdownHeaderTextSplitter behavior used by MemOS's non-recursive path.
    pub fn split(&self, text: &str) -> Vec<MarkdownSection> {
        static NONPRINT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{C}\p{Z}]$").unwrap());
        let mut sections = Vec::new();
        let mut content = Vec::new();
        let mut current = Vec::new();
        let mut initial: Vec<(String, String)> = Vec::new();
        let mut stack: Vec<(usize, String)> = Vec::new();
        let mut fence: Option<&str> = None;
        for raw in text.split('\n') {
            let line: String = raw
                .trim()
                .chars()
                .filter(|c| *c == ' ' || !NONPRINT.is_match(&c.to_string()))
                .collect();
            if let Some(opening) = fence {
                if line.starts_with(opening) {
                    fence = None;
                }
            } else if line.starts_with("```") && line.matches("```").count() == 1 {
                fence = Some("```");
            } else if line.starts_with("~~~") {
                fence = Some("~~~");
            }
            if fence.is_some() {
                content.push(line);
                continue;
            }
            let matched = self.headers.iter().find(|(separator, _)| {
                line.strip_prefix(separator)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
            });
            if let Some((separator, name)) = matched {
                let level = separator.chars().filter(|c| *c == '#').count();
                while stack.last().is_some_and(|(previous, _)| *previous >= level) {
                    let (_, removed) = stack.pop().unwrap();
                    initial.retain(|(key, _)| key != &removed);
                }
                stack.push((level, name.clone()));
                let title = line[separator.len()..].trim().to_owned();
                if let Some((_, value)) = initial.iter_mut().find(|(key, _)| key == name) {
                    *value = title;
                } else {
                    initial.push((name.clone(), title));
                }
                if !content.is_empty() {
                    sections.push(MarkdownSection {
                        content: content.join("\n"),
                        headers: current.clone(),
                    });
                    content.clear();
                }
                if !self.strip_headers {
                    content.push(line);
                }
            } else if !line.is_empty() {
                content.push(line);
            } else if !content.is_empty() {
                sections.push(MarkdownSection {
                    content: content.join("\n"),
                    headers: current.clone(),
                });
                content.clear();
            }
            current = initial.clone();
        }
        if !content.is_empty() {
            sections.push(MarkdownSection {
                content: content.join("\n"),
                headers: current,
            });
        }
        let mut aggregated: Vec<MarkdownSection> = Vec::new();
        for section in sections {
            if let Some(last) = aggregated.last_mut() {
                let same = last.headers.len() == section.headers.len()
                    && last
                        .headers
                        .iter()
                        .all(|pair| section.headers.contains(pair));
                let parent = last.headers.len() < section.headers.len()
                    && !self.strip_headers
                    && last
                        .content
                        .rsplit('\n')
                        .next()
                        .is_some_and(|line| line.starts_with('#'));
                if same || parent {
                    last.content.push_str("  \n");
                    last.content.push_str(&section.content);
                    if parent {
                        last.headers = section.headers;
                    }
                    continue;
                }
            }
            aggregated.push(section);
        }
        aggregated
    }
    pub fn chunk_non_recursive(&self, text: &str, auto_fix_headers: bool) -> Vec<String> {
        let (prepared, urls) = prepare_markdown(text, auto_fix_headers);
        self.split(&prepared)
            .into_iter()
            .map(|section| {
                let context = section
                    .headers
                    .iter()
                    .map(|(_, value)| value.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                restore_urls(&format!("{context}\n{}", section.content), &urls)
            })
            .collect()
    }
    pub fn chunk_recursive(
        &self,
        text: &str,
        auto_fix_headers: bool,
        size: usize,
        overlap: usize,
    ) -> Result<Vec<String>, &'static str> {
        let splitter =
            crate::memos_recursive_chunker::RecursiveCharacterSplitter::new(size, overlap)?;
        let (prepared, urls) = prepare_markdown(text, auto_fix_headers);
        let mut output = Vec::new();
        let atoms: Vec<&str> = urls.iter().map(|(key, _)| key.as_str()).collect();
        for section in self.split(&prepared) {
            let context = section
                .headers
                .iter()
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            for part in splitter.split_with_atomic_literals(&section.content, &atoms) {
                output.push(restore_urls(&format!("{context}\n{part}"), &urls));
            }
        }
        Ok(output)
    }
}

pub fn protect_urls(text: &str) -> (String, Vec<(String, String)>) {
    let mut prefix = "__URL_".to_owned();
    if text.contains(&prefix) {
        loop {
            prefix = format!("__URL_{}_", &uuid::Uuid::new_v4().simple().to_string()[..8]);
            if !text.contains(&prefix) {
                break;
            }
        }
    }
    let mut urls = Vec::new();
    let protected = URL
        .replace_all(text, |capture: &regex::Captures<'_>| {
            let key = format!("{prefix}{}__", urls.len());
            urls.push((key.clone(), capture[0].to_owned()));
            key
        })
        .into_owned();
    (protected, urls)
}

pub fn restore_urls(text: &str, urls: &[(String, String)]) -> String {
    // A single substitution pass prevents placeholders inside restored URLs
    // from being interpreted as a second URL.
    PLACEHOLDER
        .replace_all(text, |capture: &regex::Captures<'_>| {
            urls.iter()
                .find(|(key, _)| key == &capture[0])
                .map(|(_, value)| value.clone())
                .unwrap_or_else(|| capture[0].to_owned())
        })
        .into_owned()
}

pub struct SimpleTextSplitter {
    size: usize,
    overlap: usize,
}
/// Native CharacterTextChunker used by MemOS's multimodal reader utilities.
/// The upstream generic ChunkerFactory does not register this implementation.
pub struct CharacterTextChunker {
    splitter: crate::memos_recursive_chunker::RecursiveCharacterSplitter,
}
impl CharacterTextChunker {
    pub fn new(size: usize, overlap: usize) -> Result<Self, &'static str> {
        Ok(Self {
            splitter: crate::memos_recursive_chunker::RecursiveCharacterSplitter::new(
                size, overlap,
            )?,
        })
    }
    pub fn from_config(
        config: &poem_config::memos_reader_config::ChunkerConfigFactory,
    ) -> Result<Self, &'static str> {
        if config.backend != "markdown" {
            return Err("CharacterTextChunker expects upstream MarkdownChunkerConfig");
        }
        let size =
            usize::try_from(config.common.chunk_size).map_err(|_| "chunk_size must be positive")?;
        let overlap = usize::try_from(config.common.chunk_overlap)
            .map_err(|_| "chunk_overlap must be non-negative")?;
        Self::new(size, overlap)
    }
    pub fn chunk(&self, text: &str) -> Vec<String> {
        let (protected, urls) = protect_urls(text);
        let atoms: Vec<&str> = urls.iter().map(|(key, _)| key.as_str()).collect();
        self.splitter
            .split_charactertext(&protected, &atoms)
            .into_iter()
            .map(|chunk| restore_urls(&chunk, &urls))
            .collect()
    }
}
impl Default for CharacterTextChunker {
    fn default() -> Self {
        Self::new(1000, 200).expect("valid upstream defaults")
    }
}
impl SimpleTextSplitter {
    pub fn new(size: usize, overlap: usize) -> Result<Self, &'static str> {
        if size == 0 {
            return Err("chunk_size must be greater than 0");
        }
        if overlap >= size {
            return Err("chunk_overlap must be smaller than chunk_size");
        }
        Ok(Self { size, overlap })
    }
    pub fn chunk(&self, text: &str) -> Vec<String> {
        let (protected, urls) = protect_urls(text);
        let chars: Vec<char> = protected.chars().collect();
        if chars.len() <= self.size {
            return if protected.trim().is_empty() {
                vec![]
            } else {
                vec![restore_urls(&protected, &urls)]
            };
        }
        let spans: Vec<(usize, usize)> = PLACEHOLDER
            .find_iter(&protected)
            .filter(|m| urls.iter().any(|(key, _)| key == m.as_str()))
            .map(|m| {
                (
                    protected[..m.start()].chars().count(),
                    protected[..m.end()].chars().count(),
                )
            })
            .collect();
        let mut output = Vec::new();
        let mut start = 0;
        while start < chars.len() {
            let mut end = start.saturating_add(self.size).min(chars.len());
            if end < chars.len() {
                for separator in ["\n\n", "\n", "。", "！", "？", ". ", "! ", "? ", " "] {
                    let window: String = chars[start..end].iter().collect();
                    if let Some(pos) = window.rfind(separator) {
                        let split =
                            start + window[..pos].chars().count() + separator.chars().count();
                        if split - start > self.overlap {
                            end = split;
                            break;
                        }
                    }
                }
                for &(a, b) in &spans {
                    if a < end && end < b {
                        end = if a - start > self.overlap { a } else { b };
                        break;
                    }
                }
            }
            let chunk: String = chars[start..end].iter().collect();
            if !chunk.trim().is_empty() {
                output.push(restore_urls(chunk.trim(), &urls));
            }
            if end >= chars.len() {
                break;
            }
            let mut next = (start + 1).max(end.saturating_sub(self.overlap));
            for &(a, b) in &spans {
                if a < next && next < b {
                    next = if a > start { a } else { b };
                    break;
                }
            }
            start = next;
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_multimodal_document_splitter_defaults_and_environment() {
        assert_eq!(
            MarkdownChunker::default().chunk("# Root\ntext"),
            vec!["Root\n# Root\ntext"]
        );
        let splitters = DocumentTextSplitters::from_environment(&Default::default()).unwrap();
        assert_eq!(
            splitters.chunk("# Root\ntext", true),
            vec!["Root\n# Root\ntext"]
        );
        assert_eq!(splitters.chunk("# Root\ntext", false), vec!["# Root\ntext"]);
        let mut environment = std::collections::BTreeMap::new();
        environment.insert("FILE_PARSER_CHUNK_SIZE".into(), "4".into());
        environment.insert("FILE_PARSER_CHUNK_OVERLAP".into(), "1".into());
        let splitters = DocumentTextSplitters::from_environment(&environment).unwrap();
        assert_eq!(
            splitters.chunk("中文测试文字", false),
            vec!["中文测试", "试文字"]
        );
        environment.insert("FILE_PARSER_CHUNK_SIZE".into(), "0".into());
        assert!(DocumentTextSplitters::from_environment(&environment).is_err());
        environment.insert("FILE_PARSER_CHUNK_SIZE".into(), "bad".into());
        assert!(DocumentTextSplitters::from_environment(&environment).is_err());
    }
    #[test]
    fn memos_charactertext_configuration_and_url_integrity() {
        assert_eq!(
            CharacterTextChunker::default().chunk("简短。文字！"),
            vec!["简短。文字！"]
        );
        assert!(CharacterTextChunker::new(0, 0).is_err());
        let config = poem_config::memos_reader_config::ChunkerConfigFactory::parse(
            &serde_json::json!({"backend":"markdown","config":{"chunk_size":6,"chunk_overlap":1}}),
        )
        .unwrap();
        let configured = CharacterTextChunker::from_config(&config).unwrap();
        assert_eq!(
            configured.chunk("甲乙丙。丁戊己。庚辛壬"),
            vec!["甲乙丙", "。丁戊己", "。庚辛壬"]
        );
        let url = "https://example.com/中文路径?query=test";
        for size in [1, 4, 8, 20] {
            let chunks = CharacterTextChunker::new(size, size / 2)
                .unwrap()
                .chunk(&format!("甲乙{url}丙丁"));
            assert!(chunks.iter().any(|chunk| chunk.contains(url)));
            assert!(chunks.iter().all(|chunk| !chunk.contains("__URL_")
                && (!chunk.contains("https://") || chunk.contains(url))));
        }
    }
    #[test]
    fn memos_markdown_configuration_executes_native_splitter() {
        use poem_config::memos_reader_config::ChunkerConfigFactory;
        let config = ChunkerConfigFactory::parse(&serde_json::json!({"backend":"markdown","config":{"recursive":true,"chunk_size":4,"chunk_overlap":1}})).unwrap();
        let chunker = MarkdownChunker::from_config(&config).unwrap();
        assert_eq!(
            chunker.chunk("# Root\n中文测试文字"),
            vec!["Root\n中文测试", "Root\n试文字"]
        );
        let invalid = ChunkerConfigFactory::parse(&serde_json::json!({"backend":"markdown","config":{"recursive":true,"chunk_size":4,"chunk_overlap":5}})).unwrap();
        assert!(MarkdownChunker::from_config(&invalid).is_err());
        let sentence =
            ChunkerConfigFactory::parse(&serde_json::json!({"backend":"sentence","config":{}}))
                .unwrap();
        assert!(MarkdownChunker::from_config(&sentence).is_err());
    }
    #[test]
    fn memos_markdown_sections_keep_context_and_fences() {
        let headers = vec![("#".into(), "H1".into()), ("##".into(), "H2".into())];
        let splitter = MarkdownHeaderSplitter::new(headers.clone(), true).unwrap();
        let text = "intro\n\n# Parent\nparagraph\n\nnext\n## Child\n```python\n# literal\n```\nchild\n# Other\nend";
        assert_eq!(
            splitter.chunk_non_recursive(text, false),
            vec![
                "\nintro",
                "Parent\nparagraph  \nnext",
                "Parent Child\n```python\n# literal\n```\nchild",
                "Other\nend"
            ]
        );
        let keep = MarkdownHeaderSplitter::new(headers, false).unwrap();
        assert_eq!(
            keep.chunk_non_recursive("# Parent\n## Child\nbody", false),
            vec!["Parent Child\n# Parent  \n## Child\nbody"]
        );
        assert!(splitter.split("# Empty").is_empty());
        assert_eq!(
            splitter.chunk_non_recursive("# Root\n# Child\nhttps://example.com/x", true),
            vec!["Root Child\nhttps://example.com/x"]
        );
        assert_eq!(
            splitter
                .chunk_recursive("# Root\n中文测试文字", false, 4, 1)
                .unwrap(),
            vec!["Root\n中文测试", "Root\n试文字"]
        );
        let url = "https://example.com/very/long/path";
        for size in [1, 4, 8, 20] {
            let text = format!("# Root\nAAAA{url}ZZZZ");
            let chunks = splitter
                .chunk_recursive(&text, false, size, size / 2)
                .unwrap();
            assert!(chunks.iter().any(|chunk| chunk.contains(url)));
            assert!(chunks.iter().all(|chunk| !chunk.contains("__URL_")
                && (!chunk.contains("https://") || chunk.contains(url))));
        }
    }
    #[test]
    fn memos_markdown_hierarchy_thresholds_and_preservation() {
        assert!(!detect_malformed_headers("plain\n#\n####### invalid"));
        assert!(detect_malformed_headers("# one"));
        assert!(detect_malformed_headers("# one\n # two "));
        assert!(!detect_malformed_headers("# one\n## two"));
        let exact_threshold = format!("{}## child", "# title\n".repeat(9));
        assert!(!detect_malformed_headers(&exact_threshold));
        let over_threshold = format!("{}## child", "# title\n".repeat(10));
        assert!(detect_malformed_headers(&over_threshold));
        assert_eq!(
            fix_header_hierarchy("  ## first  \n# second\n###### last\n#\nplain\n"),
            "## first\n## second\n###### last\n#\nplain\n"
        );
        let text = "# https://example.com/x\n# 第二节\n内容";
        let (prepared, urls) = prepare_markdown(text, true);
        assert_eq!(
            restore_urls(&prepared, &urls),
            "# https://example.com/x\n## 第二节\n内容"
        );
        let (prepared, urls) = prepare_markdown(text, false);
        assert_eq!(restore_urls(&prepared, &urls), text);
    }
    #[test]
    fn memos_simple_splitter_preserves_urls_and_unicode_boundaries() {
        assert!(SimpleTextSplitter::new(0, 0).is_err());
        assert!(SimpleTextSplitter::new(10, 10).is_err());
        let splitter = SimpleTextSplitter::new(100, 20).unwrap();
        assert!(splitter.chunk(" \n\t ").is_empty());
        assert_eq!(
            splitter.chunk(&"X".repeat(150)),
            vec!["X".repeat(100), "X".repeat(70)]
        );
        assert_eq!(
            SimpleTextSplitter::new(4, 1).unwrap().chunk("中文测试文字"),
            vec!["中文测试", "试文字"]
        );
        for text in [
            "literal __URL_0__ then https://example.com/x",
            "first https://a.example/__URL_1__ then https://b.example/path",
        ] {
            let (protected, urls) = protect_urls(text);
            assert!(urls.iter().all(|(key, _)| !text.contains(key)));
            assert_eq!(restore_urls(&protected, &urls), text);
        }
        let url = "https://example.com/very/long/path?query=one&other=two#fragment";
        for size in [1, 8, 20, 100, 200] {
            let text = format!("{}{} {}", "中".repeat(95), url, "尾".repeat(120));
            let chunks = SimpleTextSplitter::new(size, size / 5)
                .unwrap()
                .chunk(&text);
            assert!(chunks.iter().any(|c| c.contains(url)));
            assert!(
                chunks
                    .iter()
                    .all(|c| !c.contains("__URL_") && (!c.contains("https://") || c.contains(url)))
            );
            assert!(chunks.len() <= text.chars().count());
        }
    }
}
