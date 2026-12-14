//! Bind GeneralMemCube tree slots to the native graph lifecycle and search runtime.
use crate::CliContext;
use poem_config::memos_cube_config::{GeneralMemCubeConfig, MemoryConfigFactory};
use poem_i18n::{t, t_with_params};
use poem_memory::memos::TextualMemoryItem;
use poem_memory::memos_cube::{GeneralMemCube, MemoryFactory, TextualMemory, TextualMemoryBackend};
use serde_json::{Value, json};
use std::sync::Arc;

pub fn init_from_dir(
    context: &CliContext,
    directory: &std::path::Path,
    filename: &str,
    memory_types: Option<&[poem_memory::memos_cube::MemoryType]>,
    default: Option<&GeneralMemCubeConfig>,
) -> Result<GeneralMemCube, String> {
    let session =
        crate::memory::current_memory_session_id(context).map_err(|error| error.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    let principal = access
        .user_id
        .as_deref()
        .ok_or(t("cli.memosCubeRuntime.runtimePrincipalMissing"))?;
    let directory = if directory.is_absolute() {
        directory.to_path_buf()
    } else {
        context.workspace_root.join(directory)
    };
    let guard = poem_permission::PathGuard::new([context.workspace_root.clone()])
        .map_err(|error| error.to_string())?;
    let directory = guard
        .guard_resolve(&directory)
        .map_err(|error| error.to_string())?
        .normalized;
    GeneralMemCube::init_from_config_file_as_user_with_runtime(
        &directory,
        filename,
        memory_types,
        default,
        &std::env::vars().collect(),
        Some(principal),
        |config| from_config(context, config),
    )
}

pub fn from_config(
    context: &CliContext,
    config: GeneralMemCubeConfig,
) -> Result<GeneralMemCube, String> {
    let session = crate::memory::current_memory_session_id(context).map_err(|e| e.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    let principal = access
        .user_id
        .clone()
        .ok_or(t("cli.memosCubeRuntime.runtimePrincipalMissing"))?;
    crate::memory::validate_graph_scope_access(
        context,
        &config.settings.user_id,
        &config.settings.cube_id,
        false,
    )?;
    if principal != config.settings.user_id {
        // Local snapshots are sealed below; all remote runtimes recheck the
        // registry themselves at execution time.
        for component in [&config.text_mem, &config.pref_mem] {
            if !matches!(
                component.backend.as_str(),
                "uninitialized"
                    | "naive_text"
                    | "general_text"
                    | "tree_text"
                    | "simple_tree_text"
                    | "pref_text"
                    | "simple_pref_text"
            ) {
                return Err(t("cli.memosCubeRuntime.sharedNeedsSlots"));
            }
            if component
                .tree
                .as_ref()
                .is_some_and(|tree| match &tree.graph_db {
                    poem_config::memos_graph_config::GraphDBConfigFactory::Neo4j(graph)
                    | poem_config::memos_graph_config::GraphDBConfigFactory::Neo4jCommunity(
                        graph,
                        _,
                    ) => graph.auto_create,
                    poem_config::memos_graph_config::GraphDBConfigFactory::PolarDB(graph) => {
                        graph.auto_create
                    }
                    _ => false,
                })
            {
                return Err(t("cli.memosCubeRuntime.sharedNoGraphInit"));
            }
        }
    }
    let owner = config.settings.user_id.clone();
    let cube_id = config.settings.cube_id.clone();
    let mut cube = GeneralMemCube::from_config_with_factories(
        config,
        |component| {
            if component.backend == "mem_feedback" {
                return Ok(Some(
                    crate::memos_feedback_graph_runtime::textual_from_config(
                        context, component, &owner, &cube_id,
                    )?,
                ));
            }
            if matches!(component.backend.as_str(), "tree_text" | "simple_tree_text") {
                if component.tree.as_ref().is_some_and(|tree| {
                    matches!(
                        &tree.graph_db,
                        poem_config::memos_graph_config::GraphDBConfigFactory::PolarDB(_)
                    )
                }) {
                    return Ok(Some(TextualMemory::Bound(Arc::new(
                        crate::memos_polardb_cube::PolarDbCubeBackend::new(
                            context, component, &owner, &cube_id,
                        )?,
                    ))));
                }
                if component.tree.as_ref().is_some_and(|tree| {
                    matches!(
                        &tree.graph_db,
                        poem_config::memos_graph_config::GraphDBConfigFactory::Postgres(_)
                    )
                }) {
                    return Ok(Some(TextualMemory::Bound(Arc::new(
                        crate::memos_postgres_runtime::PostgresCubeBackend::new(
                            context, component, &owner, &cube_id,
                        )?,
                    ))));
                }
                Ok(Some(TextualMemory::Bound(Arc::new(TreeBackend::new(
                    context, component, &owner, &cube_id,
                )?))))
            } else if component.backend == "general_text" {
                Ok(Some(TextualMemory::Bound(Arc::new(
                    crate::memos_general_cube_runtime::GeneralBackend::new(
                        context, component, &owner, &cube_id,
                    )?,
                ))))
            } else if component.backend == "simple_pref_text" {
                Ok(Some(TextualMemory::Bound(Arc::new(
                    crate::memos_preference_cube_runtime::simple_from_config(
                        context, component, &owner, &cube_id,
                    )?,
                ))))
            } else if component.backend == "pref_text" {
                Ok(Some(TextualMemory::Bound(Arc::new(
                    crate::memos_preference_cube_runtime::PreferenceBackend::new(
                        context, component, &owner, &cube_id,
                    )?,
                ))))
            } else {
                MemoryFactory::textual_from_config(component)
            }
        },
        |component| activation_from_config(context, component),
    )?;
    hydrate_activation(context, &mut cube)?;
    let execution = context.clone();
    let shared = principal != owner;
    let actual_principal = principal.clone();
    let mut cube = cube.with_access_validator(Arc::new(move |user, write| {
        if user != principal {
            return Err(t("cli.memosCubeRuntime.callerMismatch"));
        }
        crate::memory::validate_graph_scope_access(&execution, &owner, &cube_id, write)
    }));
    let root = context.workspace_root.clone();
    cube = cube.with_snapshot_read_validator(Arc::new(move |directory| {
        let directory = if directory.is_absolute() {
            directory.to_path_buf()
        } else {
            root.join(directory)
        };
        let guard =
            poem_permission::PathGuard::new([root.clone()]).map_err(|error| error.to_string())?;
        Ok(guard
            .guard_resolve(&directory)
            .map_err(|error| error.to_string())?
            .normalized)
    }));
    if shared {
        cube.protect_local_reads(&actual_principal)?;
    }
    Ok(cube)
}

/// Load the durable Activation collection before sealing the runtime view.
pub(crate) fn hydrate_activation(
    context: &CliContext,
    cube: &mut GeneralMemCube,
) -> Result<(), String> {
    if cube.config().act_mem.backend == "uninitialized" {
        return Ok(());
    }
    let session =
        crate::memory::current_memory_session_id(context).map_err(|error| error.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    let principal = access
        .user_id
        .clone()
        .ok_or(t("cli.memosCubeRuntime.activationPrincipalMissing"))?;
    let owner = cube.config().settings.user_id.clone();
    let cube_id = cube.config().settings.cube_id.clone();
    // Hydrate the same durable snapshot used by scheduler updates and chat.
    // Do this before sealing the authorized view, without publishing a write.
    if cube.config().act_mem.backend != "uninitialized" {
        let path = crate::memory::persistent_memory_database_path(context);
        if path.is_file() {
            let access = access.clone();
            let user = principal.clone();
            let id = cube_id.clone();
            let snapshot = crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                    if !store.memos_cube_is_registered(&access, &id).await? {
                        return Ok(None);
                    }
                    store.activation_cache(&access, &user, &id).await
                },
                context.timeout,
            )
            .map_err(|error| error.to_string())?;
            if let Some((version, payload)) = snapshot {
                use poem_memory::memos_cube::ActivationItem;
                if let Some(items) = payload.get("cube_items") {
                    let items: Vec<ActivationItem> =
                        serde_json::from_value(items.clone()).map_err(|error| error.to_string())?;
                    // Python KVCacheMemory.load replaces the complete in-memory
                    // dictionary. Clear stale items before applying the durable
                    // snapshot so deleted entries cannot survive a reload.
                    cube.activation_delete_all(&owner)?;
                    cube.activation_add(&owner, items)?;
                } else {
                    let item = match cube.config().act_mem.backend.as_str() {
                        "kv_cache" if payload["cache"]["backend"] == "kv_cache" => {
                            let memory = serde_json::from_value(payload["cache"]["memory"].clone())
                                .map_err(|error| error.to_string())?;
                            let records = serde_json::from_value(serde_json::json!({
                                "text_memories":payload["text_memories"],
                                "composed_text_memory":payload["composed_text_memory"],
                                "timestamp":payload["timestamp"]
                            }))
                            .map_err(|error| error.to_string())?;
                            Some(ActivationItem::Native(
                                poem_memory::memos_hf_cache_memory::Item {
                                    id: format!("activation-{version}"),
                                    memory,
                                    metadata: Default::default(),
                                    records,
                                },
                            ))
                        }
                        "vllm_kv_cache"
                            if payload["cache"]["memory"].is_string()
                                && payload["cache"]["backend"] != "local_activation" =>
                        {
                            Some(ActivationItem::Vllm(
                                serde_json::from_value(payload["cache"].clone())
                                    .map_err(|error| error.to_string())?,
                            ))
                        }
                        _ => None,
                    };
                    if let Some(item) = item {
                        cube.activation_add(&owner, vec![item])?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn activation_from_config(
    context: &CliContext,
    component: &MemoryConfigFactory,
) -> Result<Option<poem_memory::memos_cube::ActivationMemory>, String> {
    use poem_memory::memos_cube::ActivationMemory;
    match component.backend.as_str() {
        "uninitialized" => Ok(None),
        "vllm_kv_cache" => Ok(Some(ActivationMemory::Vllm(Default::default()))),
        "kv_cache" => {
            let config = component
                .extractor_llm
                .as_ref()
                .ok_or(t("cli.memosCubeRuntime.kvExtractorMissing"))?;
            if !matches!(
                &config.provider,
                poem_config::memos_llm::ProviderConfig::HuggingFace(_)
            ) {
                return Err(t("cli.memosCubeRuntime.kvNeedsHf"));
            }
            let path = std::path::Path::new(&config.common.model_name_or_path);
            let directory = if path.is_absolute() {
                path.to_path_buf()
            } else {
                context.workspace_root.join(path)
            };
            let identity = crate::memos_hf_runtime::HfLlm::identity_for_directory(&directory)?;
            Ok(Some(ActivationMemory::Native(
                poem_memory::memos_hf_cache_memory::CacheMemory::new(identity)?,
            )))
        }
        backend => Err(t_with_params(
            "cli.memosCubeRuntime.unsupportedActivation",
            &[("backend", backend)],
        )),
    }
}
/// Reader configuration belongs to the caller/MOS rather than the upstream Cube
/// schema. Keep its extraction settings separate from the Cube's vector runtime.
pub fn from_config_with_reader(
    context: &CliContext,
    config: GeneralMemCubeConfig,
    reader: &poem_config::memos_reader_config::MemReaderConfigFactory,
) -> Result<GeneralMemCube, String> {
    if !matches!(
        config.text_mem.backend.as_str(),
        "tree_text" | "simple_tree_text"
    ) && !matches!(
        config.pref_mem.backend.as_str(),
        "tree_text" | "simple_tree_text"
    ) {
        return Err(t("cli.memosCubeRuntime.customReaderNeedsTree"));
    }
    let mut execution = context.clone();
    execution
        .runtime_config
        .project
        .legacy_extra
        .insert("memoryCubeExtractionReader".into(), reader.to_value());
    from_config(&execution, config)
}
struct TreeBackend {
    context: CliContext,
    reorganize: bool,
    working_limit: usize,
    mode: String,
    owner: String,
    cube_id: String,
    embedding_dimension: usize,
}
impl TreeBackend {
    fn scope(&self) -> serde_json::Map<String, Value> {
        json!({"user_id":self.owner,"mem_cube_id":self.cube_id})
            .as_object()
            .unwrap()
            .clone()
    }
    fn graph(&self, write: bool) -> Result<poem_api::memos_neo4j::TenantGraph, String> {
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.owner,
            &self.cube_id,
            write,
        )?;
        let value = self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryGraph")
            .ok_or(t("cli.memosCubeRuntime.graphConfigMissing"))?;
        let config = poem_config::memos_graph_config::GraphDBConfigFactory::parse(
            value,
            &self.context.workspace_root,
        )?;
        let config = config
            .neo4j_config()
            .ok_or(t("cli.memosCubeRuntime.treeNeedsNeo4j"))?;
        let poem_config::memos_graph_config::GraphUri::Single(endpoint) = &config.uri else {
            return Err(t("cli.memosCubeRuntime.oneEndpoint"));
        };
        let client = poem_api::memos_neo4j::Neo4jHttp::new(
            &endpoint,
            &config.db_name,
            config.user.clone(),
            config.password.clone(),
            crate::runtime::model_api_network_guard(&self.context),
            self.context.timeout,
        )?;
        poem_api::memos_neo4j::TenantGraph::new(
            client,
            config
                .user_name
                .clone()
                .ok_or(t("cli.memosCubeRuntime.treeTenantMissing"))?,
        )
    }
    fn new(
        context: &CliContext,
        component: &MemoryConfigFactory,
        owner: &str,
        cube_id: &str,
    ) -> Result<Self, String> {
        let tree = component
            .tree
            .as_ref()
            .ok_or(t("cli.memosCubeRuntime.treeConfigMissing"))?;
        let graph = tree
            .graph_db
            .neo4j_config()
            .ok_or(t("cli.memosCubeRuntime.treeRuntimeNeedsNeo4j"))?;
        if graph.use_multi_db
            || graph.auto_create
            || graph.user_name.as_deref().is_none_or(str::is_empty)
        {
            return Err(t("cli.memosCubeRuntime.treeNeedsTenant"));
        }
        let mut context = context.clone();
        let extra = &mut context.runtime_config.project.legacy_extra;
        extra.insert("memoryGraph".into(), tree.graph_db.to_value());
        extra.insert(
            "memoryCubeScope".into(),
            json!({"user_id":owner,"mem_cube_id":cube_id}),
        );
        extra.insert("memoryRecallLlm".into(), tree.dispatcher_llm.to_value());
        if let Some(model) = &component.extractor_llm {
            extra.insert("memoryStructureLlm".into(), model.to_value());
        }
        extra.remove("memoryReranker");
        if let Some(reranker) = &tree.reranker {
            extra.insert("memoryReranker".into(), reranker.to_value());
        }
        extra.remove("memoryInternet");
        if let Some(internet) = &tree.internet_retriever {
            extra.insert("memoryInternet".into(), internet.to_value());
        }
        // Never silently inherit another cube's embedding space.
        extra.remove("memoryEmbedding");
        let embedding = component
            .embedder
            .as_ref()
            .ok_or(t("cli.memosCubeRuntime.treeEmbedderMissing"))?;
        let llm = component
            .extractor_llm
            .as_ref()
            .ok_or(t("cli.memosCubeRuntime.treeExtractorMissing"))?;
        let reader_config = json!({"backend":"simple_struct","config":{
            "llm":llm.to_value(),"embedder":embedding.to_value(),
            "chunker":{"backend":"markdown","config":{}}}});
        extra.insert("memoryCubeReader".into(), reader_config.clone());
        if let Some(custom) = extra.get("memoryCubeExtractionReader") {
            let custom = poem_config::memos_reader_config::MemReaderConfigFactory::parse(
                custom,
                &std::env::vars().collect(),
            )?;
            if custom.embedder.to_value() != embedding.to_value() {
                return Err(t("cli.memosCubeRuntime.readerEmbedderDiffer"));
            }
            let mut extraction_context = context.clone();
            extraction_context
                .runtime_config
                .project
                .legacy_extra
                .insert("memoryReader".into(), custom.to_value());
            crate::memos_reader_factory::bind(&extraction_context)?;
        }
        let mut reader_context = context.clone();
        reader_context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), reader_config);
        let binding = crate::memos_reader_factory::bind(&reader_context)?;
        // Retain primary configuration for shape checks, while all execution
        // goes through the complete native binding (backup, headers, token limit).
        let primary = binding
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryEmbedding")
            .cloned()
            .ok_or(t("cli.memosCubeRuntime.primaryEmbeddingMissing"))?;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryEmbedding".into(), primary);
        let working_limit = tree
            .settings
            .memory_size
            .as_ref()
            .and_then(|sizes| sizes.get("WorkingMemory"))
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(20);
        Ok(Self {
            context,
            reorganize: tree.settings.reorganize.unwrap_or(false),
            working_limit,
            mode: tree.settings.mode.clone().unwrap_or_else(|| "sync".into()),
            owner: owner.into(),
            cube_id: cube_id.into(),
            embedding_dimension: usize::try_from(graph.embedding_dimension)
                .ok()
                .filter(|dimension| (1..=65536).contains(dimension))
                .ok_or(t("cli.memosCubeRuntime.invalidDimension"))?,
        })
    }
    fn tree(&self, input: Value) -> Result<Value, String> {
        let output = crate::memos_tree_runtime::execute(&self.context, &input.to_string())
            .map_err(|e| e.to_string())?;
        serde_json::from_str(&output).map_err(|e| e.to_string())
    }
}
impl TextualMemoryBackend for TreeBackend {
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        self.graph(false)?
            .get_nodes_scoped(&[id.into()], true, &self.scope())?
            .into_iter()
            .next()
            .map(|item| serde_json::from_value(item).map_err(|error| error.to_string()))
            .transpose()
    }
    fn delete(&self, ids: &[String]) -> Result<(), String> {
        if !self.context.allow_write {
            return Err(t("cli.memosCubeRuntime.treeWritesDisabled"));
        }
        self.graph(true)?.delete_nodes_scoped(ids, &self.scope())?;
        Ok(())
    }
    fn get_memory(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &serde_json::Map<String, Value>,
        max_workers: usize,
    ) -> Result<poem_memory::memos_cube::CubeExtraction, String> {
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.owner,
            &self.cube_id,
            true,
        )?;
        if !matches!(msg_type, "conversation" | "chat") {
            return Err(t("cli.memosCubeRuntime.treeNeedsChat"));
        }
        if !(1..=32).contains(&max_workers) {
            return Err(t("cli.memosCubeRuntime.workersRange"));
        }
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let mut information = info.clone();
        let mode = match information.remove("extraction_mode") {
            None => crate::memos_reader_factory::ChatReadMode::Fine,
            Some(Value::String(mode)) if mode == "fine" => {
                crate::memos_reader_factory::ChatReadMode::Fine
            }
            Some(Value::String(mode)) if mode == "fast" => {
                crate::memos_reader_factory::ChatReadMode::Fast
            }
            _ => return Err(t("cli.memosCubeRuntime.extractionMode")),
        };
        let integer =
            |key: &str, value: Option<Value>, positive: bool| -> Result<Option<i64>, String> {
                value
                    .map(|value| {
                        value
                            .as_i64()
                            .filter(|n| if positive { *n > 0 } else { *n >= 0 })
                            .ok_or_else(|| {
                                t_with_params(
                                    "cli.memosCubeRuntime.invalidTreeExtraction",
                                    &[("key", key)],
                                )
                            })
                    })
                    .transpose()
            };
        let max_tokens = integer("max_tokens", information.remove("max_tokens"), true)?;
        let overlap = integer("overlap", information.remove("overlap"), false)?;
        information.insert("user_id".into(), json!(self.owner));
        information.insert("session_id".into(), json!(session.as_str()));
        information.insert("mem_cube_id".into(), json!(self.cube_id));
        let mut execution = self.context.clone();
        let reader = execution
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubeExtractionReader")
            .or_else(|| {
                execution
                    .runtime_config
                    .project
                    .legacy_extra
                    .get("memoryCubeReader")
            })
            .cloned()
            .ok_or(t("cli.memosCubeRuntime.readerBindingMissing"))?;
        execution
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), reader);
        let binding = crate::memos_reader_factory::bind(&execution)?;
        let embedder = crate::memos_reader_factory::embedding_client(&binding)?;
        let embed = |text: &str| {
            let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
            let mut batch = embedder.embed(&[text.into()]).map_err(fail)?;
            if batch.vectors.len() != 1 || batch.vectors[0].len() != self.embedding_dimension {
                return Err(fail(t("cli.memosCubeRuntime.vectorMismatch")));
            }
            let identity = json!({"model":batch.model,"endpoint":batch.endpoint,"used_backup":batch.used_backup});
            Ok((batch.vectors.remove(0), Some(identity)))
        };
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..max_workers.min(conversations.len()) {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(conversation) = conversations.get(index) else {
                            break;
                        };
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            crate::memos_reader_factory::read_chat_scene_with_embedding(
                                &binding,
                                &session,
                                &json!([conversation]),
                                &json!(information),
                                None,
                                mode,
                                max_tokens,
                                overlap,
                                &embed,
                            )
                        }))
                        .unwrap_or_else(|_| Err(t("cli.memosCubeRuntime.workerPanicked")));
                        results
                            .lock()
                            .expect("tree extraction result lock")
                            .push((index, result));
                    }
                });
            }
        });
        let mut results = results
            .into_inner()
            .map_err(|_| t("cli.memosCubeRuntime.resultsUnavailable"))?;
        results.sort_by_key(|(index, _)| *index);
        let mut report = poem_memory::memos_cube::CubeExtraction::default();
        for (index, result) in results {
            match result {
                Ok(groups) => {
                    for mut item in groups.into_iter().flatten() {
                        item.metadata["user_id"] = json!(self.owner);
                        item.metadata["mem_cube_id"] = json!(self.cube_id);
                        item.metadata["session_id"] = json!(session.as_str());
                        item.to_dict_checked()?;
                        report.memories.push(item);
                    }
                }
                Err(error) => report
                    .failures
                    .push(json!({"conversation_index":index,"error":error})),
            }
        }
        Ok(report)
    }
    fn initialize(&self) -> Result<(), String> {
        self.tree(json!({"operation":"create_index"}))?;
        Ok(())
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.add_with_ids(items).map(|_| ())
    }
    fn add_with_ids(&self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        let output = self.tree(json!({"operation":"add","items":items,"mode":self.mode,
            "working_limit":self.working_limit,"reorganize":self.reorganize}))?;
        if !output["cleanup_error"].is_null()
            || output["organization"]
                .as_array()
                .is_some_and(|entries| entries.iter().any(|entry| !entry["error"].is_null()))
        {
            return Err(t_with_params(
                "cli.memosCubeRuntime.addPartiallyCompleted",
                &[("output", &output.to_string())],
            ));
        }
        serde_json::from_value(output["ids"].clone()).map_err(|e| e.to_string())
    }
    fn update(&self, id: &str, item: TextualMemoryItem) -> Result<(), String> {
        if !self.context.allow_write {
            return Err(t("cli.memosCubeRuntime.treeWritesDisabled"));
        }
        if item.id != id {
            return Err(t("cli.memosCubeRuntime.updateIdMismatch"));
        }
        let mut fields = item
            .metadata
            .as_object()
            .ok_or(t("cli.memosCubeRuntime.metadataObject"))?
            .clone();
        fields.insert("memory".into(), json!(item.memory));
        if !self
            .graph(true)?
            .update_node_scoped(id, &fields, &self.scope())?
        {
            return Err(t("cli.memosCubeRuntime.treeMemoryNotFound"));
        }
        Ok(())
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        let snapshot = self.export_snapshot()?;
        serde_json::from_value(snapshot["nodes"].clone()).map_err(|e| e.to_string())
    }
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
        self.search_mode(query, top_k, "fast")
    }
    fn search_mode(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.search_context(query, top_k, mode, &Default::default())
    }
    fn search_context(
        &self,
        query: &str,
        top_k: usize,
        mode: &str,
        search: &poem_memory::memos_cube::SearchContext,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        search.validate()?;
        if !matches!(mode, "fast" | "fine") {
            return Err(t("cli.memosCubeRuntime.invalidSearchMode"));
        }
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.owner,
            &self.cube_id,
            false,
        )?;
        let output = crate::memory::render_memory_search(
            &self.context,
            &json!({"query":query,"top_k":top_k,"mode":mode,"manual_close_internet":search.manual_close_internet.unwrap_or(true),
                "context":search.context,"conversation":search.parser_conversation()?.iter().map(|(role,content)|json!({"role":role,"content":content})).collect::<Vec<_>>(),
                "info":search.info,"search_filter":search.search_filter,"search_priority":search.search_priority,
                "memory_type":search.memory_type.as_deref().unwrap_or("All"),"rerank":search.rerank.unwrap_or(true),
                "dedup":if search.dedup==Some(false) {Some("no")} else {None},
                "search_tool_memory":search.search_tool_memory,"tool_mem_top_k":search.tool_mem_top_k.unwrap_or(6),
                "include_skill_memory":search.include_skill_memory,"skill_mem_top_k":search.skill_mem_top_k.unwrap_or(3),
                "include_preference_memory":search.include_preference_memory,"pref_mem_top_k":search.pref_mem_top_k.unwrap_or(6)}).to_string(),
        )
        .map_err(|e| e.to_string())?;
        let ranked: Vec<(TextualMemoryItem, f64)> =
            serde_json::from_str(&output).map_err(|e| e.to_string())?;
        Ok(ranked.into_iter().map(|(item, _)| item).collect())
    }
    fn export_snapshot(&self) -> Result<Value, String> {
        self.tree(json!({"operation":"export","include_embedding":true,
            "filter":{"user_id":self.owner,"mem_cube_id":self.cube_id}}))
    }
    fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
        self.tree(json!({"operation":"import","data":snapshot}))?;
        Ok(())
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CubeRequest {
    operation: String,
    #[serde(default)]
    config: Option<Value>,
    #[serde(default)]
    reader: Option<Value>,
    #[serde(default)]
    directory: Option<std::path::PathBuf>,
    #[serde(default)]
    config_filename: Option<String>,
    #[serde(default)]
    target_cube_id: Option<String>,
    #[serde(default)]
    memory_types: Option<Vec<String>>,
    #[serde(default)]
    memory_type: Option<String>,
    #[serde(default)]
    items: Vec<TextualMemoryItem>,
    #[serde(default)]
    item: Option<TextualMemoryItem>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    top_k: Option<usize>,
    #[serde(default)]
    conversations: Vec<Vec<Value>>,
    #[serde(default)]
    info: serde_json::Map<String, Value>,
    #[serde(default)]
    msg_type: Option<String>,
    #[serde(default)]
    max_workers: Option<usize>,
}
/// Executable entry for configured remote Cubes. Local in-memory stores retain
/// their SDK lifecycle; this command never discards a successful local mutation.
pub fn execute(context: &CliContext, input: &str) -> Result<String, crate::CliError> {
    let failure = |reason: String| crate::CliError::InvalidInput { reason };
    if input.len() > 8 * 1024 * 1024 {
        return Err(failure(t("cli.memosCubeRuntime.requestTooLarge")));
    }
    let request: CubeRequest = serde_json::from_str(input)
        .map_err(|_| failure(t("cli.memosCubeRuntime.invalidRequest")))?;
    let reader = request
        .reader
        .as_ref()
        .map(|reader| {
            poem_config::memos_reader_config::MemReaderConfigFactory::parse(
                reader,
                &std::env::vars().collect(),
            )
        })
        .transpose()
        .map_err(failure)?;
    let build = |config| match &reader {
        Some(reader) => from_config_with_reader(context, config, reader),
        None => from_config(context, config),
    };
    let slot = poem_memory::memos_cube::MemoryType::parse(
        request.memory_type.as_deref().unwrap_or("text_mem"),
    )
    .map_err(failure)?;
    let write = match request.operation.as_str() {
        "inspect" | "get" | "get_all" | "export" | "search" | "extract" | "get_memory" => false,
        "add" | "update" | "delete" | "dump" | "load" | "ingest" | "initialize" | "clone" => true,
        _ => return Err(failure(t("cli.memosCubeRuntime.unknownOperation"))),
    };
    if write && !context.allow_write {
        return Err(crate::CliError::PermissionDenied);
    }
    if request.top_k.is_some_and(|n| n > 10000) {
        return Err(failure(t("cli.memosCubeRuntime.topKExceeds")));
    }
    if request.operation == "clone"
        && request
            .target_cube_id
            .as_deref()
            .is_none_or(|id| id.trim().is_empty())
    {
        return Err(failure(t("cli.memosCubeRuntime.cloneNeedsTarget")));
    }
    let types = request
        .memory_types
        .as_ref()
        .map(|values| {
            values
                .iter()
                .map(|value| poem_memory::memos_cube::MemoryType::parse(value))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
        .map_err(failure)?;
    let directory = request
        .directory
        .as_ref()
        .map(|directory| {
            let absolute = if directory.is_absolute() {
                directory.clone()
            } else {
                context.workspace_root.join(directory)
            };
            let guard = poem_permission::PathGuard::new([context.workspace_root.clone()])
                .map_err(|e| failure(e.to_string()))?;
            if request.operation == "dump" {
                guard
                    .guard_resolve_for_write(&absolute)
                    .map(|path| path.normalized)
                    .map_err(|e| failure(e.to_string()))
            } else {
                guard
                    .guard_resolve(&absolute)
                    .map(|path| path.normalized)
                    .map_err(|e| failure(e.to_string()))
            }
        })
        .transpose()?;
    // The Python GeneralMemCube API supports local `naive_text` cubes as a
    // complete SDK lifecycle (add/get/search/dump/load).  The command facade
    // used to reject those cubes and only permit remote tree/preference
    // backends, which made a valid upstream configuration unusable from Rust.
    // All supported textual backends are already bound by `from_config`; keep
    // this helper only for the configuration shape checks that are still
    // needed by callers, without imposing a remote-service requirement.
    let require_supported = |config: &GeneralMemCubeConfig| -> Result<(), String> {
        let supported = [
            "uninitialized",
            "naive_text",
            "general_text",
            "tree_text",
            "simple_tree_text",
            "pref_text",
            "simple_pref_text",
        ];
        for backend in [
            config.text_mem.backend.as_str(),
            config.pref_mem.backend.as_str(),
        ] {
            if !supported.contains(&backend) {
                return Err(t_with_params(
                    "cli.memosCubeRuntime.unsupportedTextual",
                    &[("backend", backend)],
                ));
            }
        }
        Ok(())
    };
    let mut cube = if request.operation == "load" {
        if request.config.is_some() {
            return Err(failure(t("cli.memosCubeRuntime.loadAmbiguousConfig")));
        }
        let directory = directory
            .as_deref()
            .ok_or_else(|| failure(t("cli.memosCubeRuntime.loadNeedsDir")))?;
        GeneralMemCube::init_from_config_file_with_runtime(
            directory,
            request.config_filename.as_deref().unwrap_or("config.json"),
            types.as_deref(),
            None,
            &std::env::vars().collect(),
            |config| {
                require_supported(&config)?;
                build(config)
            },
        )
        .map_err(failure)?
    } else {
        let value = request
            .config
            .as_ref()
            .ok_or_else(|| failure(t("cli.memosCubeRuntime.configRequired")))?;
        let config = GeneralMemCubeConfig::parse_with_directory(
            value,
            &std::env::vars().collect(),
            &context.workspace_root,
        )
        .map_err(failure)?;
        if request.operation != "inspect" {
            require_supported(&config).map_err(failure)?;
        }
        build(config).map_err(failure)?
    };
    let session =
        crate::memory::current_memory_session_id(context).map_err(|e| failure(e.to_string()))?;
    let user = crate::memory::memory_access_context(context, &session)
        .user_id
        .ok_or_else(|| failure(t("cli.memosCubeRuntime.runtimePrincipalMissing")))?;
    let cube_id = cube.config().settings.cube_id.clone();
    let output = match request.operation.as_str() {
        "clone" => {
            let target = request.target_cube_id.as_deref().unwrap();
            let cloned = cube
                .clone_as_with_runtime_and_ids(
                    &user,
                    target,
                    poem_memory::memos_cube::CloneMemoryIds::Regenerate,
                    build,
                )
                .map_err(failure)?;
            json!({"cloned":true,"source_cube_id":cube_id,
                "cube_id":cloned.config().settings.cube_id,"config":cloned.config().to_value()})
        }
        "initialize" => {
            cube.initialize(&user, slot).map_err(failure)?;
            json!({"initialized":true,"cube_id":cube_id,
                "memory_type":request.memory_type.as_deref().unwrap_or("text_mem")})
        }
        "inspect" => json!({"user_id":cube.config().settings.user_id,"cube_id":cube_id,
            "text_backend":cube.config().text_mem.backend,"preference_backend":cube.config().pref_mem.backend}),
        "load" => json!({"loaded":true,"user_id":user,"cube_id":cube_id}),
        "dump" => {
            let directory = directory
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosCubeRuntime.dumpNeedsDir")))?;
            cube.dump(directory, types.as_deref()).map_err(failure)?;
            json!({"dumped":true,"directory":directory,"cube_id":cube_id})
        }
        "get_all" => json!(cube.get_all_of(&user, slot).map_err(failure)?),
        "get" => {
            let id = request
                .id
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosCubeRuntime.getNeedsId")))?;
            json!(cube.get_from(&user, slot, id).map_err(failure)?)
        }
        "delete" => {
            if request.ids.is_empty() {
                return Err(failure(t("cli.memosCubeRuntime.deleteNeedsIds")));
            }
            cube.delete_from(&user, slot, &request.ids)
                .map_err(failure)?;
            json!({"deleted":true,"ids":request.ids})
        }
        "export" => cube.export_of(&user, slot).map_err(failure)?,
        "search" => json!(
            cube.search_in(
                &user,
                slot,
                request
                    .query
                    .as_deref()
                    .ok_or_else(|| failure(t("cli.memosCubeRuntime.searchNeedsQuery")))?,
                request.top_k.unwrap_or(10)
            )
            .map_err(failure)?
        ),
        "add" => {
            let ids = cube
                .add_to_with_ids(&user, slot, request.items)
                .map_err(failure)?;
            json!({"added":true,"ids":ids})
        }
        "extract" | "get_memory" | "ingest" => {
            let report = cube
                .get_memory(
                    &user,
                    slot,
                    &request.conversations,
                    request.msg_type.as_deref().unwrap_or("conversation"),
                    &request.info,
                    request.max_workers.unwrap_or(8),
                )
                .map_err(failure)?;
            if request.operation == "ingest" {
                let ids = cube
                    .add_to_with_ids(&user, slot, report.memories.clone())
                    .map_err(failure)?;
                json!({"ids":ids,"memories":report.memories,"failures":report.failures,
                    "complete":report.failures.is_empty()})
            } else {
                serde_json::to_value(report).map_err(|e| failure(e.to_string()))?
            }
        }
        "update" => {
            let id = request
                .id
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosCubeRuntime.updateNeedsId")))?;
            let item = request
                .item
                .ok_or_else(|| failure(t("cli.memosCubeRuntime.updateNeedsItem")))?;
            cube.update_to(&user, slot, id, item).map_err(failure)?;
            json!({"updated":true,"id":id})
        }
        _ => unreachable!(),
    };
    serde_json::to_string_pretty(&output).map_err(|e| failure(e.to_string()))
}

/// Recall through the native graph Searcher, constrained to canonical records.
/// This bridge never turns unregistered remote nodes into authorized local records.
pub fn canonical_graph_scores(
    context: &CliContext,
    query: &str,
    entries: &[poem_db::MemoryEntry],
    has_embedder: bool,
    rerank: bool,
) -> Result<Vec<(String, f64)>, String> {
    if entries.is_empty() {
        return Ok(vec![]);
    }
    let first = &entries[0];
    let owner = first
        .owner_user_id
        .as_deref()
        .or_else(|| first.metadata["user_id"].as_str())
        .ok_or(t("cli.memosCubeRuntime.recallNeedsOwner"))?;
    let cube = first.metadata["mem_cube_id"]
        .as_str()
        .unwrap_or(&first.workspace_id);
    if entries.iter().any(|entry| {
        entry
            .owner_user_id
            .as_deref()
            .or_else(|| entry.metadata["user_id"].as_str())
            != Some(owner)
            || entry.metadata["mem_cube_id"]
                .as_str()
                .unwrap_or(&entry.workspace_id)
                != cube
    }) {
        return Err(t("cli.memosCubeRuntime.graphSpanScopes"));
    }
    if !has_embedder && !rerank {
        return Err(t("cli.memosCubeRuntime.recallNeedsScores"));
    }
    let mut context = context.clone();
    context.runtime_config.project.legacy_extra.insert("memoryCubeScope".into(),serde_json::json!({
            "user_id":owner,"mem_cube_id":cube,"allowed_ids":entries.iter().map(|entry|&entry.id).collect::<Vec<_>>()
        }));
    let input = serde_json::json!({"query":query,"top_k":entries.len().min(1000),"mode":"fast",
            "full_recall":true,"manual_close_internet":true,"rerank":rerank,
            "include_preference_memory":entries.iter().any(|entry|entry.metadata["memory_type"]=="PreferenceMemory")});
    let response = crate::memory::render_memory_search(&context, &input.to_string())
        .map_err(|error| error.to_string())?;
    let output: Vec<(poem_memory::memos::TextualMemoryItem, f64)> =
        serde_json::from_str(&response).map_err(|error| error.to_string())?;
    let canonical = entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect::<std::collections::HashMap<_, _>>();
    Ok(output
        .into_iter()
        .filter_map(|(item, score)| {
            let entry = canonical.get(item.id.as_str())?;
            if entry.value != item.memory {
                return None;
            }
            let score = if rerank {
                score
            } else {
                item.metadata["relativity"].as_f64()?
            };
            score.is_finite().then_some((item.id, score))
        })
        .collect())
}
#[cfg(test)]
mod graph_bridge_tests {
    #[test]
    fn shared_local_snapshot_rechecks_access_even_through_retained_backend() {
        use super::*;
        use poem_memory::memos_cube::MemoryType;
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.config.insert("userId".into(), "alice".into());
        let session = poem_protocol::SessionId::new("local-shared").unwrap();
        let owner = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        let setup_path = path.clone();
        let setup_owner = owner.clone();
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = setup_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_owner).await?;
                store
                    .create_memos_user(
                        &setup_owner,
                        "bob",
                        "Bob",
                        poem_db::memos_users::UserRole::User,
                    )
                    .await?;
                store
                    .create_memos_cube(&setup_owner, "cube", "Shared local", None)
                    .await?;
                store.grant_memos_cube(&setup_owner, "cube", "bob").await
            },
            context.timeout,
        )
        .unwrap();
        let config = GeneralMemCubeConfig::parse(&json!({"user_id":"alice","cube_id":"cube","text_mem":{
            "backend":"naive_text","config":{"extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"unused"}}}
        }}), &Default::default()).unwrap();
        let mut original = GeneralMemCube::from_config(config.clone()).unwrap();
        let mut item = TextualMemoryItem::new("shared orchid memory");
        item.metadata["user_id"] = json!("alice");
        item.metadata["mem_cube_id"] = json!("cube");
        original.add("alice", vec![item.clone()]).unwrap();
        let snapshot = directory.path().join("snapshot");
        original.dump(&snapshot, None).unwrap();
        let memory_file = snapshot.join(config.text_mem.memory_filename.clone().unwrap());
        let before = std::fs::read(&memory_file).unwrap();
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":config.to_value()}));
        let owner_facade =
            crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        let mut owner_view = owner_facade
            .cube_open_local_snapshot("cube", &snapshot, Some(&[]))
            .unwrap();
        assert!(owner_view.get_all("alice").unwrap().is_empty());
        assert!(owner_view.add("alice", vec![item.clone()]).is_err());
        context.config.insert("userId".into(), "bob".into());
        context.allow_write = false;
        assert_eq!(
            init_from_dir(&context, &snapshot, "config.json", None, None)
                .unwrap()
                .get_all("bob")
                .unwrap(),
            vec![item.clone()]
        );
        let facade = crate::memos_service_runtime::MosFacade::new(context.clone(), session);
        let mut shared = facade
            .cube_open_local_snapshot("cube", &snapshot, None)
            .unwrap();
        assert_eq!(shared.get_all("bob").unwrap(), vec![item.clone()]);
        assert_eq!(shared.search("bob", "orchid", 1).unwrap()[0].id, item.id);
        assert_eq!(
            shared.get_from("bob", MemoryType::Text, &item.id).unwrap(),
            Some(item.clone())
        );
        assert_eq!(
            shared.export_of("bob", MemoryType::Text).unwrap()[0]["memory"],
            item.memory
        );
        assert!(shared.get_all("alice").is_err());
        assert!(
            shared
                .add("bob", vec![TextualMemoryItem::new("forbidden")])
                .is_err()
        );
        assert!(shared.load(&snapshot, None).is_err());
        let dump = directory.path().join("forbidden-dump");
        assert!(shared.dump(&dump, None).is_err());
        assert!(!dump.exists());
        let retained = shared.text_mem().unwrap().clone();
        let TextualMemory::Bound(raw) = &retained else {
            panic!("shared local state escaped unguarded");
        };
        assert_eq!(raw.get_all().unwrap(), vec![item.clone()]);
        assert!(raw.add(vec![item.clone()]).is_err());
        assert!(raw.update(&item.id, item.clone()).is_err());
        assert!(raw.delete(&[item.id.clone()]).is_err());
        assert!(raw.import_snapshot(json!([])).is_err());
        // A rejected reload cannot replace the existing authorized view.
        let mut foreign = item.clone();
        foreign.metadata["user_id"] = json!("mallory");
        std::fs::write(&memory_file, serde_json::to_vec(&vec![foreign]).unwrap()).unwrap();
        assert!(shared.load_readonly("bob", &snapshot, None).is_err());
        assert_eq!(shared.get_all("bob").unwrap(), vec![item.clone()]);
        std::fs::write(&memory_file, &before).unwrap();
        let outside = tempfile::tempdir().unwrap();
        original
            .dump(&outside.path().join("snapshot"), None)
            .unwrap();
        assert!(
            init_from_dir(
                &context,
                &outside.path().join("snapshot"),
                "config.json",
                None,
                None
            )
            .is_err()
        );
        assert!(
            shared
                .load_readonly("bob", &outside.path().join("snapshot"), None)
                .is_err()
        );
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.revoke_memos_cube(&owner, "cube", "bob").await
            },
            context.timeout,
        )
        .unwrap();
        assert!(shared.get_all("bob").is_err());
        assert!(shared.load_readonly("bob", &snapshot, None).is_err());
        assert!(retained.get_all().is_err());
        assert!(raw.get(&item.id).is_err());
        assert!(raw.search("orchid", 1).is_err());
        assert!(raw.export_snapshot().is_err());
        assert!(matches!(
            facade.cube_open_local_snapshot("cube", &snapshot, None),
            Err(crate::CliError::PermissionDenied)
        ));
        assert_eq!(std::fs::read(&memory_file).unwrap(), before);
    }
    #[test]
    fn retained_tree_backend_rechecks_shared_access_and_denies_mutation() {
        use super::*;
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.config.insert("userId".into(), "alice".into());
        context.allow_write = true;
        let session = poem_protocol::SessionId::new("cube-shared-read").unwrap();
        let owner = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        let setup_path = path.clone();
        let setup_owner = owner.clone();
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = setup_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_owner).await?;
                store
                    .create_memos_user(
                        &setup_owner,
                        "bob",
                        "Bob",
                        poem_db::memos_users::UserRole::User,
                    )
                    .await?;
                store
                    .create_memos_cube(&setup_owner, "cube", "Shared", None)
                    .await?;
                store.grant_memos_cube(&setup_owner, "cube", "bob").await
            },
            context.timeout,
        )
        .unwrap();
        context.config.insert("userId".into(), "bob".into());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let id = "11111111-1111-4111-8111-111111111111";
        let model = json!({"backend":"ollama","config":{"model_name_or_path":"fixture-model"}});
        let config_value = json!({"user_id":"alice","cube_id":"cube","text_mem":{"backend":"tree_text","config":{
            "extractor_llm":model,"dispatcher_llm":model,
            "embedder":{"backend":"ollama","config":{"model_name_or_path":"fixture-embed","embedding_dims":2}},
            "graph_db":{"backend":"neo4j","config":{"uri":endpoint,"user":"fixture","password":"fixture","db_name":"neo4j","user_name":"shared-tenant","use_multi_db":false,"auto_create":false,"embedding_dimension":2}}
        }}});
        let config =
            GeneralMemCubeConfig::parse(&config_value, &std::collections::BTreeMap::new()).unwrap();
        context.runtime_config.project.sandbox = None;
        let shared_cube = from_config(&context, config).unwrap();
        assert!(
            execute(
                &context,
                &json!({"operation":"inspect","config":config_value}).to_string()
            )
            .is_ok()
        );
        assert!(
            shared_cube
                .initialize("bob", poem_memory::memos_cube::MemoryType::Text)
                .is_err()
        );
        assert!(shared_cube.get_all("alice").is_err());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":config_value}));
        let facade = crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        let slot = poem_memory::memos_cube::MemoryType::Text;
        assert!(facade.cube_registrations().unwrap().is_empty());
        assert!(
            facade
                .cube_register("cube", slot, Some("unregistered-path"))
                .is_err()
        );
        facade.cube_register("cube", slot, None).unwrap();
        facade.cube_register("cube", slot, None).unwrap();
        assert_eq!(facade.cube_registrations().unwrap().len(), 1);
        let reopened =
            crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        assert_eq!(reopened.cube_registrations().unwrap()[0].cube_id, "cube");
        let mut owner_context = context.clone();
        owner_context.config.insert("userId".into(), "alice".into());
        let mut new_config =
            owner_context.runtime_config.project.legacy_extra["memoryCubes"]["cube"].clone();
        new_config["cube_id"] = json!("new-cube");
        owner_context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryCubes")
            .unwrap()["new-cube"] = new_config;
        let owner_facade =
            crate::memos_service_runtime::MosFacade::new(owner_context, session.clone());
        assert!(
            owner_facade
                .cube_register("new-cube", slot, Some("unknown-source"))
                .is_err()
        );
        assert!(owner_facade.cube_registrations().unwrap().is_empty());
        assert_eq!(
            owner_facade
                .cube_register_as("new-cube", Some("new-view"), slot)
                .unwrap(),
            "new-view"
        );
        assert!(owner_facade.cube_registrations().unwrap().is_empty());
        assert_eq!(owner_facade.cube_aliases().unwrap()[0].cube_id, "new-cube");
        assert!(owner_facade.cube_unregister("new-view").unwrap());
        owner_facade.cube_register("new-cube", slot, None).unwrap();
        assert_eq!(
            owner_facade.cube_registrations().unwrap()[0].cube_id,
            "new-cube"
        );
        assert!(owner_facade.cube_unregister("new-cube").unwrap());
        owner_facade.cube_register("cube", slot, None).unwrap();
        assert!(matches!(
            facade.cube_initialize("cube", slot),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            facade.cube_add("cube", slot, vec![]),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            facade.cube_delete("cube", slot, &[]),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            facade.cube_get_memory("cube", slot, &[], "chat", &serde_json::Map::new(), 1),
            Err(crate::CliError::PermissionDenied)
        ));
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                loop {
                    let mut buffer = [0; 4096];
                    let n = socket.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let length = String::from_utf8_lossy(&bytes[..end])
                            .lines()
                            .find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                key.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        if bytes.len() < end + 4 + length {
                            continue;
                        }
                        let request: Value =
                            serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                        assert!(request["parameters"].to_string().contains("alice"));
                        assert!(request["parameters"].to_string().contains("cube"));
                        assert!(request["statement"].as_str().unwrap().contains("user_id"));
                        break;
                    }
                }
                let response = json!({"data":{"fields":["node"],"values":[[{"id":id,"memory":"shared record","user_name":"shared-tenant","user_id":"alice","mem_cube_id":"cube","memory_type":"LongTermMemory","status":"activated"}]]}}).to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).unwrap();
            }
        });
        assert_eq!(
            shared_cube
                .get_from("bob", poem_memory::memos_cube::MemoryType::Text, id)
                .unwrap()
                .unwrap()
                .memory,
            "shared record"
        );
        assert_eq!(
            facade.cube_get("cube", slot, id).unwrap().unwrap().memory,
            "shared record"
        );
        server.join().unwrap();
        assert!(facade.cube_unregister("cube").unwrap());
        assert!(!facade.cube_unregister("cube").unwrap());
        assert!(facade.cube_registrations().unwrap().is_empty());
        assert_eq!(owner_facade.cube_registrations().unwrap().len(), 1);
        assert!(
            facade
                .cube_search_registered(slot, "query", 1)
                .unwrap()
                .is_empty()
        );
        facade.cube_register("cube", slot, None).unwrap();
        let backend = TreeBackend {
            context,
            reorganize: false,
            working_limit: 20,
            mode: "sync".into(),
            owner: "alice".into(),
            cube_id: "cube".into(),
            embedding_dimension: 2,
        };
        // A granted read passes authorization; no remote graph is configured.
        assert_eq!(
            backend.get("id").unwrap_err(),
            "graph configuration missing"
        );
        assert!(
            backend
                .delete(&["id".into()])
                .unwrap_err()
                .contains("current principal")
        );
        let item = TextualMemoryItem::new("replacement");
        assert!(
            backend
                .update(&item.id.clone(), item)
                .unwrap_err()
                .contains("current principal")
        );
        assert!(
            backend
                .get_memory(&[], "chat", &serde_json::Map::new(), 1)
                .err()
                .unwrap()
                .contains("current principal")
        );
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.revoke_memos_cube(&owner, "cube", "bob").await
            },
            backend.context.timeout,
        )
        .unwrap();
        // The same retained instance must observe revocation before graph/model work.
        assert!(backend.get("id").unwrap_err().contains("current principal"));
        assert!(
            backend
                .search("query", 1)
                .unwrap_err()
                .contains("current principal")
        );
        assert!(
            shared_cube
                .get_all("bob")
                .unwrap_err()
                .contains("current principal")
        );
        assert!(
            shared_cube
                .export_of("bob", poem_memory::memos_cube::MemoryType::Text)
                .unwrap_err()
                .contains("current principal")
        );
        assert!(matches!(
            facade.cube_get("cube", slot, id),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            facade.cube_get_all("cube", slot),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            facade.cube_search("cube", slot, "query", 1),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            facade.cube_export("cube", slot),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(facade.cube_registrations().unwrap().is_empty());
        assert!(facade.cube_register("cube", slot, None).is_err());
        // Unload remains possible after revocation without deleting owner state.
        assert!(facade.cube_unregister("cube").unwrap());
        assert_eq!(owner_facade.cube_registrations().unwrap().len(), 1);
    }
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    #[test]
    fn configured_graph_executes_http_recall_with_canonical_ids_scope_and_stale_text_check() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let stale = Arc::new(AtomicBool::new(false));
        let vectors = Arc::new(AtomicUsize::new(0));
        let (done, changed, count) = (stopped.clone(), stale.clone(), vectors.clone());
        let id = "00000000-0000-4000-8000-000000000001";
        let foreign = "00000000-0000-4000-8000-000000000002";
        let worker = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !done.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                let (mut socket, _) = match listener.accept() {
                    Ok(socket) => socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                // Windows may inherit the listener's nonblocking mode.
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let request = loop {
                    let n = socket.read(&mut buffer).unwrap();
                    assert_ne!(n, 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                key.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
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
                let body=if request.get("input").is_some() {serde_json::json!({"data":[{"index":0,"embedding":[1.0,0.0]}]})}
                else {
                    let statement=request["statement"].as_str().unwrap();let parameters=&request["parameters"];
                    assert_eq!(parameters["tenant"],"shared-tenant");
                    if statement.contains("vector.similarity.cosine") {
                        count.fetch_add(1,Ordering::Relaxed);
                        let values=parameters.to_string();assert!(values.contains(id));assert!(values.contains("alice"));assert!(values.contains("cube"));
                        let rows=if parameters["memory_type"]=="LongTermMemory" {serde_json::json!([[id,0.93],[foreign,0.99]])}else{serde_json::json!([])};
                        serde_json::json!({"data":{"fields":["id","score"],"values":rows}})
                    }else if statement.contains("properties(n)") {
                        let values=parameters.get("ids").and_then(Value::as_array).map(|ids|ids.iter().map(|wanted|{
                            let memory=if changed.load(Ordering::Relaxed){"stale remote text"}else{"canonical orchid"};
                            serde_json::json!([{"id":wanted,"memory":memory,"memory_type":"LongTermMemory","user_name":"shared-tenant","user_id":"alice","mem_cube_id":"cube","status":"activated"}])
                        }).collect::<Vec<_>>()).unwrap_or_default();
                        serde_json::json!({"data":{"fields":["node"],"values":values}})
                    }else {serde_json::json!({"data":{"fields":["id"],"values":[]}})}
                }.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.legacy_extra.insert("memoryGraph".into(),serde_json::json!({"backend":"neo4j","config":{"uri":format!("http://{address}"),"user":"user","password":"pass","db_name":"neo4j","use_multi_db":false,"auto_create":false,"user_name":"shared-tenant","embedding_dimension":2}}));
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.base_url = Some(format!("http://{address}/v1"));
        context.runtime_config.project.api.api_key = Some("fixture".into());
        let embedding = serde_json::json!({"model":"embed","dimensions":2,"baseUrl":format!("http://{address}/v1"),"apiKey":"fixture"});
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryEmbedding".into(), embedding.clone());
        let mut entry = poem_db::MemoryEntry::new(
            poem_protocol::SessionId::new("s").unwrap(),
            poem_db::MemoryScope::Project,
            "key".into(),
            "canonical orchid".into(),
        );
        entry.id = id.into();
        entry.owner_user_id = Some("alice".into());
        entry.metadata = serde_json::json!({"mem_cube_id":"cube","user_id":"alice","memory_type":"LongTermMemory"});
        let result =
            canonical_graph_scores(&context, "unrelated query", &[entry.clone()], true, false);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(result.unwrap(), vec![(id.into(), 0.93)]);
        stale.store(true, Ordering::Relaxed);
        assert!(
            canonical_graph_scores(&context, "unrelated query", &[entry], true, false)
                .unwrap()
                .is_empty()
        );
        assert!(vectors.load(Ordering::Relaxed) >= 2);
        stopped.store(true, Ordering::Relaxed);
        worker.join().unwrap();
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use std::io::{Read, Write};
    #[test]
    fn registered_cube_lifecycle_uses_scoped_remote_reads_mutations_and_export() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        let worker = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut requests = 0;
            let mut memory = Some("orchid".to_owned());
            while requests < 15 && std::time::Instant::now() < deadline {
                let (mut socket, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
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
                                let (key, value) = line.split_once(':')?;
                                key.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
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
                requests += 1;
                let statement = request["statement"].as_str().unwrap();
                let parameters = &request["parameters"];
                assert_eq!(parameters["tenant"], "shared-tenant");
                for value in ["alice", "cube"] {
                    assert!(parameters.to_string().contains(value), "{request}");
                }
                assert!(
                    statement.contains("user_id") && statement.contains("mem_cube_id"),
                    "{statement}"
                );
                let response=if statement.contains("DETACH DELETE n") {
                    assert!(statement.contains("WITH collect(n) AS nodes"));memory=None;
                    json!({"data":{"fields":["changed"],"values":[[1]]}})
                } else if statement.contains(" SET ") {
                    let text = parameters.get("nodes").and_then(Value::as_array)
                        .and_then(|nodes| nodes.first()).map(|node| &node["memory"])
                        .unwrap_or(&parameters["fields"]["memory"]);
                    memory=Some(text.as_str().unwrap().into());
                    json!({"data":{"fields":["changed"],"values":[[1]]}})
                } else if statement.contains("AS count") {
                    json!({"data":{"fields":["count"],"values":[[if statement.contains("count(r)"){0}else{1}]]}})
                } else if statement.contains("properties(n)") {
                    let rows=memory.as_ref().map(|memory|vec![json!([{"id":id,"memory":memory,"memory_type":"LongTermMemory","status":"activated","user_name":"shared-tenant","user_id":"alice","mem_cube_id":"cube"}])]).unwrap_or_default();
                    json!({"data":{"fields":["node"],"values":rows}})
                } else {json!({"data":{"fields":["source","target","type"],"values":[]}})}.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
            }
            assert_eq!(requests, 15);
        });
        let model = json!({"backend":"ollama","config":{"model_name_or_path":"fixture-model"}});
        let config = json!({"user_id":"alice","cube_id":"cube","text_mem":{"backend":"tree_text","config":{
            "extractor_llm":model,"dispatcher_llm":model,"embedder":{"backend":"ollama","config":{"model_name_or_path":"fixture-embed","embedding_dims":2}},
            "graph_db":{"backend":"neo4j","config":{"uri":format!("http://{address}"),"user":"fixture","password":"fixture","db_name":"neo4j","user_name":"shared-tenant","use_multi_db":false,"auto_create":false,"embedding_dimension":2}}
        }}});
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.allow_write = true;
        context.config.insert("userId".into(), "alice".into());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":config}));
        let session = poem_protocol::SessionId::new("lifecycle-session").unwrap();
        let facade = crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        let slot = poem_memory::memos_cube::MemoryType::Text;
        assert_eq!(
            facade.cube_get("cube", slot, id).unwrap().unwrap().memory,
            "orchid"
        );
        let mut item = TextualMemoryItem::new("updated orchid");
        item.id = id.into();
        item.metadata = json!({"user_id":"alice","mem_cube_id":"cube"});
        facade.cube_update("cube", slot, id, item).unwrap();
        assert_eq!(
            facade.cube_get("cube", slot, id).unwrap().unwrap().memory,
            "updated orchid"
        );
        let snapshot: Value = serde_json::from_str(
            &execute(
                &context,
                &json!({"operation":"export","config":config}).to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(snapshot["nodes"][0]["memory"], "updated orchid");
        let dump = directory.path().join("exported-cube");
        facade.cube_dump_to_dir("cube", &dump, None).unwrap();
        let config_file = dump.join("config.json");
        let mut saved_config: Value =
            serde_json::from_slice(&std::fs::read(&config_file).unwrap()).unwrap();
        let mut saved_nodes: Value =
            serde_json::from_slice(&std::fs::read(dump.join("textual_memory.json")).unwrap())
                .unwrap();
        assert_eq!(saved_nodes["nodes"][0]["memory"], "updated orchid");
        saved_config["user_id"] = json!("mallory");
        std::fs::write(&config_file, serde_json::to_vec(&saved_config).unwrap()).unwrap();
        assert!(facade.cube_load_from_dir("cube", &dump, None).is_err());
        saved_config["user_id"] = json!("alice");
        // Disk endpoints cannot replace the trusted runtime on import.
        saved_config["text_mem"]["config"]["graph_db"]["config"]["uri"] =
            json!("http://127.0.0.1:1");
        saved_nodes["nodes"][0]["memory"] = json!("restored orchid");
        std::fs::write(&config_file, serde_json::to_vec(&saved_config).unwrap()).unwrap();
        std::fs::write(
            dump.join("textual_memory.json"),
            serde_json::to_vec(&saved_nodes).unwrap(),
        )
        .unwrap();
        facade.cube_load_from_dir("cube", &dump, None).unwrap();
        assert_eq!(
            facade.cube_get("cube", slot, id).unwrap().unwrap().memory,
            "restored orchid"
        );
        let outside = tempfile::tempdir().unwrap();
        assert!(
            facade
                .cube_dump_to_dir("cube", &outside.path().join("forbidden"), None)
                .is_err()
        );
        assert!(
            facade
                .cube_load_from_dir("cube", outside.path(), None)
                .is_err()
        );
        assert!(!outside.path().join("forbidden").exists());
        assert!(
            execute(
                &context,
                &json!({"operation":"delete","config":config,"ids":[]}).to_string()
            )
            .is_err()
        );
        let deleted: Value = serde_json::from_str(
            &execute(
                &context,
                &json!({"operation":"delete","config":config,"ids":[id]}).to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(deleted["deleted"], true);
        let absent: Value = serde_json::from_str(
            &execute(
                &context,
                &json!({"operation":"get","config":config,"id":id}).to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(absent.is_null());
        context.allow_write = false;
        assert!(matches!(
            execute(
                &context,
                &json!({"operation":"delete","config":config,"ids":[id]}).to_string()
            ),
            Err(crate::CliError::PermissionDenied)
        ));
        let readonly = crate::memos_service_runtime::MosFacade::new(context, session);
        assert!(matches!(
            readonly.cube_dump_to_dir("cube", &dump, None),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            readonly.cube_load_from_dir("cube", &dump, None),
            Err(crate::CliError::PermissionDenied)
        ));
        assert!(matches!(
            readonly.cube_delete("cube", slot, &[id.into()]),
            Err(crate::CliError::PermissionDenied)
        ));
        worker.join().unwrap();
    }
}
