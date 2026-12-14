//! Production SimpleStruct, StrategyStruct and MultiModalStruct reader binding.
use crate::CliContext;
use poem_i18n::{t, t_with_params};
use poem_memory::{SideQueryError, SideQueryProvider};
pub struct ReaderBinding {
    pub factory: std::sync::Arc<crate::memos_llm_factory::ModelFactory>,
    pub context: CliContext,
    pub config: Option<poem_config::memos_reader_config::MemReaderConfigFactory>,
    sentence_encoder: Option<std::sync::Arc<poem_memory::memos_sentence_encoder::SentenceEncoder>>,
    sentence_version: Option<String>,
}
pub struct ReaderEmbeddingBatch {
    pub vectors: Vec<Vec<f64>>,
    pub model: String,
    pub endpoint: String,
    pub used_backup: bool,
    pub version: String,
    pub dimensions: usize,
}
pub enum ReaderEmbedding {
    Remote(poem_api::memos_embedder::UniversalEmbeddingClient),
    Sentence {
        encoder: std::sync::Arc<poem_memory::memos_sentence_encoder::SentenceEncoder>,
        model: String,
        version: String,
    },
}
impl ReaderEmbedding {
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Sentence { .. })
    }
    pub fn embed(&self, texts: &[String]) -> Result<ReaderEmbeddingBatch, String> {
        match self {
            Self::Remote(client) => client.embed(texts).map(|batch| {
                let version = if batch.used_backup {
                    format!(
                        "memos-openai-v1:{:x}",
                        sha2::Sha256::digest(
                            format!(
                                "{}:{}",
                                batch.endpoint.trim_end_matches("/embeddings"),
                                batch.model
                            )
                            .as_bytes()
                        )
                    )
                } else {
                    String::new()
                };
                let dimensions = batch.vectors.first().map_or(0, Vec::len);
                ReaderEmbeddingBatch {
                    vectors: batch.vectors,
                    model: batch.model,
                    endpoint: batch.endpoint,
                    used_backup: batch.used_backup,
                    version,
                    dimensions,
                }
            }),
            Self::Sentence {
                encoder,
                model,
                version,
            } => Ok(ReaderEmbeddingBatch {
                vectors: encoder
                    .embed(texts)?
                    .into_iter()
                    .map(|vector| vector.into_iter().map(f64::from).collect())
                    .collect(),
                model: model.clone(),
                endpoint: format!("local://{model}"),
                used_backup: false,
                version: version.clone(),
                dimensions: encoder.output_dimension(),
            }),
        }
    }
}
use sha2::Digest as _;
pub fn bind(context: &CliContext) -> Result<ReaderBinding, String> {
    bind_configured(context)
}
/// Compatibility entry for callers requesting the fast pipeline explicitly.
pub fn bind_fast_multimodal(context: &CliContext) -> Result<ReaderBinding, String> {
    bind_configured(context)
}
fn bind_configured(context: &CliContext) -> Result<ReaderBinding, String> {
    let mut execution_context;
    let (context, normalized_internal) = if internal(context) {
        execution_context = context.clone();
        poem_config::internal_memory::apply(&mut execution_context.runtime_config.project);
        (&execution_context, true)
    } else {
        (context, false)
    };
    let factory = std::sync::Arc::new(crate::memos_llm_factory::ModelFactory::from_context(
        context,
    )?);
    let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryReader")
        .filter(|v| !v.is_null())
    else {
        return Ok(ReaderBinding {
            factory,
            context: context.clone(),
            config: None,
            sentence_encoder: None,
            sentence_version: None,
        });
    };
    let config = poem_config::memos_reader_config::MemReaderConfigFactory::parse(
        value,
        &std::env::vars().collect(),
    )?;
    if !matches!(
        config.backend.as_str(),
        "simple_struct" | "strategy_struct" | "multimodal_struct"
    ) {
        return Err(t_with_params(
            "cli.memosReaderFactory.readerNotBound",
            &[("backend", &config.backend)],
        ));
    }
    if config.backend == "strategy_struct" {
        config.strategy_chat_chunker()?;
    }
    // Upstream SimpleStruct permits arbitrary extra fields and does not read
    // chat_chunker (that setting is consumed by StrategyStruct only).
    poem_memory::memos_chunker_factory::Chunker::from_config(&config.chunker)?;
    let embedder = &config.embedder;
    if embedder.backend == "sentence_transformer" {
        let directory = resolve_sentence_model_directory(
            &embedder.common.model_name_or_path,
            &context.workspace_root,
        )?;
        let encoder = poem_memory::memos_sentence_encoder::SentenceEncoder::load_with_max_tokens(
            &directory,
            embedder
                .common
                .max_tokens
                .and_then(|tokens| usize::try_from(tokens).ok()),
        )?;
        let version = sentence_model_version(&directory)?;
        let mut sentence_context = context.clone();
        if normalized_internal {
            sentence_context
                .runtime_config
                .project
                .legacy_extra
                .insert("memoryInternal".into(), serde_json::json!(true));
        }
        return Ok(ReaderBinding {
            factory,
            context: sentence_context,
            config: Some(config),
            sentence_encoder: Some(std::sync::Arc::new(encoder)),
            sentence_version: Some(version),
        });
    }
    let embedding = if internal(context) {
        if !matches!(
            embedder.backend.as_str(),
            "universal_api" | "ark" | "ollama"
        ) {
            return Err(t_with_params(
                "cli.memosReaderFactory.nativeEmbedderNotBound",
                &[("backend", &embedder.backend)],
            ));
        }
        let shared = crate::memory::embedding_config(context).map_err(|e| e.to_string())?;
        let provider = match context.runtime_config.project.api.provider.as_deref() {
            Some("ollama") => "ollama",
            Some("azure") => "azure",
            Some("ark") => "ark",
            _ => "openai",
        };
        serde_json::json!({"provider":provider,
            "model":shared.as_ref().map(|v| v.model.as_str()).unwrap_or(&embedder.common.model_name_or_path),
            "dimensions":shared.as_ref().and_then(|v| v.dimensions).or(embedder.common.embedding_dims.and_then(|v| u32::try_from(v).ok())),
            "chunkSize":shared.as_ref().map(|v| v.chunk_size).unwrap_or_else(|| embedder.provider["chunk_size"].as_u64().unwrap_or(1) as usize),
            "multiModal":shared.as_ref().map(|v| v.multi_modal).unwrap_or_else(|| embedder.provider["multi_modal"].as_bool().unwrap_or(false))})
    } else if embedder.backend == "ollama" {
        serde_json::json!({"provider":"ollama","model":if embedder.common.model_name_or_path.is_empty(){"nomic-embed-text:latest"}else{&embedder.common.model_name_or_path},"baseUrl":embedder.provider["api_base"],"headers":embedder.common.headers_extra})
    } else if embedder.backend == "ark" {
        serde_json::json!({"provider":"ark","model":embedder.common.model_name_or_path,"baseUrl":embedder.provider["api_base"],"apiKey":embedder.provider["api_key"],"chunkSize":embedder.provider["chunk_size"],"multiModal":embedder.provider["multi_modal"],"headers":embedder.common.headers_extra})
    } else {
        if embedder.backend != "universal_api"
            || !matches!(
                embedder.provider["provider"].as_str(),
                Some("openai" | "azure")
            )
        {
            return Err(t("cli.memosReaderFactory.embedderRequiresOpenAi"));
        }
        let dimensions = embedder
            .common
            .embedding_dims
            .map(|v| {
                u32::try_from(v).map_err(|_| t("cli.memosReaderFactory.invalidEmbeddingDimension"))
            })
            .transpose()?;
        let base = match embedder.provider["base_url"].as_str() {
            Some(base) => base,
            None if embedder.provider["provider"] == "azure" => {
                return Err(t("cli.memosReaderFactory.azureEmbeddingEndpointMissing"));
            }
            None => "https://api.openai.com/v1",
        };
        let key = embedder.provider["api_key"]
            .as_str()
            .ok_or_else(|| t("cli.memosReaderFactory.embedderKeyMissing"))?;
        serde_json::json!({"provider":embedder.provider["provider"],"model":embedder.common.model_name_or_path,"dimensions":dimensions,"baseUrl":base,"apiKey":key,"headers":embedder.common.headers_extra})
    };
    poem_config::memory_embedding::parse(&embedding)?;
    let mut execution = context.clone();
    execution
        .runtime_config
        .project
        .legacy_extra
        .insert("memoryEmbedding".into(), embedding);
    Ok(ReaderBinding {
        factory,
        context: execution,
        config: Some(config),
        sentence_encoder: None,
        sentence_version: None,
    })
}
/// Resolve a SentenceTransformer model from a direct local path or the standard
/// Hugging Face Hub snapshot cache. Python's SentenceTransformer also accepts
/// Hub IDs; the native encoder intentionally does not download models itself.
fn resolve_sentence_model_directory(
    model: &str,
    workspace_root: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let configured = std::path::Path::new(model);
    let local = if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        workspace_root.join(configured)
    };
    if local.is_dir() {
        return local.canonicalize().map_err(|error| {
            t_with_params(
                "cli.memosReaderFactory.sentenceModelDirResolveFailed",
                &[("error", &error.to_string())],
            )
        });
    }

    let components = configured.components().collect::<Vec<_>>();
    if model.is_empty()
        || configured.is_absolute()
        || components
            .iter()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(t_with_params(
            "cli.memosReaderFactory.sentenceModelDirMissing",
            &[("path", &local.display().to_string())],
        ));
    }
    let repo = model.replace('/', "--");
    let mut cache_roots = Vec::new();
    if let Some(path) = std::env::var_os("HF_HUB_CACHE") {
        cache_roots.push(std::path::PathBuf::from(path));
    }
    if let Some(path) = std::env::var_os("HF_HOME") {
        cache_roots.push(std::path::PathBuf::from(path).join("hub"));
    }
    if let Some(path) = std::env::var_os("USERPROFILE") {
        cache_roots.push(
            std::path::PathBuf::from(path)
                .join(".cache")
                .join("huggingface")
                .join("hub"),
        );
    }
    if let Some(path) = std::env::var_os("HOME") {
        cache_roots.push(
            std::path::PathBuf::from(path)
                .join(".cache")
                .join("huggingface")
                .join("hub"),
        );
    }
    cache_roots.sort();
    cache_roots.dedup();
    for root in cache_roots {
        let repo_root = root.join(format!("models--{repo}"));
        let reference = repo_root.join("refs").join("main");
        let revision = match std::fs::read_to_string(&reference) {
            Ok(revision) => revision.trim().to_owned(),
            Err(_) => continue,
        };
        if revision.is_empty()
            || revision
                .chars()
                .any(|character| !character.is_ascii_alphanumeric() && character != '-')
        {
            continue;
        }
        let snapshot = repo_root.join("snapshots").join(revision);
        if snapshot.is_dir() {
            return snapshot.canonicalize().map_err(|error| {
                t_with_params(
                    "cli.memosReaderFactory.cachedSentenceModelDirResolveFailed",
                    &[("error", &error.to_string())],
                )
            });
        }
    }
    Err(t_with_params(
        "cli.memosReaderFactory.sentenceModelNotFound",
        &[("model", model)],
    ))
}
pub fn embedding_client(binding: &ReaderBinding) -> Result<ReaderEmbedding, String> {
    if let Some(encoder) = &binding.sentence_encoder {
        let model = binding
            .config
            .as_ref()
            .map(|config| config.embedder.common.model_name_or_path.clone())
            .unwrap_or_else(|| "sentence-transformer".into());
        return Ok(ReaderEmbedding::Sentence {
            encoder: encoder.clone(),
            model,
            version: binding
                .sentence_version
                .clone()
                .ok_or_else(|| t("cli.memosReaderFactory.sentenceModelIdentityMissing"))?,
        });
    }
    let config = crate::memory::embedding_config(&binding.context)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| t("cli.memosReaderFactory.memoryEmbeddingConfigMissing"))?;
    let (primary, _) =
        crate::memory::embedding_client(&binding.context, &config).map_err(|e| e.to_string())?;
    let primary = if let Some(reader) = &binding.config {
        let primary = primary.with_max_tokens(reader.embedder.common.max_tokens);
        if let Some(headers) = &reader.embedder.common.headers_extra {
            primary.with_headers(headers)?
        } else {
            primary
        }
    } else {
        primary
    };
    let backup = if internal(&binding.context) {
        None
    } else if let Some(reader) = &binding.config {
        let embedder = &reader.embedder;
        if embedder.provider["backup_client"].as_bool() == Some(true) {
            let base = embedder.provider["backup_base_url"]
                .as_str()
                .unwrap_or("https://api.openai.com/v1");
            let key = embedder.provider["backup_api_key"]
                .as_str()
                .ok_or_else(|| t("cli.memosReaderFactory.backupEmbeddingKeyMissing"))?;
            let model = embedder.provider["backup_model_name_or_path"]
                .as_str()
                .unwrap_or("text-embedding-3-large");
            let mut client = poem_api::memos_embedder::EmbeddingClient::new(
                base,
                key.into(),
                model.into(),
                config.dimensions.map(|d| d as usize),
                crate::runtime::model_api_network_guard(&binding.context),
            )?;
            if let Some(headers) = embedder.provider["backup_headers_extra"].as_object() {
                client = client.with_headers(headers)?;
            }
            Some(client.with_max_tokens(embedder.common.max_tokens))
        } else {
            None
        }
    } else {
        None
    };
    poem_api::memos_embedder::UniversalEmbeddingClient::new(primary, backup)
        .map(ReaderEmbedding::Remote)
}
fn sentence_model_version(directory: &std::path::Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let root = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    let mut pending = vec![root.clone()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                files.push(entry.path());
            } else if kind.is_symlink() {
                return Err(t("cli.memosReaderFactory.sentenceModelSymlink"));
            }
        }
    }
    files.sort();
    let mut digest = Sha256::new();
    for path in files {
        let relative = path
            .strip_prefix(&root)
            .map_err(|_| t("cli.memosReaderFactory.sentenceModelFileEscaped"))?;
        digest.update(relative.to_string_lossy().as_bytes());
        let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
        std::io::copy(&mut file, &mut digest).map_err(|error| error.to_string())?;
    }
    Ok(format!("sentence-transformer-v1:{:x}", digest.finalize()))
}
pub fn document_chunks(binding: &ReaderBinding, text: &str) -> Result<Vec<String>, String> {
    let chunks = if let Some(reader) = &binding.config {
        poem_memory::memos_chunker_factory::Chunker::from_config(&reader.chunker)?.chunk(text)?
    } else {
        poem_memory::memos_chunker::MarkdownChunker::default().chunk(text)
    };
    if chunks.is_empty() {
        return Err(t("cli.memosReaderFactory.noTextChunks"));
    }
    Ok(chunks)
}

pub enum FileChunker {
    Configured(poem_memory::memos_chunker_factory::Chunker),
    Default(poem_memory::memos_chunker::DocumentTextSplitters),
}
impl FileChunker {
    pub fn chunk(&self, text: &str) -> Result<Vec<String>, String> {
        match self {
            Self::Configured(chunker) => chunker.chunk(text),
            Self::Default(splitters) => Ok(splitters.chunk(text, false)),
        }
    }
}
pub fn configured_file_chunker(binding: &ReaderBinding) -> Result<FileChunker, String> {
    if let Some(reader) = &binding.config {
        Ok(FileChunker::Configured(
            poem_memory::memos_chunker_factory::Chunker::from_config(&reader.chunker)?,
        ))
    } else {
        Ok(FileChunker::Default(
            poem_memory::memos_chunker::DocumentTextSplitters::from_environment(
                &std::env::vars().collect(),
            )
            .map_err(str::to_owned)?,
        ))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatReadMode {
    Fast,
    Fine,
}
/// Execute SimpleStruct/StrategyStruct.get_memory on normalized chat scenes.
/// The caller owns source authorization and atomic persistence. Embedding identity
/// must originate from its guarded embedding executor, never from model output.
pub fn read_chat_scene_with_embedding(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
    scenes: &serde_json::Value,
    info: &serde_json::Value,
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    mode: ChatReadMode,
    max_tokens: Option<i64>,
    overlap: Option<i64>,
    embed: &(dyn Fn(&str) -> Result<(Vec<f64>, Option<serde_json::Value>), SideQueryError> + Sync),
) -> Result<Vec<Vec<poem_memory::memos::TextualMemoryItem>>, String> {
    use poem_memory::memos::TextualMemoryItem;
    use serde_json::{Value, json};
    if binding
        .config
        .as_ref()
        .is_some_and(|reader| reader.backend == "multimodal_struct")
    {
        let scenes = scenes
            .as_array()
            .ok_or_else(|| t("cli.memosReaderFactory.multimodalScenesNotArray"))?;
        let mut fast_info = info.clone();
        fast_info
            .as_object_mut()
            .ok_or_else(|| t("cli.memosReaderFactory.multimodalInfoNotObject"))?
            .remove("custom_tags");
        return scenes
            .iter()
            .map(|scene| {
                let fast = crate::memos_reader_runtime::extract_multimodal_fast_scoped(
                    &binding.context,
                    session,
                    scene,
                    user_context,
                    Some(&fast_info),
                )?;
                if mode == ChatReadMode::Fast {
                    return Ok(fast);
                }
                crate::memos_multimodal_pipeline::fine_with_embedding(
                    binding,
                    session,
                    &fast,
                    info,
                    user_context,
                    &Default::default(),
                    embed,
                )
            })
            .collect();
    }
    let mut information = info
        .as_object()
        .cloned()
        .ok_or_else(|| t("cli.memosReaderFactory.chatInfoNotObject"))?;
    let tags = information.remove("custom_tags");
    let tags: Vec<String> = match tags {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => serde_json::from_value(value)
            .map_err(|_| t("cli.memosReaderFactory.customTagsNotStringList"))?,
    };
    let user = information.remove("user_id").unwrap_or(json!(""));
    let session_id = information.remove("session_id").unwrap_or(json!(""));
    let maximum = binding
        .config
        .as_ref()
        .map(|config| config.chat_window_max_tokens())
        .transpose()?
        .unwrap_or(1024);
    let strategy = binding
        .config
        .as_ref()
        .filter(|config| config.backend == "strategy_struct");
    let groups = if let Some(config) = strategy {
        poem_memory::memos_strategy_chat::scene_groups(scenes, &config.strategy_chat_chunker()?)?
    } else {
        poem_memory::memos_simple_chat::scene_groups(scenes)?
    };
    let windows = groups
        .iter()
        .map(|group| {
            poem_memory::memos_simple_chat::windows(
                group,
                maximum,
                max_tokens,
                overlap.unwrap_or(200),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Validate every input metadata object before requesting any model or vector.
    let raw=windows.into_iter().map(|windows|windows.into_iter().map(|window|{
        let kind=if window.sources.iter().all(|source|source["role"]=="user"){"UserMemory"}else{"LongTermMemory"};
        let mut item=TextualMemoryItem::new(&window.text);
        let key=window.text.trim().split(['。','！','？','!','?','\n']).next().unwrap_or("").chars().take(80).collect::<String>().trim().to_owned();
        item.metadata=poem_memory::memos_item_metadata::tree_metadata(json!({"user_id":user,"session_id":session_id,"memory_type":kind,"status":"activated","type":"fact","confidence":0.99,"key":key,"tags":[],"info":information,"sources":window.sources,"manager_user_id":user_context.and_then(|context|context.manager_user_id.as_ref()),"project_id":user_context.and_then(|context|context.project_id.as_ref())}).as_object().unwrap())?;
        Ok(item)
    }).collect::<Result<Vec<_>,String>>()).collect::<Result<Vec<_>,_>>()?;
    let model = if mode == ChatReadMode::Fine && raw.iter().any(|group| !group.is_empty()) {
        Some(provider(binding, session)?)
    } else {
        None
    };
    let remove_example = binding
        .config
        .as_ref()
        .is_some_and(|reader| reader.remove_prompt_example());
    raw.into_iter()
        .map(|group| {
            let mut output = Vec::new();
            for mut item in group {
                if let Some(model) = model.as_ref() {
                    let extracted = if strategy.is_some() {
                        poem_memory::memos_strategy_chat::transfer_chat_with_embedding(
                            &item,
                            &tags,
                            user_context,
                            model.as_ref(),
                            embed,
                        )
                    } else {
                        poem_memory::memos_simple_transfer::transfer_chat_with_embedding(
                            &item,
                            &tags,
                            user_context,
                            remove_example,
                            model.as_ref(),
                            embed,
                        )
                    };
                    output.extend(extracted.map_err(|error| error.to_string())?);
                } else {
                    let (vector, identity) =
                        embed(&item.memory).map_err(|error| error.to_string())?;
                    if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
                        return Err(t("cli.memosReaderFactory.chatEmbeddingInvalid"));
                    }
                    item.metadata["embedding"] = json!(vector);
                    item.metadata["tags"] = json!(["mode:fast"]);
                    if let Some(identity) = identity {
                        item.metadata["embedding_identity"] = identity;
                    }
                    output.push(item);
                }
            }
            Ok(output)
        })
        .collect()
}
/// Raw-memory fine transfer inherits no scene chunking; strategy selects its own prompt.
pub fn transfer_chat_with_embedding(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
    raw: &poem_memory::memos::TextualMemoryItem,
    tags: &[String],
    user_context: Option<&poem_memory::memos_scheduler::UserContext>,
    embed: &dyn Fn(&str) -> Result<(Vec<f64>, Option<serde_json::Value>), SideQueryError>,
) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, String> {
    let model = provider(binding, session)?;
    if binding
        .config
        .as_ref()
        .is_some_and(|config| config.backend == "strategy_struct")
    {
        poem_memory::memos_strategy_chat::transfer_chat_with_embedding(
            raw,
            tags,
            user_context,
            model.as_ref(),
            embed,
        )
    } else {
        poem_memory::memos_simple_transfer::transfer_chat_with_embedding(
            raw,
            tags,
            user_context,
            binding
                .config
                .as_ref()
                .is_some_and(|config| config.remove_prompt_example()),
            model.as_ref(),
            embed,
        )
    }
    .map_err(|error| error.to_string())
}
struct Provider(std::sync::Arc<crate::memos_llm_factory::ModelLlm>);
fn model_provider(
    binding: &ReaderBinding,
    model: &poem_config::memos_llm::LlmConfigFactory,
) -> Result<Box<dyn SideQueryProvider>, String> {
    let client = binding.factory.get(model)?;
    Ok(Box::new(Provider(client)))
}
impl SideQueryProvider for Provider {
    fn query(&self, system: &str, user: &str) -> Result<String, SideQueryError> {
        self.query_for_operation("memory_extract", system, user)
    }
    fn query_for_operation(
        &self,
        operation: &str,
        system: &str,
        user: &str,
    ) -> Result<String, SideQueryError> {
        let mut messages = Vec::new();
        if !system.is_empty() {
            messages.push(serde_json::json!({"role":"system","content":system}));
        }
        messages.push(serde_json::json!({"role":"user","content":user}));
        let messages = serde_json::json!(messages);
        let completion = self
            .0
            .generate_for_operation(operation, &messages, &Default::default())
            .map_err(|reason| SideQueryError::RequestFailed { reason })?;
        match completion {
            poem_memory::memos_openai::Completion::Text(text) => Ok(text),
            poem_memory::memos_openai::Completion::ToolCalls(_) => {
                Err(SideQueryError::ParseFailed {
                    reason: t("cli.memosReaderFactory.textRequestedToolCalls"),
                })
            }
        }
    }
}
pub fn provider(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
) -> Result<Box<dyn SideQueryProvider>, String> {
    // ModelFactory already selects the application's shared transport in
    // internal mode. Keep the reader's operation-specific generation defaults.
    if let Some(config) = &binding.config {
        model_provider(binding, &config.llm)
    } else {
        Ok(Box::new(
            crate::memory::monitor_provider(&binding.context, session)
                .map_err(|e| e.to_string())?,
        ))
    }
}
fn internal(context: &CliContext) -> bool {
    context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryInternal")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}
pub fn document_provider(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
) -> Result<Box<dyn SideQueryProvider>, String> {
    if let Some(model) = binding
        .config
        .as_ref()
        .and_then(|reader| reader.document_parser_llm.as_ref())
    {
        model_provider(binding, model)
    } else {
        provider(binding, session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_memory::memos_mem_read::MemReadServices;
    use serde_json::json;

    #[test]
    fn prompt_memory_selection_routes_real_models_and_retains_native_limits_and_schemas() {
        for shared in [false, true] {
            for (format, model, alias) in [
                ("openai", "gpt-6.1-sol", "claude-alias"),
                ("anthropic", "claude-sonnet-4-5", "gpt-alias"),
                ("responses", "deepseek-v3", "gpt-alias"),
            ] {
                for operation in ["memory_select", "memory_file_select", "memory_extract"] {
                    let text = match operation {
                        "memory_select" => json!({"relevant_memories":[0,1,2,3,4,5],"filtered_count":1,"reasoning":"native supplied candidates"}).to_string(),
                        "memory_file_select" => json!({"selected_memories":["already.md","item0.md","item1.md","item2.md","item3.md","item4.md","item5.md","item6.md","invented.md"]}).to_string(),
                        _ => "{\"native\":\"schema preserved\"}".into(),
                    };
                    let response = match format {
                        "anthropic" => {
                            json!({"id":"memory-select","type":"message","role":"assistant","model":model,"content":[{"type":"text","text":text}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}})
                        }
                        "responses" => {
                            json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}]})
                        }
                        _ => {
                            json!({"choices":[{"message":{"role":"assistant","content":text},"finish_reason":"stop"}]})
                        }
                    };
                    let (endpoint, server) =
                        crate::memos_openai_runtime::tests::server(200, response);
                    let root = tempfile::tempdir().unwrap();
                    let mut context = crate::CliContext::from_runtime_config(
                        poem_config::ResolvedConfig::default(),
                    )
                    .with_workspace_root(root.path());
                    crate::memos_openai_runtime::tests::select_api(&mut context, &endpoint, alias);
                    context.runtime_config.project.api.format = format.into();
                    context
                        .runtime_config
                        .project
                        .model_overrides
                        .insert(alias.into(), model.into());
                    let session = poem_protocol::SessionId::generated();
                    let provider: Box<dyn SideQueryProvider> = if shared {
                        Box::new(Provider(std::sync::Arc::new(
                            crate::memos_llm_factory::ModelLlm::Shared(
                                crate::memos_shared_model::SharedModel::new(&context),
                            ),
                        )))
                    } else {
                        Box::new(crate::memory::monitor_provider(&context, &session).unwrap())
                    };
                    if operation == "memory_select" {
                        let candidates = (0..7)
                            .map(|index| {
                                poem_memory::memos::TextualMemoryItem::new(format!(
                                    "candidate {index}"
                                ))
                            })
                            .collect::<Vec<_>>();
                        let result = poem_memory::memos_memory_selection::filter_unrelated(
                            provider.as_ref(),
                            &["actual subject".into()],
                            &candidates,
                        );
                        assert!(result.failure.is_none(), "{:?}", result.failure);
                        assert_eq!(result.memories.len(), 6);
                        assert_eq!(result.memories[5].id, candidates[5].id);
                    } else if operation == "memory_file_select" {
                        let mut headers = (0..7)
                            .map(|index| poem_memory::MemoryHeader {
                                filename: format!("item{index}.md"),
                                file_path: root.path().join(format!("item{index}.md")),
                                mtime_ms: 1,
                                description: Some("actual subject".into()),
                                memory_type: None,
                            })
                            .collect::<Vec<_>>();
                        let already = root.path().join("already.md");
                        headers.push(poem_memory::MemoryHeader {
                            filename: "already.md".into(),
                            file_path: already.clone(),
                            mtime_ms: 1,
                            description: Some("already surfaced".into()),
                            memory_type: None,
                        });
                        let selected = poem_memory::find_relevant_memories(
                            "actual subject",
                            &headers,
                            &[],
                            &std::collections::HashSet::from([already.clone()]),
                            provider.as_ref(),
                        )
                        .unwrap();
                        assert_eq!(selected.len(), 5);
                        assert!(!selected.iter().any(|item| item.path == already));
                    } else {
                        assert_eq!(
                            provider
                                .query_for_operation(
                                    operation,
                                    "Return the caller native JSON schema",
                                    "actual evidence"
                                )
                                .unwrap(),
                            text
                        );
                    }
                    let wire = server.join().unwrap();
                    let body: serde_json::Value =
                        serde_json::from_str(wire.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                    assert_eq!(body["model"], model);
                    let role = serde_json::to_string(
                        poem_agent::builtin_prompts::for_model(model).role.trim(),
                    )
                    .unwrap();
                    assert!(wire.contains(&role[1..role.len() - 1]));
                    assert_eq!(body["stream"], true);
                    assert!(
                        body.get("tools")
                            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty))
                    );
                    if operation == "memory_extract" {
                        assert_eq!(
                            wire.contains("/stage_one_system_v2.md"),
                            model.starts_with("gpt")
                        );
                    } else {
                        assert!(
                            wire.contains("agent-prompt-determine-which-memory-files-to-attach.md")
                        );
                        assert!(!wire.contains("/stage_one_system_v2.md"));
                    }
                    assert_eq!(
                        context.runtime_config.project.api.model.as_deref(),
                        Some(alias)
                    );
                }
            }
        }
    }
    #[test]
    fn sentence_model_resolution_accepts_local_path_and_hugging_face_cache_id() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        let local = workspace.join("models/local-embed");
        std::fs::create_dir_all(&local).unwrap();
        assert_eq!(
            resolve_sentence_model_directory("models/local-embed", &workspace).unwrap(),
            local.canonicalize().unwrap()
        );

        let cache = directory.path().join("hf-cache");
        let repo = cache.join("models--org--embedder");
        let snapshot = repo.join("snapshots").join("abc123");
        std::fs::create_dir_all(&snapshot).unwrap();
        std::fs::create_dir_all(repo.join("refs")).unwrap();
        std::fs::write(repo.join("refs/main"), "abc123\n").unwrap();
        let previous = std::env::var_os("HF_HUB_CACHE");
        unsafe { std::env::set_var("HF_HUB_CACHE", &cache) };
        let resolved = resolve_sentence_model_directory("org/embedder", &workspace).unwrap();
        match previous {
            Some(value) => unsafe { std::env::set_var("HF_HUB_CACHE", value) },
            None => unsafe { std::env::remove_var("HF_HUB_CACHE") },
        }
        assert_eq!(resolved, snapshot.canonicalize().unwrap());
    }

    #[test]
    fn missing_sentence_hub_model_reports_no_download_support() {
        let directory = tempfile::tempdir().unwrap();
        let error =
            resolve_sentence_model_directory("org/not-cached", directory.path()).unwrap_err();
        assert!(error.contains("Hugging Face Hub cache"));
        assert!(error.contains("does not download models"));
    }

    #[test]
    fn internal_reader_applies_each_operation_generation_defaults() {
        let response = json!({"choices":[{"message":{"role":"assistant","content":"<think>internal</think>result"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}});
        let (endpoint, server) = crate::memos_openai_runtime::tests::server_sequence(vec![
            (200, response.clone()),
            (200, response.clone()),
            (200, response),
        ]);
        let directory = tempfile::tempdir().unwrap();
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = directory.path().into();
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
        context.runtime_config.project.api.api_key = Some("shared-key".into());
        context.runtime_config.project.api.model = Some("shared-model".into());
        let model = |tokens, temperature| {
            json!({"backend":"openai","config":{
                "model_name_or_path":"legacy-model", "max_tokens":tokens,
                "temperature":temperature, "top_p":0.8, "remove_think_prefix":true
            }})
        };
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(), json!({
            "backend":"simple_struct", "config":{
                "llm":model(123, 0.1),
                "document_parser_llm":model(234, 0.2),
                "preference_extractor_llm":model(345, 0.3),
                "embedder":{"backend":"universal_api","config":{"provider":"openai","model_name_or_path":"embedding","embedding_dims":2}},
                "chunker":{"backend":"markdown","config":{}}
            }
        }));
        poem_config::internal_memory::apply(&mut context.runtime_config.project);
        let binding = bind(&context).unwrap();
        let session = poem_protocol::SessionId::new("reader-generation-defaults").unwrap();
        for operation in [
            provider(&binding, &session),
            document_provider(&binding, &session),
            preference_provider(&binding, &session),
        ] {
            assert_eq!(
                operation.unwrap().query("extract", "tea").unwrap(),
                "result"
            );
        }
        let requests = server.join().unwrap();
        // This fixture returns the final request (preference extraction).
        let body: serde_json::Value =
            serde_json::from_str(requests.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["model"], "shared-model");
        assert_eq!(body["max_tokens"], 345);
        assert_eq!(body["top_p"], 0.8);
        assert_eq!(body["temperature"], 0.3);
        let config = binding.config.as_ref().unwrap();
        assert_eq!(config.llm.common.max_tokens, 123);
        assert_eq!(
            config
                .document_parser_llm
                .as_ref()
                .unwrap()
                .common
                .max_tokens,
            234
        );
    }
    #[test]
    fn internal_reader_binds_without_separate_credentials_or_services() {
        let mut context = crate::CliContext::snapshot();
        context.runtime_config.project.api.api_key = None;
        context.runtime_config.project.api.base_url = None;
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(), json!({"backend":"simple_struct","config":{
            "llm":{"backend":"openai","config":{"model_name_or_path":"old"}},
            "embedder":{"backend":"universal_api","config":{"provider":"openai","model_name_or_path":"embedding","embedding_dims":2}},
            "chunker":{"backend":"markdown","config":{}}
        }}));
        poem_config::internal_memory::apply(&mut context.runtime_config.project);
        let binding = bind(&context).unwrap();
        let config = crate::memory::embedding_config(&binding.context)
            .unwrap()
            .unwrap();
        assert_eq!(config.model, "embedding");
        assert!(config.base_url.is_none());
        assert!(config.api_key.is_none());
        assert_eq!(
            document_chunks(&binding, "A local memory")
                .unwrap()
                .join("\n")
                .trim(),
            "A local memory"
        );
    }
    #[test]
    fn ollama_chat_reader_commits_actual_http_extraction() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, server) = crate::memos_openai_runtime::tests::routed_server(3, |request| {
            if request.starts_with("GET /api/tags ") {
                (200, json!({"models":[{"model":"reader-embed"}]}))
            } else if request.starts_with("POST /api/embed ") {
                (200, json!({"embeddings":[[1.,0.]]}))
            } else {
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"}}]}),
                )
            }
        });
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.runtime_config.project.api.provider = Some("ollama".into());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"ollama","config":{"model_name_or_path":"reader-model","api_base":model,"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = server.join().unwrap();
        assert_eq!(
            requests
                .lines()
                .filter(|line| line.starts_with("POST ") || line.starts_with("GET "))
                .count(),
            3
        );
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .find(|body| body.get("messages").is_some())
            .unwrap()
            .to_string();
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);

        assert!(requests.contains("POST /v1/chat/completions "));
        let embedding = &requests[requests.find("POST /api/embed ").unwrap()..];
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value =
            serde_json::from_str(embedding.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }
    #[test]
    fn configured_reader_uses_shared_api_and_persists_embedding_identity() {
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(bodies.len(), 2);
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let generation = bodies
            .iter()
            .find(|body| body["model"] == "reader-model")
            .unwrap();
        assert_eq!(generation["max_tokens"], 777);
        let embedding = bodies
            .iter()
            .find(|body| body["model"] == "reader-embed")
            .unwrap();
        assert_eq!(embedding["input"], json!(["Use"]));
    }
    #[test]
    fn main_reader_embedding_failure_does_not_use_legacy_backup() {
        let (model, server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"}}]}),
            )],
            vec![(503, json!({"error":"unavailable"}))],
        );
        let embedding = model.clone();
        let backup_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        backup_listener.set_nonblocking(true).unwrap();
        let backup = format!("http://{}/v1", backup_listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"},"backup_client":true,"backup_base_url":backup,"backup_api_key":"backup-key","backup_model_name_or_path":"backup-embed","backup_headers_extra":{"x-backup-tenant":"backup"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let error = services.fine_transfer(&task, &original).unwrap_err();
        assert!(error.contains("503"), "{error}");
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, source.id);
        assert_eq!(records[0].value, source.value);
        assert_eq!(records[0].metadata, source.metadata);
        assert!(
            matches!(backup_listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
        let requests = server.join().unwrap();
        assert_eq!(
            requests
                .lines()
                .filter(|line| line.starts_with("POST "))
                .count(),
            2
        );
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        assert!(!requests.contains("backup-key"));
    }

    #[test]
    fn azure_reader_uses_deployment_api_key_and_canonical_identity() {
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let model = model.trim_end_matches("/v1").to_owned();
        let embedding = model.clone();
        let embedding = embedding.trim_end_matches("/v1").to_string();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.runtime_config.project.api.provider = Some("azure".into());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"azure","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(bodies.len(), 2);
        let model = bodies[0].to_string();
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let embedding = &requests[requests
            .find("POST /openai/deployments/reader-embed/embeddings")
            .unwrap()..];
        assert!(embedding.starts_with(
            "POST /openai/deployments/reader-embed/embeddings?api-version=2024-03-01-preview "
        ));
        assert!(
            embedding
                .to_lowercase()
                .contains("api-key: shared-fixture-key")
        );
        assert!(!embedding.to_lowercase().contains("authorization:"));
        assert!(
            records[0]
                .embedding_version
                .as_deref()
                .unwrap()
                .starts_with("memos-azure-v1:")
        );
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value =
            serde_json::from_str(embedding.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn ollama_reader_ignores_requested_dimension_and_persists_actual_vectors() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, server) = crate::memos_openai_runtime::tests::routed_server(3, |request| {
            if request.starts_with("GET /api/tags ") {
                (200, json!({"models":[{"model":"reader-embed"}]}))
            } else if request.starts_with("POST /api/embed ") {
                (200, json!({"embeddings":[[1.,0.]]}))
            } else {
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"}}]}),
                )
            }
        });
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.runtime_config.project.api.provider = Some("ollama".into());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"ollama","config":{"api_base":embedding,"model_name_or_path":"reader-embed","embedding_dims":123,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = server.join().unwrap();
        assert_eq!(
            requests
                .lines()
                .filter(|line| line.starts_with("POST ") || line.starts_with("GET "))
                .count(),
            3
        );
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .find(|body| body.get("messages").is_some())
            .unwrap()
            .to_string();
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let embedding = &requests[requests.find("POST /api/embed ").unwrap()..];
        assert!(embedding.starts_with("POST /api/embed "));
        assert!(!embedding.to_lowercase().contains("authorization:"));
        assert!(
            records[0]
                .embedding_version
                .as_deref()
                .unwrap()
                .starts_with("memos-ollama-v1:")
        );
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value =
            serde_json::from_str(embedding.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn ark_reader_false_persists_actual_embedding_identity() {
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.runtime_config.project.api.provider = Some("ark".into());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"ark","config":{"api_key":"embedding-key","api_base":embedding,"model_name_or_path":"reader-embed","embedding_dims":123,"max_tokens":3,"chunk_size":1,"multi_modal":false,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(bodies.len(), 2);
        let model = bodies[0].to_string();
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let embedding = &requests[requests.find("POST /v1/embeddings").unwrap()..];
        assert!(embedding.starts_with("POST /v1/embeddings "));
        assert!(
            records[0]
                .embedding_version
                .as_deref()
                .unwrap()
                .starts_with("memos-ark-v1:")
        );
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value =
            serde_json::from_str(embedding.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn ark_reader_true_persists_actual_embedding_identity() {
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.runtime_config.project.api.provider = Some("ark".into());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"chat","role":"user","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"ark","config":{"api_key":"embedding-key","api_base":embedding,"model_name_or_path":"reader-embed","embedding_dims":123,"max_tokens":3,"chunk_size":1,"multi_modal":true,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(bodies.len(), 2);
        let model = bodies[0].to_string();
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let embedding = &requests[requests.find("POST /v1/embeddings").unwrap()..];
        assert!(embedding.starts_with("POST /v1/embeddings/multimodal "));
        assert!(
            records[0]
                .embedding_version
                .as_deref()
                .unwrap()
                .starts_with("memos-ark-v1:")
        );
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value =
            serde_json::from_str(embedding.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!([{"type":"text","text":"Use"}]));
    }

    #[test]
    fn standalone_image_reader_commits_vision_facts() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"source","I like tea","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"image","url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=","detail":"high"}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let settings = context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryReader")
            .unwrap();
        let mut specialist = settings["config"]["llm"].clone();
        specialist["config"]["model_name_or_path"] = json!("vision-specialist");
        settings["config"]["image_parser_llm"] = specialist;
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        assert_eq!(body["max_tokens"], 777);
        let prompt = user["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            user["content"][1]["image_url"]["url"],
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII="
        );
        assert_eq!(user["content"][1]["image_url"]["detail"], "high");
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn document_reader_http_preserves_context_and_commits_extracted_record() {
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "I like tea",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"doc","content":"I like tea"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let settings = context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryReader")
            .unwrap();
        let mut specialist = settings["config"]["llm"].clone();
        specialist["config"]["model_name_or_path"] = json!("document-specialist");
        settings["config"]["document_parser_llm"] = specialist;
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn file_reader_rawfile_embedding_failure_preserves_all_original_chunks() {
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (503, json!({"error":"raw vector failure"})),
            ],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"source","I like tea","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":0,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea."}}]})).unwrap();
        let second=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"second","[Filename: report.txt]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":1,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea."}}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone(),second.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![
            services.get(&task, &source.id).unwrap().unwrap(),
            services.get(&task, &second.id).unwrap().unwrap(),
        ];
        services.settings(&task).unwrap();
        assert!(services.fine_transfer(&task, &original).is_err());
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        assert!(records.iter().any(|entry| entry.id == source.id));
        assert!(records.iter().any(|entry| entry.id == second.id));
        model_server.join().unwrap();
    }
    #[test]
    fn file_reader_rawfile_setting_creates_embedded_original_and_summary() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
            ],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"source","I like tea","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":0,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea."}}]})).unwrap();
        let second=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"second","[Filename: report.txt]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":1,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea."}}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone(),second.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![
            services.get(&task, &source.id).unwrap().unwrap(),
            services.get(&task, &second.id).unwrap().unwrap(),
        ];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 2);
            assert!(unchanged.iter().any(|entry| entry.id == source.id));
            plan.enhanced[0] = saved;
        }
        let saved = plan.raw_files[0].clone();
        plan.raw_files[0].metadata["summary_ids"] = json!([]);
        assert!(
            services
                .commit(&task, &plan)
                .unwrap_err()
                .contains("summary links")
        );
        plan.raw_files[0] = saved;
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        let original = records
            .iter()
            .find(|entry| entry.metadata["memory_type"] == "RawFileMemory")
            .unwrap();
        assert_eq!(
            original.value,
            "\nActual full document: user likes green tea."
        );
        assert_eq!(original.embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(
            original.metadata["summary_ids"].as_array().unwrap().len(),
            1
        );
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("Actual full document: user likes green tea."));
        assert!(!prompt.contains("[Filename:"));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["\nAc"]));
    }

    #[test]
    fn docx_image_reader_loads_local_media_then_vision_and_commits() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"Visible green cup\"}],\"summary\":\"cup\"}"},"finish_reason":"stop"}]}),
                ),
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
                ),
            ],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let document_path = dir.path().join("picture.docx");
        std::fs::write(
            &document_path,
            include_bytes!("../../poem-memory/tests/fixtures/picture.docx"),
        )
        .unwrap();
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"source","I like tea","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":0,"chunk_total":2,"file_info":{"filename":"report.docx","file_data":document_path.to_string_lossy(),"path":document_path.to_string_lossy()}}]})).unwrap();
        let second=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"second","[Filename: report.txt]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":1,"chunk_total":2,"file_info":{"filename":"report.docx","file_data":document_path.to_string_lossy(),"path":document_path.to_string_lossy()}}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone(),second.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![
            services.get(&task, &source.id).unwrap().unwrap(),
            services.get(&task, &second.id).unwrap().unwrap(),
        ];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 2);
            assert!(unchanged.iter().any(|entry| entry.id == source.id));
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("Visible green cup"));
        assert!(prompt.contains("Image Content from data:image/png;base64,"));
        assert!(!prompt.contains("![pic]"));
        assert!(prompt.contains("Actual full document: user likes green tea."));
        assert!(!prompt.contains("[Filename:"));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn markdown_image_reader_runs_vision_then_document_and_commits() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"Visible green cup\"}],\"summary\":\"cup\"}"},"finish_reason":"stop"}]}),
                ),
                (
                    200,
                    json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
                ),
            ],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"source","I like tea","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":0,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea.\n![pic](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=)"}}]})).unwrap();
        let second=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"second","[Filename: report.txt]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":1,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea.\n![pic](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII=)"}}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone(),second.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![
            services.get(&task, &source.id).unwrap().unwrap(),
            services.get(&task, &second.id).unwrap().unwrap(),
        ];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 2);
            assert!(unchanged.iter().any(|entry| entry.id == source.id));
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("Visible green cup"));
        assert!(prompt.contains("Image Content from data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aL1sAAAAASUVORK5CYII="));
        assert!(!prompt.contains("![pic]"));
        assert!(prompt.contains("Actual full document: user likes green tea."));
        assert!(!prompt.contains("[Filename:"));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn pdf_reader_loads_guarded_text_and_commits() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let document_path = dir.path().join("report.pdf");
        std::fs::write(
            &document_path,
            include_bytes!("../../poem-memory/tests/fixtures/text.pdf"),
        )
        .unwrap();
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"source","I like tea","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":0,"chunk_total":2,"file_info":{"filename":"report.pdf","file_data":document_path.to_string_lossy(),"path":document_path.to_string_lossy()}}]})).unwrap();
        let second=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"second","[Filename: report.txt]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":1,"chunk_total":2,"file_info":{"filename":"report.pdf","file_data":document_path.to_string_lossy(),"path":document_path.to_string_lossy()}}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone(),second.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![
            services.get(&task, &source.id).unwrap().unwrap(),
            services.get(&task, &second.id).unwrap().unwrap(),
        ];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 2);
            assert!(unchanged.iter().any(|entry| entry.id == source.id));
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("First page tea"));
        assert!(prompt.contains("Second page coffee"));
        assert!(!prompt.contains("[Filename:"));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn file_reader_resolves_full_source_once_and_commits_all_reference_cleanup() {
        // 断言的是英文错误文本；同进程里有测试会把全局语言切到中文，所以固定当前线程的语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(
                200,
                json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]}),
            )],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"source","I like tea","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":0,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea."}}]})).unwrap();
        let second=crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"second","[Filename: report.txt]","test",None,json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"file","chunk_index":1,"chunk_total":2,"file_info":{"filename":"report.txt","file_data":"Actual full document: user likes green tea."}}]})).unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{"save_rawfile":false}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone(),second.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![
            services.get(&task, &source.id).unwrap().unwrap(),
            services.get(&task, &second.id).unwrap().unwrap(),
        ];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 2);
            assert!(unchanged.iter().any(|entry| entry.id == source.id));
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("Actual full document: user likes green tea."));
        assert!(!prompt.contains("[Filename:"));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn document_reader_splits_markdown_and_commits_all_chunks() {
        let response = json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]});
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (200, response)],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
            ],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "# Section one\npart one\n\n## Section two\npart two",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"doc","content":"# Section one\npart one\n\n## Section two\npart two"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let model = model_server.join().unwrap();
        let bodies = model
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let body: serde_json::Value = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .clone();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("part two"));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        assert!(!model.to_lowercase().contains("x-reader-tenant:"));
        assert!(
            model
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .clone();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn document_later_chunk_failure_preserves_original_source() {
        let response = json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]});
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (503, json!({"error":"failed"}))],
            vec![(200, json!({"data":[{"index":0,"embedding":[1.,0.]}]}))],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "# Section one\npart one\n\n## Section two\npart two",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"doc","content":"# Section one\npart one\n\n## Section two\npart two"}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"markdown","config":{}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        services.settings(&task).unwrap();
        let error = services.fine_transfer(&task, &original).unwrap_err();
        assert!(
            error.contains("503"),
            "expected the second model request to fail: {error}"
        );
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, source.id);
        assert_eq!(records[0].value, source.value);
        model_server.join().unwrap();
    }
    #[test]
    fn document_reader_sentence_factory_commits_all_chunks() {
        let response = json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]});
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (200, response)],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
            ],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "First long sentence. Second long sentence.",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"doc","content":"First long sentence. Second long sentence."}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"sentence","config":{"tokenizer_or_token_counter":"character","chunk_size":25,"chunk_overlap":0}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("Second long sentence."));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }

    #[test]
    fn document_reader_default_gpt2_sentence_factory_commits_all_chunks() {
        let response = json!({"choices":[{"message":{"content":"{\"memory list\":[{\"value\":\"User likes tea\",\"key\":\"tea\"}],\"summary\":\"tea summary\"}"},"finish_reason":"stop"}]});
        let (model, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![(200, response.clone()), (200, response)],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
            ],
        );
        let embedding = model.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        crate::memos_openai_runtime::tests::select_api(&mut context, &model, "reader-model");
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let session = poem_protocol::SessionId::new("factory-reader").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "First long sentence. Second long sentence.",
            "test",
            None,
            json!({"version":1,"mem_cube_id":cube,"sources":[{"type":"doc","content":"First long sentence. Second long sentence."}]}),
        )
        .unwrap();
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"reader-model","api_key":"reader-key","api_base":model,"rate_limit":{"enabled":false},"max_tokens":777}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embedding-key","base_url":embedding,"model_name_or_path":"reader-embed","embedding_dims":2,"max_tokens":3,"headers_extra":{"x-reader-tenant":"tenant-a"}}},"chunker":{"backend":"sentence","config":{"chunk_size":6,"chunk_overlap":0}},"remove_prompt_example":true}}));
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"mem_read","info":{"input_type":"doc","reference_context":"report-2026"},"content":serde_json::to_string(&vec![source.id.clone()]).unwrap()})).unwrap();
        let services = crate::memos_reader_runtime::CanonicalReaderServices::new(context.clone());
        let original = vec![services.get(&task, &source.id).unwrap().unwrap()];
        let settings = services.settings(&task).unwrap();
        let enhanced = services.fine_transfer(&task, &original).unwrap();
        let mut plan = poem_memory::memos_mem_read::prepare_read_plan(
            &task,
            &original,
            enhanced,
            settings.save_rawfile,
            settings.version_switch,
            settings.reorganize,
        )
        .unwrap();
        for mutate_text in [false, true] {
            let saved = plan.enhanced[0].clone();
            if mutate_text {
                plan.enhanced[0].memory = "forged text".into();
            } else {
                plan.enhanced[0].metadata["embedding"] = json!([0., 1.]);
            }
            assert!(
                services
                    .commit(&task, &plan)
                    .unwrap_err()
                    .contains("changed after embedding")
            );
            let unchanged = crate::memory::list_persistent_memories(&context, &session).unwrap();
            assert_eq!(unchanged.len(), 1);
            assert_eq!(unchanged[0].id, source.id);
            plan.enhanced[0] = saved;
        }
        services.commit(&task, &plan).unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].value, "User likes tea");
        assert_eq!(records[0].embedding_model.as_deref(), Some("reader-embed"));
        assert_eq!(records[0].embedding_dimension, Some(2));
        let requests = model_server.join().unwrap();
        let bodies = requests
            .lines()
            .filter(|line| line.starts_with('{'))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let model = bodies
            .iter()
            .filter(|body| body["model"] == "reader-model")
            .last()
            .unwrap()
            .to_string();
        assert!(
            requests
                .to_lowercase()
                .contains("authorization: bearer shared-fixture-key")
        );
        let body: serde_json::Value = serde_json::from_str(&model).unwrap();
        assert_eq!(body["model"], "reader-model");
        assert_eq!(body["max_tokens"], 777);
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "user")
            .unwrap();
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "system")
        );
        let prompt = user["content"].as_str().unwrap();
        assert!(prompt.contains("Document chunk:"));
        assert!(prompt.contains("Second long sentence."));
        assert!(prompt.contains("report-2026"));
        assert!(!prompt.contains("{context}"));
        let embedding = bodies
            .iter()
            .filter(|body| body["model"] == "reader-embed")
            .last()
            .unwrap()
            .to_string();
        assert!(!requests.to_lowercase().contains("x-reader-tenant:"));
        let body: serde_json::Value = serde_json::from_str(&embedding).unwrap();
        assert_eq!(body["model"], "reader-embed");
        assert_eq!(body["input"], json!(["Use"]));
    }
}

pub fn preference_provider(
    binding: &ReaderBinding,
    session: &poem_protocol::SessionId,
) -> Result<Box<dyn SideQueryProvider>, String> {
    if let Some(reader) = &binding.config {
        model_provider(binding, reader.preference_model())
    } else {
        provider(binding, session)
    }
}
#[cfg(test)]
mod chat_scene_http_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn configured_chat_windows_use_actual_http_and_override() {
        let response = |text: &str| json!({"choices":[{"message":{"content":json!({"memory list":[{"value":text,"key":text}],"summary":"window summary"}).to_string()}}]});
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            vec![
                (200, response("first memory")),
                (200, response("second memory")),
                (200, response("override memory")),
            ],
            vec![
                (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[0.,1.]}]})),
                (200, json!({"data":[{"index":0,"embedding":[1.,1.]}]})),
            ],
        );
        let embedding_api = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_owned());
        context.allow_write = true;
        context.runtime_config.project.sandbox = None;
        crate::memos_openai_runtime::tests::select_api(
            &mut context,
            &model_api,
            "configured-reader",
        );
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"configured-reader","api_key":"reader-key","api_base":model_api,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding_api,"model_name_or_path":"actual-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{}},"chat_window_max_tokens":8,"chat_chunker":{"config":{"chunk_length":1,"chunk_type":"content_length"}},"future_option":{"retained":true},"remove_prompt_example":true}}));
        let binding = bind(&context).unwrap();
        let client = embedding_client(&binding).unwrap();
        let session = poem_protocol::SessionId::new("sync-chat").unwrap();
        let embed = |text: &str| {
            let batch = client
                .embed(&[text.to_owned()])
                .map_err(|reason| SideQueryError::RequestFailed { reason })?;
            Ok((
                batch.vectors[0].clone(),
                Some(
                    json!({"model":batch.model,"endpoint":batch.endpoint,"version":"test-real-http"}),
                ),
            ))
        };
        let scenes = json!([[{"role":"user","content":"I drink green tea every morning before I go to work."},{"role":"assistant","content":"You enjoy tea before work."}]]);
        let info = json!({"user_id":"root","session_id":session.as_str(),"custom_tags":["drink"],"custom":true});
        let output = read_chat_scene_with_embedding(
            &binding,
            &session,
            &scenes,
            &info,
            None,
            ChatReadMode::Fine,
            None,
            None,
            &embed,
        )
        .unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].len(), 2);
        assert_eq!(
            output[0][0].metadata["sources"].as_array().unwrap().len(),
            1
        );
        assert_eq!(
            output[0][1].metadata["sources"].as_array().unwrap().len(),
            2
        );
        assert_eq!(
            output[0][0].metadata["embedding_identity"]["model"],
            "actual-embed"
        );
        assert_eq!(output[0][1].metadata["embedding"], json!([0., 1.]));
        assert_eq!(output[0][1].metadata["info"], json!({"custom":true}));
        let overridden = read_chat_scene_with_embedding(
            &binding,
            &session,
            &scenes,
            &info,
            None,
            ChatReadMode::Fine,
            Some(10000),
            Some(0),
            &embed,
        )
        .unwrap();
        assert_eq!(overridden[0].len(), 1);
        assert_eq!(overridden[0][0].memory, "override memory");
        let request = model_server.join().unwrap();
        assert!(request.contains("configured-reader"));
        assert!(request.contains("I drink green tea"));
        assert!(request.contains("You enjoy tea"));
        assert!(request.contains("drink"));
        assert!(request.contains("actual-embed"));
        assert!(request.contains("override memory"));
    }
    #[test]
    fn invalid_sync_options_fail_before_network_calls_and_fast_skips_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_owned());
        context.runtime_config.project.sandbox = None;
        let value = json!({"backend":"simple_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"unreachable","api_key":"key","api_base":"http://127.0.0.1:1/v1","rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"key","base_url":"http://127.0.0.1:2/v1","model_name_or_path":"unreachable"}},"chunker":{"backend":"markdown","config":{}},"chat_window_max_tokens":"invalid"}});
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), value.clone());
        let binding = bind(&context).unwrap();
        let session = poem_protocol::SessionId::new("fast-chat").unwrap();
        let scenes = json!([[{"role":"user","content":"tea"}]]);
        assert!(
            read_chat_scene_with_embedding(
                &binding,
                &session,
                &scenes,
                &json!({}),
                None,
                ChatReadMode::Fine,
                None,
                None,
                &|_| panic!()
            )
            .unwrap_err()
            .contains("chat_window_max_tokens")
        );
        let mut value = value;
        value["config"]["chat_window_max_tokens"] = json!(1024);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), value);
        let binding = bind(&context).unwrap();
        let output = read_chat_scene_with_embedding(
            &binding,
            &session,
            &scenes,
            &json!({}),
            None,
            ChatReadMode::Fast,
            None,
            None,
            &|_| Ok((vec![1.], None)),
        )
        .unwrap();
        assert_eq!(output[0][0].metadata["memory_type"], "UserMemory");
        assert_eq!(output[0][0].metadata["tags"], json!(["mode:fast"]));
    }
}
#[cfg(test)]
mod strategy_reader_http_tests {
    use super::*;
    use serde_json::json;
    fn config(model: &str, embedding: &str) -> serde_json::Value {
        json!({"backend":"strategy_struct","config":{"llm":{"backend":"openai","config":{"model_name_or_path":"strategy-model","api_key":"model-key","api_base":model,"rate_limit":{"enabled":false}}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"embed-key","base_url":embedding,"model_name_or_path":"strategy-embed","embedding_dims":2}},"chunker":{"backend":"markdown","config":{}},"chat_chunker":{"backend":"ignored","config":{"chunk_type":"default","chunk_session":3,"chunk_overlap":0}},"chat_window_max_tokens":1024,"remove_prompt_example":true}})
    }
    #[test]
    fn strategy_session_content_length_and_raw_transfer_execute_real_http() {
        let response = |text: &str| json!({"choices":[{"message":{"content":json!({"memory list":[{"value":text,"memory_type":"UserMemory","key":text}],"summary":"strategy summary"}).to_string()}}]});
        let (model_api, model_server) = crate::memos_openai_runtime::tests::shared_server(
            ["session", "length-first", "length-second", "raw-strategy"]
                .into_iter()
                .map(|text| (200, response(text)))
                .collect(),
            (0..4)
                .map(|_| (200, json!({"data":[{"index":0,"embedding":[1.,0.]}]})))
                .collect(),
        );
        let embedding_api = model_api.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_owned());
        context.runtime_config.project.sandbox = None;
        crate::memos_openai_runtime::tests::select_api(&mut context, &model_api, "strategy-model");
        context.allow_write = true;
        let value = config(&model_api, &embedding_api);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), value.clone());
        let session = poem_protocol::SessionId::new("strategy-chat").unwrap();
        let binding = bind(&context).unwrap();
        let client = embedding_client(&binding).unwrap();
        let embed = |text: &str| {
            let batch = client
                .embed(&[text.into()])
                .map_err(|reason| SideQueryError::RequestFailed { reason })?;
            Ok((
                batch.vectors[0].clone(),
                Some(
                    json!({"model":batch.model,"version":"actual-http","endpoint":batch.endpoint}),
                ),
            ))
        };
        let scenes = json!([[{"role":"user","content":"aaaa"},{"role":"assistant","content":"bbbb"},{"role":"user","content":"cccc"}]]);
        let info = json!({"user_id":"root","session_id":session.as_str(),"custom_tags":["strategy"],"retained":true});
        let groups = read_chat_scene_with_embedding(
            &binding,
            &session,
            &scenes,
            &info,
            None,
            ChatReadMode::Fine,
            None,
            None,
            &embed,
        )
        .unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0][0].memory, "session");
        assert_eq!(
            groups[0][0].metadata["sources"].as_array().unwrap().len(),
            3
        );
        let mut value = value;
        value["config"]["chat_chunker"]["config"] =
            json!({"chunk_type":"content_length","chunk_length":8});
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), value);
        let length_binding = bind(&context).unwrap();
        let groups = read_chat_scene_with_embedding(
            &length_binding,
            &session,
            &scenes,
            &info,
            None,
            ChatReadMode::Fine,
            None,
            None,
            &embed,
        )
        .unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0][0].memory, "length-first");
        assert_eq!(groups[1][0].memory, "length-second");
        assert_eq!(groups[1][0].metadata["sources"][0]["content"], "bbbb");
        assert_eq!(
            groups[1][0].metadata["embedding_identity"]["model"],
            "strategy-embed"
        );
        assert_eq!(groups[1][0].metadata["info"], json!({"retained":true}));
        let mut raw = poem_memory::memos::TextualMemoryItem::new("user: raw strategy conversation");
        raw.metadata = json!({"user_id":"root","session_id":session.as_str(),"sources":[{"type":"chat","role":"user","content":"raw strategy conversation"}]});
        let transferred =
            transfer_chat_with_embedding(&length_binding, &session, &raw, &[], None, &embed)
                .unwrap();
        assert_eq!(transferred[0].memory, "raw-strategy");
        assert_eq!(
            transferred[0].metadata["embedding_identity"]["model"],
            "strategy-embed"
        );
        let request = model_server.join().unwrap();
        assert!(request.contains("Strict attribution"));
        assert!(request.contains("raw strategy conversation"));
        assert!(request.contains("strategy-model"));
        assert_eq!(
            request
                .lines()
                .filter(|line| line.starts_with("POST "))
                .count(),
            8
        );
        assert!(request.contains("raw-strategy"));
        assert!(request.contains("strategy-embed"));
    }
    #[test]
    fn invalid_strategy_config_fails_at_bind_before_model_requests() {
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.sandbox = None;
        for chunker in [
            serde_json::Value::Null,
            json!({}),
            json!({"config":{"chunk_type":"default","chunk_session":2,"chunk_overlap":2}}),
            json!({"config":{"chunk_type":"content_length","chunk_length":"bad"}}),
        ] {
            let mut value = config("http://127.0.0.1:1/v1", "http://127.0.0.1:2/v1");
            value["config"]["chat_chunker"] = chunker;
            context
                .runtime_config
                .project
                .legacy_extra
                .insert("memoryReader".into(), value);
            assert!(bind(&context).is_err());
        }
    }
}
