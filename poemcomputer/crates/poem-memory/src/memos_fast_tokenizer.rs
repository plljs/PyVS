//! MemOS FastTokenizer and default stopwords (Apache-2.0 adaptation).
use std::{collections::HashSet, sync::OnceLock};

pub struct FastTokenizer {
    pub use_jieba: bool,
    pub use_stopwords: bool,
}
impl Default for FastTokenizer {
    fn default() -> Self {
        Self {
            use_jieba: true,
            use_stopwords: true,
        }
    }
}
pub fn stopwords() -> &'static HashSet<String> {
    static WORDS: OnceLock<HashSet<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        serde_json::from_str(include_str!("data/memos-stopwords.json"))
            .expect("checked-in upstream stopwords")
    })
}
impl FastTokenizer {
    pub fn tokenize(&self, text: &str) -> Vec<String> {
        let chinese = text
            .chars()
            .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
            .count();
        let mut tokens = if chinese as f64 / text.chars().count().max(1) as f64 > 0.3 {
            if self.use_jieba {
                static JIEBA: OnceLock<jieba_rs::Jieba> = OnceLock::new();
                JIEBA
                    .get_or_init(jieba_rs::Jieba::new)
                    .cut(text, true)
                    .into_iter()
                    .map(|t| t.word.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect()
            } else {
                text.chars()
                    .map(|c| c.to_string())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect()
            }
        } else {
            self.tokenize_english_raw(text)
        };
        if self.use_stopwords {
            tokens.retain(|s| !stopwords().contains(s) && !s.trim().is_empty());
        }
        tokens
    }
    fn tokenize_english_raw(&self, text: &str) -> Vec<String> {
        static PATTERN: OnceLock<regex::Regex> = OnceLock::new();
        PATTERN
            .get_or_init(|| regex::Regex::new(r"\b[a-zA-Z0-9]+\b").unwrap())
            .find_iter(&text.to_lowercase())
            .map(|m| m.as_str().to_owned())
            .collect()
    }
    pub fn tokenize_english(&self, text: &str) -> Vec<String> {
        let mut tokens = self.tokenize_english_raw(text);
        if self.use_stopwords {
            tokens.retain(|s| !stopwords().contains(s));
        }
        tokens
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_python_tokenizer_reference() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/memos-tokenizer-reference.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let tokenizer = FastTokenizer {
                use_jieba: case["use_jieba"].as_bool().unwrap(),
                use_stopwords: case["use_stopwords"].as_bool().unwrap(),
            };
            assert_eq!(
                serde_json::to_value(tokenizer.tokenize(case["text"].as_str().unwrap())).unwrap(),
                case["expected"],
                "{case}"
            );
        }
    }
}
