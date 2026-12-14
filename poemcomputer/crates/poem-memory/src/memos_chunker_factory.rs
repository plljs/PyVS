//! Native MemOS ChunkerFactory shared by all application frontends.
use poem_config::memos_reader_config::ChunkerConfigFactory;

pub enum Chunker {
    Sentence(ChunkerConfigFactory),
    Markdown(crate::memos_chunker::MarkdownChunker),
}

impl Chunker {
    pub fn from_config(config: &ChunkerConfigFactory) -> Result<Self, String> {
        match config.backend.as_str() {
            "sentence" => {
                if !matches!(
                    config.common.tokenizer_or_token_counter.as_str(),
                    "gpt2" | "character"
                ) {
                    return Err(format!(
                        "unsupported native sentence tokenizer: {}",
                        config.common.tokenizer_or_token_counter
                    ));
                }
                // Validate limits during construction, before any reader model requests.
                let size = usize::try_from(config.common.chunk_size)
                    .map_err(|_| "invalid sentence chunk size")?;
                let overlap = usize::try_from(config.common.chunk_overlap)
                    .map_err(|_| "invalid sentence chunk overlap")?;
                let minimum = usize::try_from(config.common.min_sentences_per_chunk)
                    .map_err(|_| "invalid minimum sentence count")?;
                crate::memos_sentence_chunker::merge_sentences(&[], size, overlap, minimum, |_| 0)?;
                Ok(Self::Sentence(config.clone()))
            }
            "markdown" => crate::memos_chunker::MarkdownChunker::from_config(config)
                .map(Self::Markdown)
                .map_err(str::to_owned),
            backend => Err(format!("Invalid chunker backend: {backend}")),
        }
    }

    pub fn chunk(&self, text: &str) -> Result<Vec<String>, String> {
        match self {
            Self::Sentence(config) => {
                crate::memos_sentence_chunker::chunk_from_config(text, config)
            }
            Self::Markdown(chunker) => Ok(chunker.chunk(text)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn factory_dispatch_matches_native_backends() {
        for backend in ["sentence", "markdown"] {
            let config = ChunkerConfigFactory::parse(&serde_json::json!({"backend": backend,"config": {"chunk_size": 20,"chunk_overlap": 0}})).unwrap();
            let text = "# Introduction\nFirst long sentence. Second long sentence.\n## Next\nLast long sentence.";
            let actual = Chunker::from_config(&config).unwrap().chunk(text).unwrap();
            let expected = if backend == "sentence" {
                crate::memos_sentence_chunker::chunk_from_config(text, &config).unwrap()
            } else {
                crate::memos_chunker::MarkdownChunker::from_config(&config)
                    .unwrap()
                    .chunk(text)
            };
            assert_eq!(actual, expected);
        }
    }
    #[test]
    fn invalid_config_rejected_at_construction() {
        let mut config =
            ChunkerConfigFactory::parse(&serde_json::json!({"backend":"sentence","config":{}}))
                .unwrap();
        config.common.chunk_size = 0;
        assert!(Chunker::from_config(&config).is_err());
        config.common.chunk_size = 512;
        config.common.tokenizer_or_token_counter = "missing".into();
        assert!(Chunker::from_config(&config).is_err());
        config.backend = "missing".into();
        assert!(Chunker::from_config(&config).is_err());
    }
}
