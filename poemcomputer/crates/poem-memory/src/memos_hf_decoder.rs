//! Concrete native CPU model/tokenizer binding for HF generation and KV build.
use crate::{
    memos_hf_cache::Cache, memos_hf_generation::Decoder, memos_hf_model::Model,
    memos_hf_tokenizer::ChatTokenizer,
};

pub struct NativeDecoder {
    model: Model,
    tokenizer: ChatTokenizer,
}
impl NativeDecoder {
    pub fn load(directory: &std::path::Path, identity: String) -> Result<Self, String> {
        // Reject malformed/missing tokenizer assets before loading large weights.
        let tokenizer = ChatTokenizer::load(directory)?;
        let model = Model::load(directory, identity)?;
        Ok(Self { model, tokenizer })
    }
}
impl Decoder for NativeDecoder {
    type Cache = Cache;
    fn encode_chat(
        &self,
        messages: &serde_json::Value,
        generation_prompt: bool,
        special_tokens: bool,
    ) -> Result<Vec<u32>, String> {
        self.tokenizer
            .encode_chat(messages, generation_prompt, special_tokens)
    }
    fn forward(
        &mut self,
        tokens: &[u32],
        cache: Option<Cache>,
    ) -> Result<(Vec<f64>, Cache), String> {
        self.model.forward(tokens, cache.as_ref())
    }
    fn decode(&self, tokens: &[u32]) -> Result<String, String> {
        self.tokenizer.decode(tokens)
    }
    fn eos_token(&self) -> Option<u32> {
        self.tokenizer.eos_token()
    }
    fn cleans_tokenization_spaces(&self) -> bool {
        self.tokenizer.cleans_tokenization_spaces()
    }
    fn is_generation_eos(&self, token: u32) -> bool {
        self.tokenizer.is_generation_eos(token)
    }
    fn generation_config(&self) -> serde_json::Value {
        self.tokenizer.generation_config()
    }
}
