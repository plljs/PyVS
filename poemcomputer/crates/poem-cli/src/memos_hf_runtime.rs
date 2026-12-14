//! Local native HF model execution. No Python process or HTTP listener.
use poem_config::memos_llm::{LlmConfigFactory, ProviderConfig};
use poem_i18n::{t, t_with_params};
use poem_memory::{
    memos_hf_cache::Cache,
    memos_hf_decoder::NativeDecoder,
    memos_hf_generation::{self, Generation},
    memos_openai::{Completion, Overrides},
};
use sha2::{Digest, Sha256};

pub struct HfLlm {
    config: LlmConfigFactory,
    decoder: std::sync::Mutex<NativeDecoder>,
    identity: String,
    timeout: Option<std::time::Duration>,
}
impl HfLlm {
    pub fn model_name(&self) -> &str {
        &self.config.common.model_name_or_path
    }
    pub fn new(config: LlmConfigFactory) -> Result<Self, String> {
        if !matches!(&config.provider, ProviderConfig::HuggingFace(_)) {
            return Err(t("cli.memosHfRuntime.configRequired"));
        }
        let directory = std::path::Path::new(&config.common.model_name_or_path)
            .canonicalize()
            .map_err(|error| {
                t_with_params(
                    "cli.memosHfRuntime.requiresLocalDirectory",
                    &[("error", &error.to_string())],
                )
            })?;
        if !directory.is_dir() {
            return Err(t("cli.memosHfRuntime.pathMustBeDirectory"));
        }
        let identity = Self::identity_for_directory(&directory)?;
        let decoder = NativeDecoder::load(&directory, identity.clone())?;
        if Self::identity_for_directory(&directory)? != identity {
            return Err(t("cli.memosHfRuntime.assetsChangedWhileLoading"));
        }
        Ok(Self {
            config,
            decoder: std::sync::Mutex::new(decoder),
            identity,
            timeout: None,
        })
    }
    /// Cube collections need the model revision, not an allocated decoder.
    pub(crate) fn identity_for_directory(directory: &std::path::Path) -> Result<String, String> {
        let directory = directory
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if !directory.is_dir() {
            return Err(t("cli.memosHfRuntime.pathMustBeDirectory"));
        }
        // Content-derived identity prevents reuse across replaced model weights,
        // including when the operator keeps the same path or display name.
        fn collect_assets(
            root: &std::path::Path,
            current: &std::path::Path,
            out: &mut Vec<std::path::PathBuf>,
            visited: &mut std::collections::HashSet<std::path::PathBuf>,
        ) -> Result<(), String> {
            let current = current.canonicalize().map_err(|error| error.to_string())?;
            if !current.starts_with(root) {
                return Err(t("cli.memosHfRuntime.directoryOutsideRoot"));
            }
            if !visited.insert(current.clone()) {
                return Ok(());
            }
            for entry in std::fs::read_dir(&current).map_err(|error| error.to_string())? {
                let path = entry.map_err(|error| error.to_string())?.path();
                if path.is_dir() {
                    collect_assets(root, &path, out, visited)?;
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "safetensors")
                    || path.file_name().is_some_and(|name| {
                        matches!(
                            name.to_str(),
                            Some(
                                "config.json"
                                    | "generation_config.json"
                                    | "tokenizer.json"
                                    | "tokenizer_config.json"
                                    | "chat_template.jinja"
                                    | "model.safetensors.index.json"
                            )
                        )
                    })
                {
                    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
                    if !canonical.starts_with(root) {
                        return Err(t("cli.memosHfRuntime.assetOutsideDirectory"));
                    }
                    out.push(canonical);
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        collect_assets(&directory, &directory, &mut files, &mut Default::default())?;
        files.sort();
        files.dedup();
        let mut hash = Sha256::new();
        for path in files {
            let name = path
                .strip_prefix(&directory)
                .map_err(|_| t("cli.memosHfRuntime.assetPathEscaped"))?
                .to_string_lossy();
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
            hash.update(
                file.metadata()
                    .map_err(|error| error.to_string())?
                    .len()
                    .to_le_bytes(),
            );
            use std::io::Read;
            let mut buffer = [0u8; 65536];
            loop {
                let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
                if count == 0 {
                    break;
                }
                hash.update(&buffer[..count]);
            }
        }
        Ok(format!("sha256:{:x}", hash.finalize()))
    }
    pub fn model_identity(&self) -> &str {
        &self.identity
    }
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Result<Self, String> {
        if timeout.is_zero() {
            return Err(t("cli.memosHfRuntime.timeoutMustBePositive"));
        }
        self.timeout = Some(timeout);
        Ok(self)
    }
    fn deadline(&self) -> Result<Option<std::time::Instant>, String> {
        self.timeout
            .map(|timeout| {
                std::time::Instant::now()
                    .checked_add(timeout)
                    .ok_or_else(|| t("cli.memosHfRuntime.timeoutExceedsClockRange"))
            })
            .transpose()
    }
    fn lock_decoder(
        &self,
        deadline: Option<std::time::Instant>,
    ) -> Result<std::sync::MutexGuard<'_, NativeDecoder>, String> {
        loop {
            check_deadline(deadline)?;
            match self.decoder.try_lock() {
                Ok(decoder) => return Ok(decoder),
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(t("cli.memosHfRuntime.decoderLockPoisoned"));
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(1))
                }
            }
        }
    }
    pub fn build_kv_cache(&self, input: &serde_json::Value) -> Result<Cache, String> {
        let deadline = self.deadline()?;
        let mut decoder = self.lock_decoder(deadline)?;
        memos_hf_generation::build_cache(
            &mut TimedDecoder {
                inner: &mut *decoder,
                deadline,
            },
            input,
        )
    }
    pub fn generate_with_cache(
        &self,
        messages: &serde_json::Value,
        cache: Option<Cache>,
        overrides: &Overrides,
    ) -> Result<Generation<Cache>, String> {
        self.generate_inner(messages, cache, overrides, None)
    }
    pub fn generate_stream_with_cache(
        &self,
        messages: &serde_json::Value,
        cache: Option<Cache>,
        overrides: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Generation<Cache>, String> {
        self.generate_inner(messages, cache, overrides, Some(emit))
    }
    fn generate_inner(
        &self,
        messages: &serde_json::Value,
        cache: Option<Cache>,
        overrides: &Overrides,
        emit: Option<&mut dyn FnMut(&str) -> bool>,
    ) -> Result<Generation<Cache>, String> {
        if overrides
            .model
            .as_ref()
            .is_some_and(|model| model != &self.config.common.model_name_or_path)
        {
            return Err(t("cli.memosHfRuntime.overrideRequiresSeparateModel"));
        }
        if overrides.tools.is_some()
            || overrides.extra_body.is_some()
            || overrides.enable_thinking.is_some()
        {
            return Err(t("cli.memosHfRuntime.toolsOverridesUnsupported"));
        }
        let ProviderConfig::HuggingFace(provider) = &self.config.provider else {
            unreachable!()
        };
        let mut common = self.config.common.clone();
        if let Some(value) = overrides.temperature {
            common.temperature = value;
        }
        if let Some(value) = overrides.max_tokens {
            common.max_tokens = value;
        }
        if let Some(value) = overrides.top_p {
            common.top_p = value;
        }
        if let Some(value) = overrides.top_k {
            common.top_k = value;
        }
        let deadline = self.deadline()?;
        let mut locked = self.lock_decoder(deadline)?;
        let mut decoder = TimedDecoder {
            inner: &mut *locked,
            deadline,
        };
        match emit {
            Some(emit) => memos_hf_generation::generate_stream(
                &mut decoder,
                messages,
                cache,
                &common,
                provider,
                &mut rand::thread_rng(),
                emit,
            ),
            None => memos_hf_generation::generate(
                &mut decoder,
                messages,
                cache,
                &common,
                provider,
                &mut rand::thread_rng(),
            ),
        }
    }
    pub fn generate(
        &self,
        messages: &serde_json::Value,
        overrides: &Overrides,
    ) -> Result<Completion, String> {
        Ok(Completion::Text(
            self.generate_with_cache(messages, None, overrides)?.text,
        ))
    }
    pub fn generate_stream(
        &self,
        messages: &serde_json::Value,
        overrides: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        self.generate_stream_with_cache(messages, None, overrides, emit)
            .map(|_| ())
    }
}

fn check_deadline(deadline: Option<std::time::Instant>) -> Result<(), String> {
    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
        Err(t("cli.memosHfRuntime.executionTimedOut"))
    } else {
        Ok(())
    }
}

/// Cooperative deadlines reject expired results, including a long prefill.
/// A running CPU kernel finishes before its deadline is checked again.
struct TimedDecoder<'a> {
    inner: &'a mut NativeDecoder,
    deadline: Option<std::time::Instant>,
}
impl memos_hf_generation::Decoder for TimedDecoder<'_> {
    type Cache = Cache;
    fn encode_chat(
        &self,
        messages: &serde_json::Value,
        generation_prompt: bool,
        special_tokens: bool,
    ) -> Result<Vec<u32>, String> {
        check_deadline(self.deadline)?;
        let result = self
            .inner
            .encode_chat(messages, generation_prompt, special_tokens)?;
        check_deadline(self.deadline)?;
        Ok(result)
    }
    fn forward(
        &mut self,
        tokens: &[u32],
        cache: Option<Cache>,
    ) -> Result<(Vec<f64>, Cache), String> {
        check_deadline(self.deadline)?;
        let result = self.inner.forward(tokens, cache)?;
        check_deadline(self.deadline)?;
        Ok(result)
    }
    fn decode(&self, tokens: &[u32]) -> Result<String, String> {
        check_deadline(self.deadline)?;
        let result = self.inner.decode(tokens)?;
        check_deadline(self.deadline)?;
        Ok(result)
    }
    fn eos_token(&self) -> Option<u32> {
        self.inner.eos_token()
    }
    fn cleans_tokenization_spaces(&self) -> bool {
        self.inner.cleans_tokenization_spaces()
    }
    fn is_generation_eos(&self, token: u32) -> bool {
        self.inner.is_generation_eos(token)
    }
    fn generation_config(&self) -> serde_json::Value {
        self.inner.generation_config()
    }
}
