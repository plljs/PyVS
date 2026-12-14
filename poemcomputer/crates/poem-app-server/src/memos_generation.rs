//! Shared provider binding for memory chat and reasoning. No independent HTTP client.
use poem_memory::memos_openai::{Completion, Overrides};
use serde_json::Value;
use std::sync::Arc;

pub trait MemoryModel: Send + Sync {
    fn generate(&self, messages: &Value, options: &Overrides) -> Result<String, String>;
    fn generate_for_operation(
        &self,
        _operation: &str,
        messages: &Value,
        options: &Overrides,
    ) -> Result<String, String> {
        self.generate(messages, options)
    }
    fn generate_stream_for_operation(
        &self,
        _operation: &str,
        messages: &Value,
        options: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        self.generate_stream(messages, options, emit)
    }
    fn generate_stream(
        &self,
        messages: &Value,
        options: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String>;
}

pub trait MemoryExtractor: Send + Sync {
    fn extract(
        &self,
        identity: &crate::memory_api::MemoryIdentity,
        messages: &Value,
    ) -> Result<Vec<poem_db::MemoryEntry>, String>;
}

struct RuntimeExtractor(poem_cli::CliContext);
impl MemoryExtractor for RuntimeExtractor {
    fn extract(
        &self,
        identity: &crate::memory_api::MemoryIdentity,
        messages: &Value,
    ) -> Result<Vec<poem_db::MemoryEntry>, String> {
        use serde_json::json;
        use sha2::{Digest, Sha256};
        let user = identity
            .user_id
            .as_ref()
            .ok_or("fine-reading requires a user identity")?;
        let session = poem_protocol::SessionId::new(
            identity
                .session_id
                .clone()
                .ok_or("fine-reading requires sessionId")?,
        )
        .map_err(|e| e.to_string())?;
        let binding = poem_cli::memos_reader_factory::bind(&self.0)?;
        let client = poem_cli::memos_reader_factory::embedding_client(&binding)?;
        let embedding = poem_config::memory_embedding::parse(
            binding
                .context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryEmbedding")
                .ok_or("reader embedding is not configured")?,
        )?;
        let (_, primary_version) = poem_cli::memory::embedding_client(&binding.context, &embedding)
            .map_err(|e| e.to_string())?;
        let embed = |text: &str| {
            let batch = client
                .embed(&[text.to_owned()])
                .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
            let version = if batch.used_backup {
                format!(
                    "memos-openai-v1:{:x}",
                    Sha256::digest(
                        format!(
                            "{}:{}:{:?}",
                            batch.endpoint.trim_end_matches("/embeddings"),
                            batch.model,
                            embedding.dimensions
                        )
                        .as_bytes()
                    )
                )
            } else {
                primary_version.clone()
            };
            let vector = batch.vectors.into_iter().next().ok_or_else(|| {
                poem_memory::SideQueryError::RequestFailed {
                    reason: "reader returned no embedding".into(),
                }
            })?;
            Ok((vector, Some(json!({"model":batch.model,"version":version}))))
        };
        struct NoFiles;
        impl poem_memory::memos_scene::SceneFileParser for NoFiles {
            fn parse_local_if_present(&self, _: &str) -> Result<Option<String>, String> {
                Err("chat fine-reading cannot read files".into())
            }
        }
        let scenes = json!(poem_memory::memos_scene::coerce_scene_data(
            &json!([messages]),
            "chat",
            &chrono::Utc::now().to_rfc3339(),
            &NoFiles
        )?);
        let info =
            json!({"user_id":user,"session_id":session.as_str(),"mem_cube_id":identity.cube_id});
        let groups = poem_cli::memos_reader_factory::read_chat_scene_with_embedding(
            &binding,
            &session,
            &scenes,
            &info,
            None,
            poem_cli::memos_reader_factory::ChatReadMode::Fine,
            None,
            None,
            &embed,
        )?;
        let mut entries = Vec::new();
        for item in groups.into_iter().flatten() {
            let mut e = poem_db::MemoryEntry::new(
                session.clone(),
                poem_db::MemoryScope::Project,
                format!("chat_fine:{}", item.id),
                item.memory,
            )
            .with_ownership(
                identity.workspace_id.clone(),
                identity.user_id.clone(),
                identity.agent_id.clone(),
            )
            .with_source("chat_fine");
            e.id = item.id;
            e.metadata = item.metadata;
            e.metadata["mem_cube_id"] = json!(identity.cube_id);
            e.metadata["memory_mode"] = "memos".into();
            let model = e.metadata["embedding_identity"]["model"]
                .as_str()
                .ok_or("missing extraction model provenance")?
                .to_owned();
            let version = e.metadata["embedding_identity"]["version"]
                .as_str()
                .ok_or("missing extraction embedding provenance")?
                .to_owned();
            let vector: Vec<f64> = serde_json::from_value(e.metadata["embedding"].clone())
                .map_err(|_| "invalid extraction embedding")?;
            if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
                return Err("extraction embedding must be nonempty and finite".into());
            }
            let dimension =
                u32::try_from(vector.len()).map_err(|_| "extraction embedding too large")?;
            e = e.with_embedding(&model, &version, dimension, false);
            e.metadata["embedding_model"] = json!(model);
            e.metadata["embedding_version"] = json!(version);
            e.metadata
                .as_object_mut()
                .ok_or("invalid extraction metadata")?
                .remove("embedding_identity");
            e.validate()?;
            entries.push(e);
        }
        Ok(entries)
    }
}

pub fn configured_extractor(
    context: &poem_cli::CliContext,
) -> Result<Option<Arc<dyn MemoryExtractor>>, String> {
    if context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryReader")
        .is_none_or(|v| v.is_null())
    {
        return Ok(None);
    }
    // Validate the same factory/configuration before spending a chat generation.
    let _ = poem_cli::memos_reader_factory::bind(context)?;
    Ok(Some(Arc::new(RuntimeExtractor(context.clone()))))
}

pub struct RuntimeMemoryModel(pub Arc<poem_cli::memos_llm_factory::ModelLlm>);

struct RuntimeRetriever {
    context: poem_cli::CliContext,
    config: Option<poem_config::memory_embedding::MemoryEmbeddingConfig>,
    reranker: Option<poem_cli::memos_reranker_factory::Reranker>,
    task_model: Option<Arc<poem_cli::memos_llm_factory::ModelLlm>>,
    advanced_model: Option<Arc<poem_cli::memos_llm_factory::ModelLlm>>,
}
impl RuntimeRetriever {
    fn graph_scores(
        &self,
        query: &str,
        entries: &[poem_db::MemoryEntry],
    ) -> Result<Vec<(String, f64)>, String> {
        poem_cli::memos_cube_runtime::canonical_graph_scores(
            &self.context,
            query,
            entries,
            self.config.is_some(),
            false, // Common ranking applies the caller's rerank switch exactly once.
        )
    }
}
impl crate::memos_retrieval::MemoryRetriever for RuntimeRetriever {
    fn uses_native_graph(&self) -> bool {
        self.context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryGraph")
            .is_some_and(|v| !v.is_null())
    }

    fn has_remote_cube(&self, identity: &crate::memory_api::MemoryIdentity) -> bool {
        self.context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubes")
            .and_then(Value::as_object)
            .is_some_and(|cubes| cubes.contains_key(&identity.cube_id))
    }
    fn bind_remote(
        self: Arc<Self>,
        identity: &crate::memory_api::MemoryIdentity,
    ) -> Result<
        Option<(
            Vec<poem_db::MemoryEntry>,
            Arc<dyn crate::memos_retrieval::MemoryRetriever>,
        )>,
        String,
    > {
        use poem_memory::memos_cube::MemoryType;
        let Some(value) = self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubes")
            .and_then(Value::as_object)
            .and_then(|cubes| cubes.get(&identity.cube_id))
        else {
            return Ok(None);
        };
        if identity.workspace_id
            != poem_cli::memory::memory_workspace_id(&self.context.workspace_root)
        {
            return Err("remote Cube workspace mismatch".into());
        }
        let user = identity
            .user_id
            .as_deref()
            .ok_or("remote Cube requires user identity")?;
        let session = identity
            .session_id
            .as_deref()
            .unwrap_or("memos-remote-read");
        let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
            value,
            &std::env::vars().collect(),
            &self.context.workspace_root,
        )?;
        if config.settings.user_id != user || config.settings.cube_id != identity.cube_id {
            return Err("remote Cube configuration ownership mismatch".into());
        }
        let mut execution = self.context.clone();
        execution.config.insert("userId".into(), user.into());
        execution.agent_worker_name = identity.agent_id.clone();
        let facade = poem_cli::memos_service_runtime::MosFacade::new(
            execution,
            poem_protocol::SessionId::new(session).map_err(|e| e.to_string())?,
        );
        let mut originals = std::collections::HashMap::new();
        let mut embedders = std::collections::BTreeMap::new();
        let fallback_model = config
            .text_mem
            .tree
            .as_ref()
            .map(|tree| &tree.dispatcher_llm)
            .or(config.text_mem.extractor_llm.as_ref())
            .or(config.pref_mem.extractor_llm.as_ref());
        let cube_model = fallback_model
            .map(|model| {
                poem_cli::memos_llm_factory::ModelFactory::from_context(&self.context)?.get(model)
            })
            .transpose()?;
        let mut entries = Vec::new();
        for (slot, component) in [
            (MemoryType::Text, &config.text_mem),
            (MemoryType::Preference, &config.pref_mem),
        ] {
            let backend = component.backend.as_str();
            if !matches!(
                backend,
                "tree_text" | "simple_tree_text" | "pref_text" | "simple_pref_text"
            ) {
                continue;
            }
            let mut embedding_context = self.context.clone();
            embedding_context.runtime_config.project.legacy_extra.insert("memoryCubeReader".into(),serde_json::json!({
                "backend":"simple_struct","config":{
                    "llm":component.extractor_llm.as_ref().ok_or("remote Cube extractor configuration missing")?.to_value(),
                    "embedder":component.embedder.as_ref().ok_or("remote Cube embedder missing")?.to_value(),
                    "chunker":{"backend":"markdown","config":{}}
                }}));
            embedders.insert(
                slot,
                poem_cli::memos_embedding_runtime::ConfiguredEmbedding::from_context(
                    &embedding_context,
                )?,
            );
            for item in facade
                .cube_get_all(&identity.cube_id, slot)
                .map_err(|e| e.to_string())?
            {
                if entries.len() >= 10000 {
                    return Err("remote Cube snapshot exceeds 10000 records".into());
                }
                if item
                    .metadata
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !matches!(s, "activated" | "active"))
                {
                    continue;
                }
                if item
                    .metadata
                    .get("deleted_at")
                    .is_some_and(|v| !v.is_null())
                {
                    continue;
                }
                if item
                    .metadata
                    .get("expires_at")
                    .and_then(Value::as_i64)
                    .is_some_and(|v| v <= chrono::Utc::now().timestamp())
                {
                    continue;
                }
                let entry = remote_entry(identity, slot, &item)?;
                // Complete backend object is retained separately from response metadata.
                originals.insert(entry.id.clone(), (entry.clone(), slot, item));
                entries.push(entry);
            }
        }
        Ok(Some((
            entries,
            Arc::new(RemoteSnapshotRetriever {
                inner: self,
                originals,
                embedders,
                cube_model,
            }),
        )))
    }
    fn supports_deep_search(&self) -> bool {
        self.advanced_model.is_some() || self.task_model.is_some()
    }
    fn advanced_generate(&self, prompt: &str) -> Result<String, String> {
        let model = self
            .advanced_model
            .as_ref()
            .or(self.task_model.as_ref())
            .ok_or("AdvancedSearcher model is not bound")?;
        match model.generate_for_operation(
            "memory_advanced_search",
            &serde_json::json!([{"role":"user","content":prompt}]),
            &Overrides::default(),
        )? {
            Completion::Text(text) => Ok(text),
            Completion::ToolCalls(_) => Err("AdvancedSearcher requires a text response".into()),
        }
    }

    fn task_queries(&self, query: &str) -> Result<Option<Vec<String>>, String> {
        let Some(model) = &self.task_model else {
            return Ok(None);
        };
        let goal =
            poem_memory::memos_structured_recall::parse_fine_task(query, "", &[], |prompt| {
                match model.generate_for_operation(
                    "memory_task_parse",
                    &serde_json::json!([{"role":"user","content":prompt}]),
                    &Overrides::default(),
                )? {
                    Completion::Text(text) => Ok(text),
                    Completion::ToolCalls(_) => Err("task parsing requires a text response".into()),
                }
            });
        let mut query = query.to_owned();
        Ok(Some(
            poem_memory::memos_structured_recall::task_embedding_texts(&mut query, &goal),
        ))
    }
    fn embeddings(
        &self,
        entries: &[poem_db::MemoryEntry],
    ) -> Result<Option<Vec<Vec<f64>>>, String> {
        let Some(config) = &self.config else {
            return Ok(None);
        };
        if entries.len() > 10000 {
            return Err("too many MMR embedding candidates".into());
        }
        let (client, _) =
            poem_cli::memory::embedding_client(&self.context, config).map_err(|e| e.to_string())?;
        let mut vectors = Vec::new();
        for batch in entries.chunks(128) {
            let output =
                client.embed(&batch.iter().map(|e| e.value.clone()).collect::<Vec<_>>())?;
            if output.len() != batch.len() {
                return Err("MMR embedding count mismatch".into());
            }
            vectors.extend(output);
        }
        Ok(Some(vectors))
    }
    fn scores(
        &self,
        query: &str,
        entries: &[poem_db::MemoryEntry],
    ) -> Result<Vec<(String, f64)>, String> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        if entries.len() > 10000 {
            return Err("too many candidates for local embedding retrieval".into());
        }
        if self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryGraph")
            .is_some_and(|value| !value.is_null())
        {
            return self.graph_scores(query, entries);
        }
        let Some(config) = &self.config else {
            return Ok(crate::memos_retrieval::lexical_scores(query, entries));
        };
        let (client, _) =
            poem_cli::memory::embedding_client(&self.context, config).map_err(|e| e.to_string())?;
        let query = client
            .embed(&[query.into()])?
            .into_iter()
            .next()
            .ok_or("missing query embedding")?;
        let mut scores = Vec::new();
        for batch in entries.chunks(128) {
            let texts = batch.iter().map(|e| e.value.clone()).collect::<Vec<_>>();
            let vectors = client.embed(&texts)?;
            if vectors.len() != batch.len() {
                return Err("embedding response count mismatch".into());
            }
            for (entry, vector) in batch.iter().zip(vectors) {
                scores.push((
                    entry.id.clone(),
                    poem_memory::memos_reranker::cosine(&query, &vector)?,
                ));
            }
        }
        Ok(scores)
    }
    fn rerank(
        &self,
        query: &str,
        entries: &[poem_db::MemoryEntry],
    ) -> Result<Option<Vec<(String, f64)>>, String> {
        let Some(reranker) = &self.reranker else {
            return Ok(None);
        };
        if entries.is_empty() {
            return Ok(Some(vec![]));
        }
        let items = entries
            .iter()
            .map(|entry| {
                let mut item = poem_memory::memos::TextualMemoryItem::new(entry.value.clone());
                item.id = entry.id.clone();
                item.metadata = entry.metadata.clone();
                item
            })
            .collect::<Vec<_>>();
        // Canonical records remain authoritative: strategy-generated text never replaces storage.
        let ranked = reranker.rerank(query, &items, None, items.len(), None)?;
        let mut scores = std::collections::HashMap::<String, f64>::new();
        for (item, score) in ranked {
            scores
                .entry(item.id)
                .and_modify(|old| *old = old.max(score))
                .or_insert(score);
        }
        Ok(Some(scores.into_iter().collect()))
    }
}

fn remote_entry(
    identity: &crate::memory_api::MemoryIdentity,
    slot: poem_memory::memos_cube::MemoryType,
    item: &poem_memory::memos::TextualMemoryItem,
) -> Result<poem_db::MemoryEntry, String> {
    use sha2::{Digest, Sha256};
    let snapshot =
        serde_json::to_vec(&(identity, format!("{slot:?}"), item)).map_err(|e| e.to_string())?;
    let digest = Sha256::digest(snapshot);
    let mut opaque = [0u8; 16];
    opaque.copy_from_slice(&digest[..16]);
    // A protocol-valid opaque handle, never a test for authorization or origin.
    let id = uuid::Uuid::from_bytes(opaque).to_string();
    let mut entry = poem_db::MemoryEntry::new(
        poem_protocol::SessionId::new(
            identity
                .session_id
                .as_deref()
                .unwrap_or("memos-remote-read"),
        )
        .map_err(|e| e.to_string())?,
        poem_db::MemoryScope::Session,
        id.clone(),
        item.memory.clone(),
    );
    entry.id = id;
    entry.created_at = 0;
    entry.updated_at = 0;
    entry.metadata = item.metadata.clone();
    entry.workspace_id = identity.workspace_id.clone();
    entry.owner_user_id = identity.user_id.clone();
    entry.owner_agent_id = identity.agent_id.clone();
    entry.source = "remote_cube".into();
    Ok(entry)
}

struct RemoteSnapshotRetriever {
    inner: Arc<RuntimeRetriever>,
    cube_model: Option<Arc<poem_cli::memos_llm_factory::ModelLlm>>,
    embedders: std::collections::BTreeMap<
        poem_memory::memos_cube::MemoryType,
        poem_cli::memos_embedding_runtime::ConfiguredEmbedding,
    >,
    originals: std::collections::HashMap<
        String,
        (
            poem_db::MemoryEntry,
            poem_memory::memos_cube::MemoryType,
            poem_memory::memos::TextualMemoryItem,
        ),
    >,
}
impl crate::memos_retrieval::MemoryRetriever for RemoteSnapshotRetriever {
    fn uses_native_graph(&self) -> bool {
        true
    }
    fn supports_deep_search(&self) -> bool {
        self.inner.supports_deep_search() || self.cube_model.is_some()
    }
    fn advanced_generate(&self, prompt: &str) -> Result<String, String> {
        if self.inner.supports_deep_search() {
            return self.inner.advanced_generate(prompt);
        }
        match self
            .cube_model
            .as_ref()
            .ok_or("remote Cube reasoner missing")?
            .generate_for_operation(
                "memory_advanced_search",
                &serde_json::json!([{"role":"user","content":prompt}]),
                &Overrides::default(),
            )? {
            Completion::Text(text) => Ok(text),
            Completion::ToolCalls(_) => Err("remote Cube reasoner requires text".into()),
        }
    }
    fn task_queries(&self, query: &str) -> Result<Option<Vec<String>>, String> {
        if let Some(queries) = self.inner.task_queries(query)? {
            return Ok(Some(queries));
        }
        let Some(model) = &self.cube_model else {
            return Ok(None);
        };
        let goal =
            poem_memory::memos_structured_recall::parse_fine_task(query, "", &[], |prompt| {
                match model.generate_for_operation(
                    "memory_task_parse",
                    &serde_json::json!([{"role":"user","content":prompt}]),
                    &Overrides::default(),
                )? {
                    Completion::Text(text) => Ok(text),
                    Completion::ToolCalls(_) => Err("task parsing requires a text response".into()),
                }
            });
        let mut query = query.to_owned();
        Ok(Some(
            poem_memory::memos_structured_recall::task_embedding_texts(&mut query, &goal),
        ))
    }
    fn embeddings(
        &self,
        entries: &[poem_db::MemoryEntry],
    ) -> Result<Option<Vec<Vec<f64>>>, String> {
        let mut vectors = Vec::new();
        for entry in entries {
            if let Some((snapshot, slot, _)) = self
                .originals
                .get(&entry.id)
                .filter(|(snapshot, _, _)| snapshot == entry)
            {
                let client = self
                    .embedders
                    .get(slot)
                    .ok_or("remote slot embedder missing")?;
                vectors.push(
                    client
                        .embed(&[snapshot.value.clone()])?
                        .into_iter()
                        .next()
                        .ok_or("remote embedding missing")?,
                );
            } else {
                let mut local = self
                    .inner
                    .embeddings(std::slice::from_ref(entry))?
                    .ok_or("local MMR embedder missing")?;
                if local.len() != 1 {
                    return Err("local MMR embedding count mismatch".into());
                }
                vectors.push(local.remove(0));
            }
        }
        Ok(Some(vectors))
    }
    fn rerank(
        &self,
        query: &str,
        entries: &[poem_db::MemoryEntry],
    ) -> Result<Option<Vec<(String, f64)>>, String> {
        self.inner.rerank(query, entries)
    }
    fn scores(
        &self,
        query: &str,
        entries: &[poem_db::MemoryEntry],
    ) -> Result<Vec<(String, f64)>, String> {
        let (remote, local): (Vec<_>, Vec<_>) = entries.iter().cloned().partition(|entry| {
            self.originals
                .get(&entry.id)
                .is_some_and(|(snapshot, _, _)| snapshot == entry)
        });
        let mut scores = if local.is_empty() {
            Vec::new()
        } else {
            self.inner.scores(query, &local)?
        };
        for (slot, client) in &self.embedders {
            let remote = remote
                .iter()
                .filter(|entry| {
                    self.originals
                        .get(&entry.id)
                        .is_some_and(|(_, source_slot, _)| source_slot == slot)
                })
                .collect::<Vec<_>>();
            if remote.is_empty() {
                continue;
            }
            let query_vector = client
                .embed(&[query.into()])?
                .into_iter()
                .next()
                .ok_or("missing remote query embedding")?;
            let mut vectors = Vec::new();
            for batch in remote.chunks(128) {
                vectors.extend(
                    client.embed(&batch.iter().map(|e| e.value.clone()).collect::<Vec<_>>())?,
                );
            }
            if vectors.len() != remote.len() {
                return Err("remote embedding count mismatch".into());
            }
            for (entry, vector) in remote.iter().zip(vectors) {
                scores.push((
                    entry.id.clone(),
                    poem_memory::memos_reranker::cosine(&query_vector, &vector)?,
                ));
            }
        }
        Ok(scores)
    }
}

/// Local cosine retrieval uses the same model and network policy as CLI ingestion.
/// Remote vector indexing remains the durable outbox worker's responsibility.
pub fn configured_retriever(
    context: &poem_cli::CliContext,
) -> Result<Option<Arc<dyn crate::memos_retrieval::MemoryRetriever>>, String> {
    let value = match std::env::var("MEMOS_EMBEDDING_CONFIG").ok() {
        Some(text) => Some(
            serde_json::from_str::<Value>(&text)
                .map_err(|_| "invalid MEMOS_EMBEDDING_CONFIG JSON")?,
        ),
        None => context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryEmbedding")
            .cloned(),
    };
    let config = value
        .filter(|v| !v.is_null())
        .map(|v| poem_config::memory_embedding::parse(&v))
        .transpose()?;
    let reranker = context.runtime_config.project.legacy_extra.get("memoryReranker").filter(|v| !v.is_null()).map(|value| {
        let config = poem_config::memos_reranker_config::RerankerConfigFactory::parse(value)?;
        if !matches!(config.backend.to_lowercase().as_str(), "http_bge" | "bge" | "http_bge_strategy" | "bge_strategy") { return Err("server memoryReranker currently requires HTTP BGE; local cosine belongs to embedding recall".into()); }
        poem_cli::memos_reranker_factory::Reranker::from_config(context, &config)
    }).transpose()?;
    let task_model = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryRecallLlm")
        .filter(|value| !value.is_null())
        .map(|value| {
            let config = poem_config::memos_llm::LlmConfigFactory::parse(
                value,
                &std::env::vars().collect(),
            )?;
            let config = poem_cli::memos_llm_factory::resolve_role(context, &config, "parse")?;
            poem_cli::memos_llm_factory::ModelFactory::from_context(context)?.get(&config)
        })
        .transpose()?;
    let advanced_model = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryProcessLlm")
        .or_else(|| {
            context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryRecallLlm")
        })
        .filter(|value| !value.is_null())
        .map(|value| {
            let config = poem_config::memos_llm::LlmConfigFactory::parse(
                value,
                &std::env::vars().collect(),
            )?;
            let config = poem_cli::memos_llm_factory::resolve_role(context, &config, "reason")?;
            poem_cli::memos_llm_factory::ModelFactory::from_context(context)?.get(&config)
        })
        .transpose()?;
    if config.is_none()
        && reranker.is_none()
        && task_model.is_none()
        && advanced_model.is_none()
        && !context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryGraph")
            .is_some_and(|value| !value.is_null())
        && !context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubes")
            .is_some_and(|v| !v.is_null())
    {
        return Ok(None);
    }
    Ok(Some(Arc::new(RuntimeRetriever {
        context: context.clone(),
        config,
        reranker,
        task_model,
        advanced_model,
    })))
}
impl MemoryModel for RuntimeMemoryModel {
    fn generate_for_operation(
        &self,
        operation: &str,
        messages: &Value,
        options: &Overrides,
    ) -> Result<String, String> {
        match self
            .0
            .generate_for_operation(operation, messages, options)?
        {
            Completion::Text(text) => Ok(text),
            Completion::ToolCalls(_) => {
                Err("memory operation requires text; no tool executor configured".into())
            }
        }
    }
    fn generate(&self, messages: &Value, options: &Overrides) -> Result<String, String> {
        self.generate_for_operation("memory_answer", messages, options)
    }
    fn generate_stream_for_operation(
        &self,
        operation: &str,
        messages: &Value,
        options: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        self.0
            .generate_stream_for_operation(operation, messages, options, emit)
    }
    fn generate_stream(
        &self,
        messages: &Value,
        options: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        self.generate_stream_for_operation("memory_answer", messages, options, emit)
    }
}

pub fn context_for_workspace(workspace: &std::path::Path) -> Result<poem_cli::CliContext, String> {
    let config = poem_config::load_runtime_config(
        workspace,
        None,
        poem_config::EnvConfig::from_map(&std::env::vars().collect()),
        Default::default(),
    )
    .map_err(|_| "could not load memory server configuration".to_string())?;
    let context = poem_cli::CliContext::from_runtime_config(config)
        .with_workspace_root(workspace.to_path_buf());
    Ok(context)
}

/// Server-side config in existing MemOS {backend,config} format. The request
/// never controls endpoint or credentials; shared runtime network policy applies.
pub fn configured_model(
    context: &poem_cli::CliContext,
) -> Result<Option<Arc<dyn MemoryModel>>, String> {
    let value = match std::env::var("MEMOS_CHAT_LLM_CONFIG").ok() {
        Some(text) => Some(
            serde_json::from_str::<Value>(&text)
                .map_err(|_| "invalid MEMOS_CHAT_LLM_CONFIG JSON")?,
        ),
        None => context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryChatModel")
            .cloned(),
    };
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let config =
        poem_config::memos_llm::LlmConfigFactory::parse(&value, &std::env::vars().collect())?;
    let factory = poem_cli::memos_llm_factory::ModelFactory::from_context(context)?;
    Ok(Some(Arc::new(RuntimeMemoryModel(factory.get(&config)?))))
}

/// Dream uses the process/recall model and its dream role, with chat as fallback.
pub(crate) fn configured_dream_model(
    context: &poem_cli::CliContext,
) -> Result<Option<Arc<dyn MemoryModel>>, String> {
    let extra = &context.runtime_config.project.legacy_extra;
    let Some(value) = [
        "memoryProcessLlm",
        "memoryStructureLlm",
        "memoryRecallLlm",
        "memoryChatModel",
    ]
    .iter()
    .find_map(|key| extra.get(*key).filter(|v| !v.is_null())) else {
        return Ok(None);
    };
    let config =
        poem_config::memos_llm::LlmConfigFactory::parse(value, &std::env::vars().collect())?;
    let config = poem_cli::memos_llm_factory::resolve_role(context, &config, "dream")?;
    let factory = poem_cli::memos_llm_factory::ModelFactory::from_context(context)?;
    Ok(Some(Arc::new(RuntimeMemoryModel(factory.get(&config)?))))
}

#[cfg(test)]
mod task_parser_tests {
    use super::*;
    use crate::memos_retrieval::MemoryRetriever;
    use std::io::{Read, Write};

    #[test]
    fn runtime_task_parser_calls_model_and_preserves_query_order() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 2048];
            let request = loop {
                let n = socket.read(&mut buffer).unwrap();
                assert_ne!(n, 0);
                bytes.extend_from_slice(&buffer[..n]);
                if let Some(index) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&bytes[..index]);
                    let length = header
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap();
                    if bytes.len() >= index + 4 + length {
                        break serde_json::from_slice::<Value>(
                            &bytes[index + 4..index + 4 + length],
                        )
                        .unwrap();
                    }
                }
            };
            let system = request["messages"][0]["content"].as_str().unwrap();
            assert!(system.starts_with("You are Poem Code, an interactive CLI tool"));
            assert!(system.contains("Host memory_task_parse output contract"));
            assert!(
                request["messages"][1]["content"]
                    .as_str()
                    .unwrap()
                    .contains("original task")
            );
            let content = serde_json::json!({"rephrased_instruction":"rewritten","memories":["evidence","rewritten"]}).to_string();
            let body =
                serde_json::json!({"choices":[{"message":{"role":"assistant","content":content}}]})
                    .to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let config = poem_config::memos_llm::LlmConfigFactory::parse(&serde_json::json!({
            "backend":"openai","config":{"api_base":format!("http://{address}/v1"),
            "api_key":"fixture","model_name_or_path":"task-model","rate_limit":{"enabled":false}}
        }), &Default::default()).unwrap();
        let model = poem_cli::memos_llm_factory::ModelLlm::new(
            config,
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests(),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        let retriever = RuntimeRetriever {
            context: context_for_workspace(directory.path()).unwrap(),
            config: None,
            reranker: None,
            task_model: Some(Arc::new(model)),
            advanced_model: None,
        };
        assert_eq!(
            retriever.task_queries("original task").unwrap().unwrap(),
            vec!["rewritten", "evidence"]
        );
        worker.join().unwrap();
    }
}

#[cfg(test)]
mod advanced_http_tests {
    use super::*;
    use crate::memory_api::{AddMemoryRequest, MemoryApi, MemoryIdentity, SearchMemoryRequest};
    use crate::memos_retrieval::SearchOptions;
    use std::io::{Read, Write};
    #[tokio::test]
    async fn advanced_search_calls_model_expands_authorized_candidates_and_returns_ephemeral_text()
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            for (index,content) in [
                "<reason>need evidence</reason><can_answer>false</can_answer><retrieval_phrases>\n- evidence\n</retrieval_phrases>",
                "<answer>\n- synthesized garden advice\n</answer>",
                "<reason>enough</reason><can_answer>true</can_answer>",
            ].into_iter().enumerate() {
                let (mut socket,_)=listener.accept().unwrap();
                socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut bytes=Vec::new(); let mut buffer=[0;4096];
                let request=loop {
                    let n=socket.read(&mut buffer).unwrap(); assert_ne!(n,0); bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end)=bytes.windows(4).position(|w|w==b"\r\n\r\n") {
                        let header=String::from_utf8_lossy(&bytes[..end]);
                        let length=header.lines().find_map(|line| {let (key,value)=line.split_once(':')?; key.eq_ignore_ascii_case("content-length").then(||value.trim().parse::<usize>().unwrap())}).unwrap();
                        if bytes.len()>=end+4+length {break serde_json::from_slice::<Value>(&bytes[end+4..end+4+length]).unwrap();}
                    }
                };
                let system=request["messages"][0]["content"].as_str().unwrap();
                assert!(system.starts_with("You are Poem Code, an interactive CLI tool"));
                assert!(system.contains("Host memory_advanced_search output contract"));
                let prompt=request["messages"][1]["content"].as_str().unwrap();
                assert!(!prompt.contains("forbidden"));
                if index==0 { assert!(prompt.contains("orchid source")); }
                if index==1 { assert!(prompt.contains("evidence source")); }
                if index==2 { assert!(prompt.contains("synthesized garden advice")); }
                let body=serde_json::json!({"choices":[{"message":{"role":"assistant","content":content}}]}).to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let config=poem_config::memos_llm::LlmConfigFactory::parse(&serde_json::json!({"backend":"openai","config":{
            "api_base":format!("http://{address}/v1"),"api_key":"fixture","model_name_or_path":"advanced-model","rate_limit":{"enabled":false}}
        }),&Default::default()).unwrap();
        let model = poem_cli::memos_llm_factory::ModelLlm::new(
            config,
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests(),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        let retriever = RuntimeRetriever {
            context: context_for_workspace(directory.path()).unwrap(),
            config: None,
            reranker: None,
            task_model: Some(Arc::new(model)),
            advanced_model: None,
        };
        let api = MemoryApi::open(directory.path().join("memory.sqlite"))
            .await
            .unwrap()
            .with_retriever(Arc::new(retriever));
        let identity = |cube: &str| -> MemoryIdentity {
            serde_json::from_value(
                serde_json::json!({"workspaceId":"w","cubeId":cube,"userId":"u","sessionId":"s"}),
            )
            .unwrap()
        };
        for (cube, key, value, allowed) in [
            ("a", "1", "orchid source", true),
            ("a", "2", "evidence source", true),
            ("a", "3", "forbidden filtered source", false),
            ("b", "4", "forbidden other cube", true),
        ] {
            api.add(AddMemoryRequest {
                identity: identity(cube),
                key: key.into(),
                value: value.into(),
                scope: Default::default(),
                metadata: Some(serde_json::json!({"allowed":allowed})),
            })
            .await
            .unwrap();
        }
        let output = api
            .search_with_options(
                SearchMemoryRequest {
                    identity: identity("a"),
                    query: "orchid".into(),
                    limit: 2,
                },
                SearchOptions {
                    deep: true,
                    filter: Some(serde_json::json!({"allowed":true})),
                    rerank: false,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(output.memories.len(), 1);
        let generated = &output.memories[0];
        assert_eq!(generated.value, "synthesized garden advice");
        assert_eq!(generated.source, "advanced_search");
        assert_eq!(generated.metadata["ephemeral"], true);
        assert_eq!(
            generated.metadata["source_memory_ids"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let stored = api.list_cube_memories(&identity("a")).await.unwrap();
        assert_eq!(stored.len(), 3);
        assert!(stored.iter().all(|entry|entry.id!=generated.id && entry.value!="synthesized garden advice"));
        worker.join().unwrap();
    }
}

#[cfg(test)]
mod graph_configuration_tests {
    use super::*;
    #[test]
    fn graph_configuration_selects_graph_adapter_and_never_falls_back_to_lexical_scores() {
        // 断言的是英文错误文本；默认语言是 zh-CN，因此固定当前线程的语言，避免测试依赖全局语言。
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut context =
            poem_cli::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.legacy_extra.insert("memoryGraph".into(),serde_json::json!({"backend":"neo4j","config":{
            "uri":"http://127.0.0.1:9","user":"u","password":"p","db_name":"neo4j","auto_create":false,"use_multi_db":false,"user_name":"tenant","embedding_dimension":2}}));
        let mut entry = poem_db::MemoryEntry::new(
            poem_protocol::SessionId::new("s").unwrap(),
            poem_db::MemoryScope::Project,
            "orchid".into(),
            "orchid".into(),
        );
        entry.owner_user_id = Some("alice".into());
        entry.metadata = serde_json::json!({"mem_cube_id":"cube","user_id":"alice"});
        let graph = configured_retriever(&context)
            .unwrap()
            .expect("memoryGraph alone must bind a retriever");
        assert!(
            graph
                .scores("orchid", &[entry.clone()])
                .unwrap_err()
                .contains("requires embeddings")
        );
        context.runtime_config.project.legacy_extra.insert(
            "memoryEmbedding".into(),
            serde_json::json!({
            "model":"embed","dimensions":2,"baseUrl":"http://127.0.0.1:9/v1","apiKey":"fixture"}),
        );
        let graph = configured_retriever(&context)
            .unwrap()
            .expect("graph with embedding binds");
        // Cross-crate production guards intentionally reject fixture loopback;
        // the CLI's own test-only guard exercises successful HTTP separately.
        let error = graph.scores("orchid", &[entry.clone()]).unwrap_err();
        assert!(
            error.contains("127.0.0.1") || error.contains("network") || error.contains("网络"),
            "{error}"
        );
        context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryGraph")
            .unwrap()["config"]["uri"] = serde_json::json!("bolt://127.0.0.1:7687");
        let graph = configured_retriever(&context).unwrap().unwrap();
        let error = graph.scores("orchid", &[entry]).unwrap_err();
        assert!(
            error.contains("HTTP"),
            "graph configuration must reach the native graph factory: {error}"
        );
    }
}

#[cfg(test)]
mod remote_public_tests {
    use super::*;
    use crate::memory_agent_api::{AgentRequest, ChatRequest};
    use crate::memos_retrieval::MemoryRetriever;
    use crate::{
        CreateCubeRequest, MemOsAgentAdapter, MemoryApi, MemoryIdentity, SearchMemoryRequest,
    };
    use serde_json::json;
    use std::{
        io::{Read, Write},
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };
    struct TcpSnapshot {
        endpoint: String,
    }
    impl MemoryRetriever for TcpSnapshot {
        fn has_remote_cube(&self, _: &MemoryIdentity) -> bool {
            true
        }
        fn bind_remote(
            self: Arc<Self>,
            identity: &MemoryIdentity,
        ) -> Result<Option<(Vec<poem_db::MemoryEntry>, Arc<dyn MemoryRetriever>)>, String> {
            if identity.user_id.as_deref() != Some("alice") || identity.cube_id != "one" {
                return Err("remote owner mismatch".into());
            }
            let client = poem_api::memos_neo4j::Neo4jHttp::new(
                &self.endpoint,
                "neo4j",
                "fixture".into(),
                "fixture".into(),
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                std::time::Duration::from_secs(3),
            )?;
            let rows = client.query(
                "snapshot",
                json!({"owner":"alice","cube":"one"}).as_object().unwrap(),
                true,
            )?;
            let entries = rows
                .into_iter()
                .map(|row| {
                    let item = serde_json::from_value::<poem_memory::memos::TextualMemoryItem>(
                        row["item"].clone(),
                    )
                    .map_err(|e| e.to_string())?;
                    remote_entry(identity, poem_memory::memos_cube::MemoryType::Text, &item)
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(Some((entries, self)))
        }
        fn scores(
            &self,
            query: &str,
            entries: &[poem_db::MemoryEntry],
        ) -> Result<Vec<(String, f64)>, String> {
            Ok(crate::memos_retrieval::lexical_scores(query, entries))
        }
    }
    struct Model {
        state: Arc<Mutex<bool>>,
        invalidate: bool,
    }
    struct RawModel;
    impl MemoryModel for RawModel {
        fn generate(&self, messages: &Value, _: &Overrides) -> Result<String, String> {
            let text = messages.to_string();
            if text.contains("query rewriting specialist") {
                return Ok("orchid".into());
            }
            assert!(text.contains("remote orchid secret"));
            Ok(r#"{"status":"needs_raw"}"#.into())
        }
        fn generate_stream(
            &self,
            _: &Value,
            _: &Overrides,
            _: &mut dyn FnMut(&str) -> bool,
        ) -> Result<(), String> {
            unreachable!()
        }
    }
    impl MemoryModel for Model {
        fn generate(&self, messages: &Value, _: &Overrides) -> Result<String, String> {
            assert!(messages.to_string().contains("remote orchid secret"));
            if self.invalidate {
                *self.state.lock().unwrap() = false;
            }
            Ok("orchid answer".into())
        }
        fn generate_stream(
            &self,
            _: &Value,
            _: &Overrides,
            _: &mut dyn FnMut(&str) -> bool,
        ) -> Result<(), String> {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn remote_only_sources_enter_public_search_chat_and_agent_and_revalidate() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(true));
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_state = state.clone();
        let worker_stop = stopped.clone();
        let server = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::SeqCst) {
                let (mut socket, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let request = loop {
                    let size = socket.read(&mut buffer).unwrap();
                    assert_ne!(size, 0);
                    bytes.extend_from_slice(&buffer[..size]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            break serde_json::from_slice::<Value>(
                                &bytes[end + 4..end + 4 + length],
                            )
                            .unwrap();
                        }
                    }
                };
                assert_eq!(request["parameters"], json!({"owner":"alice","cube":"one"}));
                let rows = if *worker_state.lock().unwrap() {
                    json!([[{"id":"00000000-0000-4000-8000-000000000001","memory":"remote orchid secret","metadata":{"memory_type":"LongTermMemory","status":"activated","created_at":"2026-10-16T00:00:00","updated_at":"2026-10-16T00:00:00","user_id":"alice","mem_cube_id":"one","sources":[{"type":"chat","content":"remote raw orchid"}]}}]])
                } else {
                    json!([])
                };
                let body = json!({"data":{"fields":["item"],"values":rows}}).to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let provider: Arc<dyn MemoryRetriever> = Arc::new(TcpSnapshot { endpoint });
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap()
            .with_retriever(provider.clone());
        let identity: MemoryIdentity = serde_json::from_value(
            json!({"workspaceId":"workspace","cubeId":"one","userId":"alice","sessionId":"s"}),
        )
        .unwrap();
        api.create_cube(CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        assert!(api.list_cube_memories(&identity).await.unwrap().is_empty());
        let found = api
            .search(SearchMemoryRequest {
                identity: identity.clone(),
                query: "orchid".into(),
                limit: 5,
            })
            .await
            .unwrap();
        assert_eq!(found.memories.len(), 1);
        assert_eq!(found.memories[0].value, "remote orchid secret");
        let adapter = MemOsAgentAdapter::new(api.sqlite_store()).with_retriever(provider.clone());
        let agent: AgentRequest =
            serde_json::from_value(json!({"identity":identity,"query":"orchid"})).unwrap();
        assert_eq!(adapter.agent(agent).await.unwrap().context.len(), 1);
        let adapter = MemOsAgentAdapter::new(api.sqlite_store())
            .with_retriever(provider.clone())
            .with_model(Arc::new(RawModel));
        let request: AgentRequest =
            serde_json::from_value(json!({"identity":identity,"query":"orchid"})).unwrap();
        assert!(
            adapter.deepsearch(request, false).await.unwrap().context[0]
                .value
                .contains("remote raw orchid")
        );
        for invalidate in [false, true] {
            *state.lock().unwrap() = true;
            let adapter = MemOsAgentAdapter::new(api.sqlite_store())
                .with_retriever(provider.clone())
                .with_model(Arc::new(Model {
                    state: state.clone(),
                    invalidate,
                }));
            let request: ChatRequest = serde_json::from_value(
                json!({"identity":identity,"query":"orchid","addMessageOnAnswer":false}),
            )
            .unwrap();
            let result = adapter.chat(request).await;
            if invalidate {
                assert!(result.unwrap_err().to_string().contains("source changed"));
            } else {
                assert_eq!(result.unwrap().text, "orchid answer");
            }
        }
        assert!(api.list_cube_memories(&identity).await.unwrap().is_empty());
        api.sqlite_store()
            .delete_memos_cube(&identity.access(), &identity.cube_id)
            .await
            .unwrap();
        assert!(
            api.search(SearchMemoryRequest {
                identity,
                query: "orchid".into(),
                limit: 5
            })
            .await
            .is_err()
        );
        stopped.store(true, Ordering::SeqCst);
        server.join().unwrap();
    }
}

#[cfg(test)]
mod remote_embedding_tests {
    use super::*;
    use crate::memos_retrieval::MemoryRetriever;
    use poem_memory::memos_cube::MemoryType;
    use serde_json::json;
    use std::io::{Read, Write};
    #[test]
    fn remote_snapshot_ranking_uses_each_slots_configured_embedding_without_global_embedding() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            for expected in ["text-model", "text-model", "pref-model", "pref-model"] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let body = loop {
                    let n = socket.read(&mut buffer).unwrap();
                    assert_ne!(n, 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            break serde_json::from_slice::<Value>(
                                &bytes[end + 4..end + 4 + length],
                            )
                            .unwrap();
                        }
                    }
                };
                assert_eq!(body["model"], expected);
                let value = if body["input"][0] == "query" || expected == "text-model" {
                    json!([1., 0.])
                } else {
                    json!([0., 1.])
                };
                let output = json!({"data":[{"index":0,"embedding":value}]}).to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    output.len(),
                    output
                )
                .unwrap();
            }
        });
        let identity: crate::MemoryIdentity =
            serde_json::from_value(json!({"workspaceId":"w","cubeId":"cube","userId":"alice"}))
                .unwrap();
        let mut originals = std::collections::HashMap::new();
        let mut entries = Vec::new();
        let mut embedders = std::collections::BTreeMap::new();
        for (slot, model, text) in [
            (MemoryType::Text, "text-model", "orchid"),
            (MemoryType::Preference, "pref-model", "prefer orchid"),
        ] {
            let item = poem_memory::memos::TextualMemoryItem::new(text);
            let entry = remote_entry(&identity, slot, &item).unwrap();
            originals.insert(entry.id.clone(), (entry.clone(), slot, item));
            entries.push(entry);
            let client = poem_api::memos_embedder::EmbeddingClient::new(
                &endpoint,
                "fixture".into(),
                model.into(),
                Some(2),
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
            )
            .unwrap();
            embedders.insert(
                slot,
                poem_cli::memos_embedding_runtime::ConfiguredEmbedding::Direct(client),
            );
        }
        let ranker = RemoteSnapshotRetriever {
            inner: Arc::new(RuntimeRetriever {
                context: poem_cli::CliContext::from_runtime_config(
                    poem_config::ResolvedConfig::default(),
                ),
                config: None,
                reranker: None,
                task_model: None,
                advanced_model: None,
            }),
            originals,
            embedders,
            cube_model: None,
        };
        let scores = ranker.scores("query", &entries).unwrap();
        assert_eq!(
            scores,
            vec![(entries[0].id.clone(), 1.), (entries[1].id.clone(), 0.)]
        );
        worker.join().unwrap();
    }
}
