//! Native HF generation orchestration. Cache values must be real runtime tensors.
use poem_config::memos_llm::BaseLlmConfig;
use rand::Rng;
use serde_json::{Value, json};

/// Model/tokenizer boundary; implementations own actual model weights and KV.
pub trait Decoder {
    type Cache;
    fn encode_chat(
        &self,
        messages: &Value,
        generation_prompt: bool,
        special_tokens: bool,
    ) -> Result<Vec<u32>, String>;
    fn forward(
        &mut self,
        tokens: &[u32],
        cache: Option<Self::Cache>,
    ) -> Result<(Vec<f64>, Self::Cache), String>;
    fn decode(&self, tokens: &[u32]) -> Result<String, String>;
    fn cleans_tokenization_spaces(&self) -> bool {
        false
    }
    fn eos_token(&self) -> Option<u32>;
    fn is_generation_eos(&self, token: u32) -> bool {
        self.eos_token() == Some(token)
    }
    fn generation_config(&self) -> Value {
        Value::Null
    }
}

pub struct Generation<C> {
    pub text: String,
    pub tokens: Vec<u32>,
    /// HF's generation loop caches the prompt and all generated tokens except
    /// the last selected token, which has not yet been forwarded.
    pub cache: C,
    pub stopped_on_eos: bool,
}

pub fn generate<D: Decoder>(
    decoder: &mut D,
    messages: &Value,
    cache: Option<D::Cache>,
    common: &BaseLlmConfig,
    provider: &poem_config::memos_llm::HuggingFaceConfig,
    rng: &mut impl Rng,
) -> Result<Generation<D::Cache>, String> {
    generate_inner(decoder, messages, cache, common, provider, rng, None)
}

/// Decode cumulative IDs to preserve split UTF-8 bytes across token boundaries.
/// Returning false from emit stops further model forwards immediately.
pub fn generate_stream<D: Decoder>(
    decoder: &mut D,
    messages: &Value,
    cache: Option<D::Cache>,
    common: &BaseLlmConfig,
    provider: &poem_config::memos_llm::HuggingFaceConfig,
    rng: &mut impl Rng,
    emit: &mut dyn FnMut(&str) -> bool,
) -> Result<Generation<D::Cache>, String> {
    generate_inner(decoder, messages, cache, common, provider, rng, Some(emit))
}

fn generate_inner<D: Decoder>(
    decoder: &mut D,
    messages: &Value,
    cache: Option<D::Cache>,
    common: &BaseLlmConfig,
    provider: &poem_config::memos_llm::HuggingFaceConfig,
    rng: &mut impl Rng,
    mut emit: Option<&mut dyn FnMut(&str) -> bool>,
) -> Result<Generation<D::Cache>, String> {
    let limit = usize::try_from(common.max_tokens)
        .ok()
        .filter(|limit| *limit > 0)
        .ok_or("HF output token limit must be positive")?;
    // Cached generation tokenizes the query without adding special tokens.
    // Upstream full non-streaming model.generate uses GenerationConfig EOS;
    // the manual streaming/cache loops check tokenizer.eos_token_id instead.
    let use_generation_eos = cache.is_none() && emit.is_none();
    if use_generation_eos && provider.do_sample {
        if !common.top_p.is_finite() || common.top_p <= 0.0 || common.top_p > 1.0 {
            return Err("HF full-generation top_p must be in (0, 1]".into());
        }
        if common.top_k < 0 {
            return Err("HF full-generation top_k must be nonnegative".into());
        }
    }
    let prompt = decoder.encode_chat(messages, provider.add_generation_prompt, cache.is_none())?;
    if prompt.is_empty() {
        return Err("HF prompt must contain tokens".into());
    }
    let generation_config = decoder.generation_config();
    let max_time = if use_generation_eos {
        generation_config
            .get("max_time")
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_f64()
                    .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                    .ok_or("HF max_time must be finite and positive")
            })
            .transpose()?
    } else {
        None
    };
    // Transformers evaluates the time criterion after a generation step. It
    // does not interrupt a model forward already in progress.
    let started = std::time::Instant::now();
    let (mut logits, mut cache) = decoder.forward(&prompt, cache)?;
    let mut tokens = Vec::new();
    let mut stopped_on_eos = false;
    let mut emitted = String::new();
    let mut cancelled = false;
    for step in 0..limit {
        if use_generation_eos {
            process_generation_logits(
                decoder,
                &generation_config,
                &prompt,
                &tokens,
                limit,
                &mut logits,
            )?;
        }
        let token = if use_generation_eos {
            crate::memos_hf_sampling::select_token_with_generation_config(
                &logits,
                common,
                provider.do_sample,
                &generation_config,
                rng,
            )?
        } else {
            crate::memos_hf_sampling::select_token(&logits, common, provider.do_sample, rng)?
        };
        let token = u32::try_from(token).map_err(|_| "HF token ID exceeds u32")?;
        let eos = if use_generation_eos {
            decoder.is_generation_eos(token)
        } else {
            decoder.eos_token() == Some(token)
        };
        // _generate_with_cache stores the selected EOS; full model.generate
        // also returns its terminating token, while decode skips special IDs.
        tokens.push(token);
        if let Some(callback) = emit.as_mut() {
            let decoded = decoder.decode(&tokens)?;
            let mut stable = stable_stream_text(&decoded, common.remove_think_prefix);
            if decoder.cleans_tokenization_spaces() {
                // Cleanup may attach a following contraction/punctuation to
                // the last word. Hold that unfinished suffix until it is safe.
                stable = cleanup_stream_prefix(&stable);
            }
            if !stable.starts_with(&emitted) {
                return Err("HF tokenizer revised already emitted text".into());
            }
            if stable.len() > emitted.len() {
                if !callback(&stable[emitted.len()..]) {
                    cancelled = true;
                    break;
                }
                emitted = stable;
            }
        }
        if eos {
            stopped_on_eos = true;
            break;
        }
        if max_time.is_some_and(|seconds| started.elapsed().as_secs_f64() > seconds) {
            break;
        }
        if step + 1 < limit {
            let next = decoder.forward(&[token], Some(cache))?;
            logits = next.0;
            cache = next.1;
        }
    }
    let text = decoder.decode(&tokens)?;
    let text = if common.remove_think_prefix {
        crate::memos_openai::remove_thinking_tags(&text)
    } else {
        text
    };
    if let Some(callback) = emit.as_mut().filter(|_| !cancelled) {
        if !text.starts_with(&emitted) {
            return Err("HF final decoding revised emitted text".into());
        }
        if text.len() > emitted.len() {
            callback(&text[emitted.len()..]);
        }
    }
    Ok(Generation {
        text,
        tokens,
        cache,
        stopped_on_eos,
    })
}

/// Process the inherited model.generate settings only. The upstream manual
/// cached/streaming loops intentionally do not use these processors.
fn process_generation_logits<D: Decoder>(
    decoder: &D,
    config: &Value,
    prompt: &[u32],
    generated: &[u32],
    limit: usize,
    logits: &mut [f64],
) -> Result<(), String> {
    let integer = |name: &str| -> Result<usize, String> {
        match config.get(name).filter(|value| !value.is_null()) {
            None => Ok(0),
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| format!("HF {name} must be a nonnegative integer")),
        }
    };
    let history: Vec<u32> = prompt.iter().chain(generated).copied().collect();
    // The JSON form of GenerationConfig.sequence_bias is [[token_ids, bias], ...].
    // Apply additive biases before repetition penalties and masking processors.
    if let Some(entries) = config.get("sequence_bias").filter(|value| !value.is_null()) {
        for entry in entries
            .as_array()
            .ok_or("HF sequence_bias must be a list")?
        {
            let pair = entry
                .as_array()
                .filter(|pair| pair.len() == 2)
                .ok_or("HF sequence bias must contain token IDs and a bias")?;
            let ids = pair[0]
                .as_array()
                .filter(|ids| !ids.is_empty())
                .ok_or("HF sequence bias requires a nonempty token list")?
                .iter()
                .map(|id| {
                    id.as_u64()
                        .and_then(|id| usize::try_from(id).ok())
                        .filter(|id| *id < logits.len())
                        .ok_or("HF sequence bias token exceeds vocabulary")
                })
                .collect::<Result<Vec<_>, _>>()?;
            let bias = pair[1]
                .as_f64()
                .filter(|bias| bias.is_finite())
                .ok_or("HF sequence bias must be finite")?;
            // Transformers only considers multi-token sequences once the
            // context contains at least as many IDs as the whole sequence.
            let matches = ids.len() == 1
                || (history.len() >= ids.len()
                    && history[history.len() - (ids.len() - 1)..]
                        .iter()
                        .map(|id| *id as usize)
                        .eq(ids[..ids.len() - 1].iter().copied()));
            if matches {
                logits[*ids.last().unwrap()] += bias;
            }
        }
    }
    let penalty = match config.get("repetition_penalty") {
        None | Some(Value::Null) => 1.0,
        Some(value) => value
            .as_f64()
            .filter(|n| n.is_finite() && *n > 0.0)
            .ok_or("HF repetition_penalty must be finite and positive")?,
    };
    if penalty != 1.0 {
        let unique: std::collections::HashSet<_> = history.iter().copied().collect();
        for token in unique {
            let score = logits
                .get_mut(token as usize)
                .ok_or("HF history token exceeds vocabulary")?;
            *score = if *score < 0.0 {
                *score * penalty
            } else {
                *score / penalty
            };
        }
    }
    let n = integer("no_repeat_ngram_size")?;
    if n > 0 && history.len() >= n - 1 {
        let prefix = &history[history.len() - (n - 1)..];
        for window in history.windows(n) {
            if &window[..n - 1] == prefix {
                let score = logits
                    .get_mut(window[n - 1] as usize)
                    .ok_or("HF ngram token exceeds vocabulary")?;
                *score = f64::NEG_INFINITY;
            }
        }
    }
    if let Some(words) = config.get("bad_words_ids").filter(|value| !value.is_null()) {
        for word in words
            .as_array()
            .ok_or("HF bad_words_ids must be a list of token lists")?
        {
            let ids = word
                .as_array()
                .filter(|ids| !ids.is_empty())
                .ok_or("HF bad word must contain tokens")?
                .iter()
                .map(|value| {
                    value
                        .as_u64()
                        .and_then(|id| u32::try_from(id).ok())
                        .ok_or("HF bad word token must be a u32")
                })
                .collect::<Result<Vec<_>, _>>()?;
            // Transformers ignores singleton EOS bad words.
            if ids.len() == 1 && decoder.is_generation_eos(ids[0]) {
                continue;
            }
            if history.ends_with(&ids[..ids.len() - 1]) {
                *logits
                    .get_mut(*ids.last().unwrap() as usize)
                    .ok_or("HF bad word token exceeds vocabulary")? = f64::NEG_INFINITY;
            }
        }
    }
    if history.len() < integer("min_length")? || generated.len() < integer("min_new_tokens")? {
        for (id, score) in logits.iter_mut().enumerate() {
            if u32::try_from(id).is_ok_and(|id| decoder.is_generation_eos(id)) {
                *score = f64::NEG_INFINITY;
            }
        }
    }
    // Transformers applies forced BOS/EOS before global and beginning suppression.
    let force = if history.len() == 1 {
        config.get("forced_bos_token_id")
    } else {
        None
    };
    let force = if generated.len() + 1 == limit {
        config
            .get("forced_eos_token_id")
            .filter(|value| !value.is_null())
            .or(force)
    } else {
        force
    };
    if let Some(value) = force.filter(|value| !value.is_null()) {
        let ids = value
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![value.clone()]);
        if ids.is_empty() {
            return Err("HF forced token list must not be empty".into());
        }
        let ids = ids
            .iter()
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|id| usize::try_from(id).ok())
                    .filter(|id| *id < logits.len())
                    .ok_or("HF forced token exceeds vocabulary")
            })
            .collect::<Result<Vec<_>, _>>()?;
        logits.fill(f64::NEG_INFINITY);
        for id in ids {
            logits[id] = 0.0;
        }
    }
    if let Some(value) = config
        .get("exponential_decay_length_penalty")
        .filter(|value| !value.is_null())
    {
        let pair = value
            .as_array()
            .filter(|pair| pair.len() == 2)
            .ok_or("HF exponential decay penalty requires [start, factor]")?;
        let start = pair[0]
            .as_u64()
            .and_then(|start| usize::try_from(start).ok())
            .ok_or("HF exponential decay start must be nonnegative")?;
        let factor = pair[1]
            .as_f64()
            .filter(|factor| factor.is_finite() && *factor > 0.0)
            .ok_or("HF exponential decay factor must be finite and positive")?;
        if generated.len() > start {
            let adjustment = factor.powf((generated.len() - start) as f64) - 1.0;
            if !adjustment.is_finite() {
                return Err("HF exponential decay penalty overflowed".into());
            }
            for (id, score) in logits.iter_mut().enumerate() {
                if u32::try_from(id).is_ok_and(|id| decoder.is_generation_eos(id)) {
                    *score += score.abs() * adjustment;
                }
            }
        }
    }
    let begin_offset = usize::from(
        prompt.len() == 1
            && config
                .get("forced_bos_token_id")
                .is_some_and(|value| !value.is_null()),
    );
    for name in ["suppress_tokens", "begin_suppress_tokens"] {
        if name == "begin_suppress_tokens" && generated.len() != begin_offset {
            continue;
        }
        if let Some(values) = config.get(name).filter(|value| !value.is_null()) {
            for value in values
                .as_array()
                .ok_or_else(|| format!("HF {name} must be a token list"))?
            {
                let id = value
                    .as_u64()
                    .and_then(|id| usize::try_from(id).ok())
                    .ok_or("HF suppressed token must be nonnegative")?;
                *logits
                    .get_mut(id)
                    .ok_or("HF suppressed token exceeds vocabulary")? = f64::NEG_INFINITY;
            }
        }
    }
    Ok(())
}

fn stable_stream_text(text: &str, remove_thinking: bool) -> String {
    // Byte-level decoders may temporarily end in U+FFFD until subsequent IDs
    // complete the codepoint. Hold that suffix until it can be decoded fully.
    let text = text.split('\u{fffd}').next().unwrap_or("");
    if remove_thinking {
        if "<think>".starts_with(text)
            || (text.starts_with("<think>") && !text.contains("</think>"))
        {
            return String::new();
        }
        crate::memos_openai::remove_thinking_tags(text)
            .trim_end()
            .to_owned()
    } else {
        text.to_owned()
    }
}

fn cleanup_stream_prefix(text: &str) -> String {
    let text = text.trim_end();
    if let Some(boundary) = text.rfind(char::is_whitespace) {
        let suffix = text[boundary..].trim_start();
        let prefix = text[..boundary].trim_end();
        if suffix == "n" || suffix == "n'" || suffix.starts_with('\'') {
            prefix
                .rfind(char::is_whitespace)
                .map(|boundary| prefix[..boundary].trim_end().to_owned())
                .unwrap_or_default()
        } else {
            prefix.to_owned()
        }
    } else {
        String::new()
    }
}

#[cfg(test)]
mod cleanup_stream_tests {
    #[test]
    fn cleaned_contractions_and_punctuation_preserve_emitted_prefix() {
        let mut emitted = String::new();
        for decoded in [
            "We",
            "We do",
            "We do ",
            "We do n",
            "We do n'",
            "We don't",
            "We don't wait",
            "We don't wait.",
        ] {
            let next = super::cleanup_stream_prefix(decoded);
            assert!(
                next.starts_with(&emitted),
                "{decoded:?} revised {emitted:?}"
            );
            emitted = next;
        }
        assert!("We don't wait.".starts_with(&emitted));
    }
}

/// Normalize the input forms accepted by Python HFLLM.build_kv_cache.
pub fn cache_messages(input: &Value) -> Result<Value, String> {
    let text = if let Some(text) = input.as_str() {
        Some(text.to_owned())
    } else if let Some(items) = input
        .as_array()
        .filter(|items| !items.is_empty() && items[0].is_string())
    {
        Some(
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .ok_or("HF cache string list contains non-text")
                })
                .collect::<Result<Vec<_>, _>>()?
                .join(" "),
        )
    } else {
        None
    };
    if let Some(text) = text {
        return Ok(
            json!([{"role":"system","content":format!("Below is some information about the user.\n{text}")} ]),
        );
    }
    let messages = input
        .as_array()
        .ok_or("HF cache input must be text or a message list")?;
    if messages.iter().any(|message| {
        !message.is_object() || !message["role"].is_string() || !message["content"].is_string()
    }) {
        return Err("HF cache messages require text role/content fields".into());
    }
    Ok(input.clone())
}

pub fn build_cache<D: Decoder>(decoder: &mut D, input: &Value) -> Result<D::Cache, String> {
    let messages = cache_messages(input)?;
    let tokens = decoder.encode_chat(&messages, false, true)?;
    if tokens.is_empty() {
        return Err("HF cache prompt must contain tokens".into());
    }
    let (_, cache) = decoder.forward(&tokens, None)?;
    Ok(cache)
}
