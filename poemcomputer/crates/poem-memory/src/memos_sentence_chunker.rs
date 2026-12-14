//! Native sentence assembly from Chonkie 1.6.4 used by MemOS.
#[path = "../third_party/chonkie-core/merge.rs"]
pub mod core;
/// Chonkie 1.6.4 default delimiters include their trailing space; minimum
/// sentence length is measured in UTF-8 bytes by its Rust core.
pub fn split_sentences(text: &str) -> Vec<String> {
    let patterns = [". ", "! ", "? ", "\n"];
    let mut ranges = Vec::new();
    let mut start = 0;
    let mut scan = 0;
    while scan < text.len() {
        let next = patterns
            .iter()
            .filter_map(|pattern| {
                text[scan..]
                    .find(pattern)
                    .map(|offset| (scan + offset, pattern.len()))
            })
            .min_by_key(|(offset, _)| *offset);
        let Some((offset, length)) = next else {
            break;
        };
        let end = offset + length;
        ranges.push((start, end));
        start = end;
        scan = end;
    }
    if start < text.len() {
        ranges.push((start, text.len()));
    }
    let mut result = Vec::new();
    let mut accum: Option<(usize, usize)> = None;
    for (start, end) in ranges {
        if start == end {
            continue;
        }
        match accum {
            None => accum = Some((start, end)),
            Some((old_start, old_end)) if old_end - old_start < 12 || end - start < 12 => {
                accum = Some((old_start, end))
            }
            Some((old_start, old_end)) => {
                result.push(text[old_start..old_end].into());
                accum = Some((start, end));
            }
        }
    }
    if let Some((start, end)) = accum {
        result.push(text[start..end].into());
    }
    result
}
pub fn chunk_from_config(
    text: &str,
    config: &poem_config::memos_reader_config::ChunkerConfigFactory,
) -> Result<Vec<String>, String> {
    if config.backend != "sentence" {
        return Err("sentence chunker backend required".into());
    }
    if !matches!(
        config.common.tokenizer_or_token_counter.as_str(),
        "character" | "gpt2"
    ) {
        return Err("unsupported native sentence tokenizer".into());
    }
    let size =
        usize::try_from(config.common.chunk_size).map_err(|_| "invalid sentence chunk size")?;
    let overlap = usize::try_from(config.common.chunk_overlap)
        .map_err(|_| "invalid sentence chunk overlap")?;
    let minimum = usize::try_from(config.common.min_sentences_per_chunk)
        .map_err(|_| "invalid minimum sentence count")?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let (protected, urls) = crate::memos_chunker::protect_urls(text);
    let sentences = split_sentences(&protected);
    let counts = sentences
        .iter()
        .map(|text| {
            let count = if config.common.tokenizer_or_token_counter == "gpt2" {
                crate::memos_gpt2::count(text)?
            } else {
                text.chars().count()
            };
            Ok((text.as_str(), count))
        })
        .collect::<Result<std::collections::HashMap<_, _>, String>>()?;
    merge_sentences(&sentences, size, overlap, minimum, |text| counts[text]).map(|chunks| {
        chunks
            .iter()
            .map(|chunk| crate::memos_chunker::restore_urls(chunk, &urls))
            .collect()
    })
}
pub fn merge_sentences(
    sentences: &[String],
    size: usize,
    overlap: usize,
    minimum: usize,
    count: impl Fn(&str) -> usize,
) -> Result<Vec<String>, String> {
    if size == 0 || overlap >= size || minimum == 0 {
        return Err("invalid sentence chunk limits".into());
    }
    let counts = sentences
        .iter()
        .map(|sentence| count(sentence))
        .collect::<Vec<_>>();
    counts
        .iter()
        .try_fold(0usize, |total, count| total.checked_add(*count))
        .ok_or("sentence token count overflow")?;
    let mut output = Vec::new();
    let mut pos = 0;
    while pos < sentences.len() {
        let mut end = pos
            + core::find_merge_indices(&counts[pos..], size)
                .first()
                .copied()
                .unwrap_or(sentences.len() - pos);
        if end - pos < minimum {
            end = pos.saturating_add(minimum).min(sentences.len());
        }
        output.push(sentences[pos..end].concat());
        if overlap > 0 && end < sentences.len() {
            let mut tokens = 0usize;
            let mut index = end - 1;
            while index > pos {
                let next = tokens
                    .checked_add(counts[index])
                    .and_then(|n| n.checked_add(1))
                    .ok_or("sentence overlap count overflow")?;
                if next > overlap {
                    break;
                }
                tokens = next;
                index -= 1;
            }
            pos = index + 1;
        } else {
            pos = end;
        }
    }
    Ok(output)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_keeps_sentence_boundaries_overlap_and_minimum() {
        let sentences = ["aa ", "bb ", "cc ", "dd "].map(str::to_string);
        assert_eq!(
            merge_sentences(&sentences, 6, 4, 1, |text| text.len()).unwrap(),
            vec!["aa bb ", "bb cc ", "cc dd "]
        );
        assert_eq!(
            merge_sentences(&sentences, 2, 0, 2, |text| text.len()).unwrap(),
            vec!["aa bb ", "cc dd "]
        );
        assert!(merge_sentences(&sentences, 3, 3, 1, |text| text.len()).is_err());
        assert!(merge_sentences(&sentences, 4, 0, 1, |_| usize::MAX).is_err());
    }
    #[test]
    fn default_delimiters_preserve_unicode_bytes_and_merge_short_sentences() {
        let text =
            "First long sentence. Second long sentence! Third long sentence? Last long sentence.";
        let sentences = split_sentences(text);
        assert_eq!(sentences.len(), 4);
        assert_eq!(sentences.concat(), text);
        assert_eq!(
            split_sentences("Hi. X. Long enough sentence."),
            vec!["Hi. X. Long enough sentence."]
        );
        assert_eq!(
            split_sentences("中文文档第一句\n中文文档第二句😀"),
            vec!["中文文档第一句\n", "中文文档第二句😀"]
        );
        let config=poem_config::memos_reader_config::ChunkerConfigFactory::parse(&serde_json::json!({"backend":"sentence","config":{"tokenizer_or_token_counter":"character","chunk_size":25,"chunk_overlap":0}})).unwrap();
        let text =
            "First long sentence. Read https://example.test/path?q=1 next. Last long sentence.";
        let chunks = chunk_from_config(text, &config).unwrap();
        assert_eq!(chunks.concat(), text);
        assert!(
            chunks
                .iter()
                .any(|chunk| chunk.contains("https://example.test/path?q=1"))
        );
        assert!(!chunks.concat().contains("__URL_"));
    }
}
