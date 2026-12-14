//! MemOS's pinned LangChain recursive character splitting path, implemented natively.
//! See third_party/langchain-text-splitters for license and attribution.
use std::collections::VecDeque;

pub struct RecursiveCharacterSplitter {
    size: usize,
    overlap: usize,
}
impl RecursiveCharacterSplitter {
    pub fn new(size: usize, overlap: usize) -> Result<Self, &'static str> {
        if size == 0 {
            return Err("chunk_size must be greater than 0");
        }
        // LangChain permits equality; merging still makes progress by removing
        // old segments until the next segment fits.
        if overlap > size {
            return Err("chunk_overlap must not exceed chunk_size");
        }
        Ok(Self { size, overlap })
    }
    pub fn split(&self, text: &str) -> Vec<String> {
        self.split_with_atomic_literals(text, &[])
    }
    /// Protected URL placeholders must stay whole even at character fallback.
    /// An atomic literal can exceed the target size, just as a restored URL can.
    pub fn split_with_atomic_literals(&self, text: &str, atoms: &[&str]) -> Vec<String> {
        self.split_recursive(text, &["\n\n", "\n", " ", ""], atoms)
    }
    pub fn split_charactertext(&self, text: &str, atoms: &[&str]) -> Vec<String> {
        self.split_recursive(
            text,
            &["\n\n", "\n", "。", "！", "？", ". ", "! ", "? ", " ", ""],
            atoms,
        )
    }
    fn split_recursive(&self, text: &str, separators: &[&str], atoms: &[&str]) -> Vec<String> {
        let index = separators
            .iter()
            .position(|sep| sep.is_empty() || text.contains(sep))
            .unwrap_or(separators.len() - 1);
        let separator = separators[index];
        let splits: Vec<String> = if separator.is_empty() {
            let mut output = Vec::new();
            let mut rest = text;
            while !rest.is_empty() {
                let length = atoms
                    .iter()
                    .filter(|atom| !atom.is_empty() && rest.starts_with(**atom))
                    .map(|atom| atom.len())
                    .max()
                    .unwrap_or_else(|| rest.chars().next().unwrap().len_utf8());
                output.push(rest[..length].to_owned());
                rest = &rest[length..];
            }
            output
        } else {
            // Keep each literal separator at the start of its following segment.
            let starts: Vec<usize> = text.match_indices(separator).map(|(pos, _)| pos).collect();
            let mut output = Vec::new();
            let mut start = 0;
            for pos in starts {
                if pos > start {
                    output.push(text[start..pos].to_owned());
                }
                start = pos;
            }
            if start < text.len() {
                output.push(text[start..].to_owned());
            }
            output
        };
        let mut result = Vec::new();
        let mut good = Vec::new();
        for split in splits {
            if split.chars().count() < self.size {
                good.push(split);
            } else {
                result.extend(self.merge(std::mem::take(&mut good)));
                if index + 1 == separators.len() {
                    result.push(split);
                } else {
                    result.extend(self.split_recursive(&split, &separators[index + 1..], atoms));
                }
            }
        }
        result.extend(self.merge(good));
        result
    }
    fn merge(&self, splits: Vec<String>) -> Vec<String> {
        let mut docs = Vec::new();
        let mut current: VecDeque<(String, usize)> = VecDeque::new();
        let mut total = 0;
        for split in splits {
            let length = split.chars().count();
            if total + length > self.size && !current.is_empty() {
                Self::emit(&current, &mut docs);
                while total > self.overlap || (total + length > self.size && total > 0) {
                    total -= current.pop_front().unwrap().1;
                }
            }
            current.push_back((split, length));
            total += length;
        }
        Self::emit(&current, &mut docs);
        docs
    }
    fn emit(current: &VecDeque<(String, usize)>, output: &mut Vec<String>) {
        let joined: String = current.iter().map(|(text, _)| text.as_str()).collect();
        let trimmed = joined.trim();
        if !trimmed.is_empty() {
            output.push(trimmed.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memos_recursive_upstream_function_golden() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-recursive-golden.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            let splitter = RecursiveCharacterSplitter::new(
                case["size"].as_u64().unwrap() as usize,
                case["overlap"].as_u64().unwrap() as usize,
            )
            .unwrap();
            let chunks = if case["charactertext"].as_bool().unwrap_or(false) {
                splitter.split_charactertext(case["text"].as_str().unwrap(), &[])
            } else {
                splitter.split(case["text"].as_str().unwrap())
            };
            assert_eq!(
                serde_json::to_value(chunks).unwrap(),
                case["chunks"],
                "case: {case}"
            );
        }
    }
    #[test]
    fn memos_recursive_character_boundaries_and_overlap() {
        assert!(RecursiveCharacterSplitter::new(0, 0).is_err());
        assert!(RecursiveCharacterSplitter::new(4, 5).is_err());
        let splitter = RecursiveCharacterSplitter::new(4, 1).unwrap();
        assert_eq!(splitter.split("中文测试文字"), vec!["中文测试", "试文字"]);
        assert_eq!(splitter.split("abcdefghij"), vec!["abcd", "defg", "ghij"]);
        assert!(splitter.split(" \n\t ").is_empty());
        assert_eq!(
            RecursiveCharacterSplitter::new(4, 4)
                .unwrap()
                .split("abcdef"),
            vec!["abcd", "bcde", "cdef"]
        );
        assert_eq!(
            RecursiveCharacterSplitter::new(12, 3)
                .unwrap()
                .split("one two three four five"),
            vec!["one two", "three four", "five"]
        );
    }
}
