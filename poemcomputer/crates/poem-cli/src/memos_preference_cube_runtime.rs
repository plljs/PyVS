//! Native preference Cube binding over the Milvus and Qdrant HTTP adapters.
use crate::CliContext;
use poem_api::memos_milvus::{Milvus, MilvusItem, SearchKind};
use poem_config::memos_cube_config::MemoryConfigFactory;
use poem_i18n::{t, t_with_params};
use poem_memory::{
    SideQueryError,
    memos::TextualMemoryItem,
    memos_cube::TextualMemoryBackend,
    memos_preference_adder::{PreferenceRecord, PreferenceWrite},
    memos_preference_retriever::{PreferenceHit, PreferenceSearch},
};
use serde_json::{Map, Value, json};
const KINDS: [&str; 2] = ["explicit_preference", "implicit_preference"];
/// Build components once and inject them into the independent simple facade.
/// Upstream SimplePreferenceTextMemory inherits operations, but accepts live
/// components instead of invoking PreferenceTextMemory's configuration constructor.
pub fn simple_from_config(
    context: &CliContext,
    config: &MemoryConfigFactory,
    owner: &str,
    cube: &str,
) -> Result<poem_memory::memos_simple_preference::SimplePreferenceTextMemory, String> {
    if config.backend != "simple_pref_text" {
        return Err(t("cli.memosPreference.simpleRequiresBackend"));
    }
    let components = std::sync::Arc::new(PreferenceBackend::new(context, config, owner, cube)?);
    Ok(
        poem_memory::memos_simple_preference::SimplePreferenceTextMemory::new(
            components.clone(),
            components.clone(),
            components.clone(),
            components,
        ),
    )
}
impl poem_memory::memos_simple_preference::PreferenceExtractor for PreferenceBackend {
    fn extract(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &Map<String, Value>,
        max_workers: usize,
    ) -> Result<poem_memory::memos_cube::CubeExtraction, String> {
        TextualMemoryBackend::get_memory(self, conversations, msg_type, info, max_workers)
    }
}
impl poem_memory::memos_simple_preference::PreferenceAdder for PreferenceBackend {
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        TextualMemoryBackend::add_with_ids(self, items)
    }
}
impl poem_memory::memos_simple_preference::PreferenceRetriever for PreferenceBackend {
    fn retrieve(
        &self,
        query: &str,
        top_k: usize,
        info: Option<&Map<String, Value>>,
        search_filter: &Map<String, Value>,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.retrieve_filtered(query, top_k, info, search_filter)
    }
}
fn failure(reason: impl Into<String>) -> SideQueryError {
    SideQueryError::RequestFailed {
        reason: reason.into(),
    }
}
pub struct PreferenceBackend {
    store: PreferenceVectorStore,
    context: CliContext,
    owner: String,
    cube: String,
    binding: crate::memos_reader_factory::ReaderBinding,
    reranker: Option<crate::memos_reranker_factory::Reranker>,
}
impl PreferenceBackend {
    fn authorize(&self, write: bool) -> Result<(), String> {
        crate::memory::validate_graph_scope_access(&self.context, &self.owner, &self.cube, write)
    }
    pub fn new(
        context: &CliContext,
        config: &MemoryConfigFactory,
        owner: &str,
        cube: &str,
    ) -> Result<Self, String> {
        let settings = config
            .preference
            .as_ref()
            .ok_or_else(|| t("cli.memosPreferenceCube.configMissing"))?;
        let embedding = config
            .embedder
            .as_ref()
            .ok_or_else(|| t("cli.memosPreferenceCube.embedderMissing"))?;
        let dimension = embedding
            .common
            .embedding_dims
            .map(|n| usize::try_from(n).map_err(|_| t("cli.memosPreferenceCube.invalidDimension")))
            .transpose()?;
        let store = PreferenceVectorStore::new(
            context,
            config
                .vector_db
                .as_ref()
                .ok_or_else(|| t("cli.memosPreferenceCube.vectorConfigMissing"))?,
            dimension,
        )?;
        let llm = config
            .extractor_llm
            .as_ref()
            .ok_or_else(|| t("cli.memosPreferenceCube.modelMissing"))?;
        let mut execution = context.clone();
        // Preference embedders are Cube-local in the Python implementation.
        // ReaderBinding resolves `memoryEmbedding` from project scope, so
        // materialize the Cube embedder there instead of requiring a separate
        // global embedding configuration.
        let embedding_value = if embedding.backend == "universal_api" {
            json!({
                "provider": embedding.provider["provider"].as_str().unwrap_or("openai"),
                "model": embedding.common.model_name_or_path,
                "dimensions": embedding.common.embedding_dims,
                "baseUrl": embedding.provider["base_url"].as_str().unwrap_or("https://api.openai.com/v1"),
                "apiKey": embedding.provider["api_key"].as_str().unwrap_or(""),
                "headers": embedding.common.headers_extra,
            })
        } else if embedding.backend == "ollama" {
            json!({"provider":"ollama","model":embedding.common.model_name_or_path,"baseUrl":embedding.provider["api_base"],"headers":embedding.common.headers_extra})
        } else {
            return Err(t_with_params(
                "cli.memosPreference.unsupportedEmbedder",
                &[("backend", embedding.backend.as_str())],
            ));
        };
        poem_config::memory_embedding::parse(&embedding_value)?;
        execution
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryEmbedding".into(), embedding_value);
        // ReaderBinding treats memoryInternal as authority to replace provider
        // details with the application's shared model configuration. This
        // Cube-local embedding must retain its own endpoint and credentials.
        execution
            .runtime_config
            .project
            .legacy_extra
            .remove("memoryInternal");
        execution.runtime_config.project.legacy_extra.insert("memoryReader".into(), json!({
            "backend":"simple_struct","config":{"llm":llm.to_value(),"embedder":embedding.to_value(),
                "chunker":{"backend":"markdown","config":{}}}}));
        let binding = crate::memos_reader_factory::bind(&execution)?;
        let reranker = settings
            .reranker
            .as_ref()
            .map(|config| crate::memos_reranker_factory::Reranker::from_config(context, config))
            .transpose()?;
        Ok(Self {
            store,
            context: context.clone(),
            owner: owner.into(),
            cube: cube.into(),
            binding,
            reranker,
        })
    }
    fn scope(&self) -> Map<String, Value> {
        json!({"user_id":self.owner,"mem_cube_id":self.cube})
            .as_object()
            .unwrap()
            .clone()
    }
    fn check(&self, payload: &Map<String, Value>) -> Result<(), String> {
        if payload.get("user_id").and_then(Value::as_str) != Some(self.owner.as_str())
            || payload.get("mem_cube_id").and_then(Value::as_str) != Some(self.cube.as_str())
        {
            return Err(t("cli.memosPreferenceCube.ownershipMismatch"));
        }
        Ok(())
    }
    fn item(&self, record: MilvusItem) -> Result<TextualMemoryItem, String> {
        self.check(&record.payload)?;
        let mut item = TextualMemoryItem::new(
            record
                .memory
                .ok_or_else(|| t("cli.memosPreferenceCube.recordMemoryMissing"))?,
        );
        item.id = record.id;
        item.metadata = Value::Object(record.payload);
        if let Some(vector) = record.vector {
            item.metadata["embedding"] = json!(vector);
        }
        if let Some(text) = record.original_text {
            item.metadata["original_text"] = json!(text);
        }
        item.to_dict_checked()?;
        Ok(item)
    }
    fn write_item(
        &self,
        collection: &str,
        record: &PreferenceRecord,
    ) -> Result<(), SideQueryError> {
        self.authorize(true).map_err(failure)?;
        if !self.context.allow_write {
            return Err(failure(t("cli.memosPreferenceCube.writesDisabled")));
        }
        if !KINDS.contains(&collection) {
            return Err(failure(t("cli.memosPreferenceCube.invalidCollection")));
        }
        self.check(&record.payload).map_err(failure)?;
        if record
            .payload
            .get("preference_type")
            .and_then(Value::as_str)
            != Some(collection)
        {
            return Err(failure(t("cli.memosPreferenceCube.collectionTypeMismatch")));
        }
        if let Some(existing) = self
            .store
            .get_by_id(collection, &record.id)
            .map_err(failure)?
        {
            self.check(&existing.payload).map_err(failure)?;
        }
        self.store
            .upsert(
                collection,
                &[MilvusItem {
                    id: record.id.clone(),
                    memory: Some(record.memory.clone()),
                    original_text: record.original_text.clone(),
                    vector: Some(record.vector.clone()),
                    payload: record.payload.clone(),
                    score: None,
                }],
            )
            .map_err(failure)
    }
}
impl PreferenceSearch for PreferenceBackend {
    fn search(
        &self,
        embedding: &[f64],
        query: &str,
        kind: &str,
        limit: usize,
        filter: &Value,
    ) -> Result<Vec<PreferenceHit>, SideQueryError> {
        self.authorize(false).map_err(failure)?;
        if !KINDS.contains(&kind) {
            return Err(failure(t("cli.memosPreferenceCube.invalidCollection")));
        }
        let filters = json!({"and":[self.scope(),filter]});
        self.store
            .search(
                kind,
                embedding,
                query,
                limit,
                filters.as_object().unwrap(),
                SearchKind::Dense,
            )
            .map_err(failure)?
            .into_iter()
            .map(|item| {
                self.check(&item.payload).map_err(failure)?;
                Ok(PreferenceHit {
                    id: item.id,
                    memory: item
                        .memory
                        .ok_or_else(|| failure(t("cli.memosPreferenceCube.memoryMissing")))?,
                    score: item
                        .score
                        .ok_or_else(|| failure(t("cli.memosPreferenceCube.scoreMissing")))?,
                    payload: item.payload,
                    vector: item.vector,
                })
            })
            .collect()
    }
}
impl PreferenceWrite for PreferenceBackend {
    fn add(&self, collection: &str, record: &PreferenceRecord) -> Result<(), SideQueryError> {
        self.write_item(collection, record)
    }
    fn update(
        &self,
        collection: &str,
        id: &str,
        record: &PreferenceRecord,
    ) -> Result<(), SideQueryError> {
        if id != record.id {
            return Err(failure(t("cli.memosPreferenceCube.updateIdMismatch")));
        }
        self.write_item(collection, record)
    }
}
impl TextualMemoryBackend for PreferenceBackend {
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        self.authorize(false)?;
        poem_memory::memos::validate_item_id(id)?;
        if let PreferenceVectorStore::Qdrant { client, .. } = &self.store {
            return client
                .get_by_id(id)?
                .map(|point| self.item(PreferenceVectorStore::normalized(point)?))
                .transpose();
        }
        for kind in KINDS {
            if let Some(record) = self.store.get_by_id(kind, id)? {
                return self.item(record).map(Some);
            }
        }
        Ok(None)
    }
    fn delete(&self, ids: &[String]) -> Result<(), String> {
        self.authorize(true)?;
        if !self.context.allow_write {
            return Err(t("cli.memosPreferenceCube.writesDisabled"));
        }
        for kind in KINDS {
            let scope = PreferenceVectorStore::scoped_filter(kind, &json!(self.scope()))?;
            match &self.store {
                PreferenceVectorStore::Milvus(client) => client.delete_scoped(kind, ids, &scope)?,
                PreferenceVectorStore::Local(store) => store.delete_scoped(ids, &scope)?,
                PreferenceVectorStore::Qdrant { client, .. } => {
                    client.delete_scoped(ids, &scope)?
                }
            }
        }
        Ok(())
    }
    fn initialize(&self) -> Result<(), String> {
        self.authorize(true)?;
        if !self.context.allow_write {
            return Err(t("cli.memosPreferenceCube.initRequiresWrite"));
        }
        self.store.initialize()
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.add_with_ids(items).map(|_| ())
    }
    fn add_with_ids(&self, items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        self.authorize(true)?;
        if !self.context.allow_write {
            return Err(t("cli.memosPreferenceCube.writesDisabled"));
        }
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let mut items = items;
        for item in &mut items {
            if !item.metadata.is_object() {
                return Err(t("cli.memosPreferenceCube.metadataNotObject"));
            }
            for (key, value) in self.scope() {
                if item
                    .metadata
                    .get(&key)
                    .is_some_and(|existing| !existing.is_null() && existing != &value)
                {
                    return Err(t("cli.memosPreferenceCube.inputOwnershipMismatch"));
                }
                item.metadata[key] = value;
            }
            poem_memory::memos_preference_adder::to_record(item).map_err(|e| e.to_string())?;
        }
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let provider = crate::memos_reader_factory::provider(&self.binding, &session)?;
        let embedder = crate::memos_reader_factory::embedding_client(&self.binding)?;
        let embed = |text: &str| {
            embedder
                .embed(&[text.into()])
                .map_err(failure)?
                .vectors
                .into_iter()
                .next()
                .ok_or_else(|| failure(t("cli.memosPreferenceCube.embeddingMissing")))
        };
        let mode = std::env::var("PREFERENCE_ADDER_MODE").unwrap_or_else(|_| "fast".into());
        if !matches!(mode.as_str(), "fast" | "fine") {
            return Err(t("cli.memosPreference.invalidAdderMode"));
        }
        let mut committed = Vec::new();
        for item in items {
            let result = if mode == "fine" {
                poem_memory::memos_preference_adder::add_fine(&item, self, &*provider, &embed)
            } else {
                poem_memory::memos_preference_adder::add_fast(&item, self, &*provider)
            };
            match result {
                Ok(id) => committed.push(id),
                Err(error) => {
                    return Err(t_with_params(
                        "cli.memosPreferenceCube.addPartiallyCompleted",
                        &[
                            ("committed", &format!("{committed:?}")),
                            ("error", &error.to_string()),
                        ],
                    ));
                }
            }
        }
        Ok(committed)
    }
    fn get_memory(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &Map<String, Value>,
        max_workers: usize,
    ) -> Result<poem_memory::memos_cube::CubeExtraction, String> {
        self.authorize(true)?;
        if !(1..=32).contains(&max_workers) {
            return Err(t("cli.memosPreferenceCube.workersRange"));
        }
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let provider = crate::memos_reader_factory::provider(&self.binding, &session)?;
        let embedder = crate::memos_reader_factory::embedding_client(&self.binding)?;
        let embed = |text: &str| {
            embedder
                .embed(&[text.into()])
                .map_err(failure)?
                .vectors
                .into_iter()
                .next()
                .ok_or_else(|| failure(t("cli.memosPreferenceCube.embeddingMissing")))
        };
        let mut trusted = self.scope();
        trusted.insert("session_id".into(), json!(session.as_str()));
        let output = poem_memory::memos_preference_extractor::extract_batch(
            conversations,
            msg_type,
            info,
            &trusted,
            &chrono::Utc::now().to_rfc3339(),
            max_workers,
            &*provider,
            &embed,
        )
        .map_err(|e| e.to_string())?;
        Ok(poem_memory::memos_cube::CubeExtraction {
            memories:output.memories,
            failures:output.failures.into_iter().map(|failure| {
                let kind = match failure.kind {
                    poem_memory::memos_preference_extractor::PreferenceKind::Explicit => "explicit_preference",
                    poem_memory::memos_preference_extractor::PreferenceKind::Implicit => "implicit_preference",
                };
                json!({"chunk_index":failure.chunk_index,"kind":kind,"error":failure.error.to_string()})
            }).collect(),
        })
    }
    fn update(&self, _: &str, _: TextualMemoryItem) -> Result<(), String> {
        Err(t("cli.memosPreference.updateNotImplemented"))
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(false)?;
        let mut output = Vec::new();
        for kind in KINDS {
            // Match the upstream snapshot semantics: a local backend must
            // return the complete scoped collection. 512 was an accidental
            // transport page limit and silently dropped older preferences.
            for record in self.store.get_by_filter(kind, &self.scope(), 10_000)? {
                output.push(self.item(record)?);
            }
        }
        Ok(output)
    }
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
        self.retrieve_filtered(
            query,
            top_k,
            Some(&self.scope()),
            json!({"status":"activated"}).as_object().unwrap(),
        )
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
            return Err(t("cli.memosPreferenceCube.invalidSearchMode"));
        }
        if search.search_priority.is_some() {
            return Err(t("cli.memosPreferenceCube.searchPriorityUnsupported"));
        }
        let mut filter = search
            .search_filter
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        filter.insert("status".into(), json!("activated"));
        self.retrieve_filtered(query, top_k, Some(&search.info), &filter)
    }
    fn export_snapshot(&self) -> Result<Value, String> {
        self.authorize(false)?;
        if let PreferenceVectorStore::Qdrant {
            client, collection, ..
        } = &self.store
        {
            let mut points = Vec::new();
            for kind in KINDS {
                points.extend(client.get_by_filter(
                    &PreferenceVectorStore::scoped_filter(kind, &json!(self.scope()))?,
                    10_000,
                )?);
            }
            return Ok(json!({collection:points}));
        }
        let mut collections = Map::new();
        for kind in KINDS {
            collections.insert(
                kind.into(),
                serde_json::to_value(self.store.get_by_filter(kind, &self.scope(), 10_000)?)
                    .map_err(|e| e.to_string())?,
            );
        }
        Ok(collections.into())
    }
    fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
        self.authorize(true)?;
        if !self.context.allow_write {
            return Err(t("cli.memosPreferenceCube.writesDisabled"));
        }
        let mut snapshot = snapshot;
        if let PreferenceVectorStore::Qdrant { collection, .. } = &self.store {
            let map = snapshot
                .as_object()
                .ok_or_else(|| t("cli.memosPreferenceCube.snapshotNotMap"))?;
            if map.len() == 1
                && map.get(collection).is_some_and(|records| {
                    records.as_array().is_some_and(|records| {
                        records.iter().all(|item| item.get("memory").is_none())
                    })
                })
            {
                let points: Vec<poem_api::memos_qdrant::VectorItem> =
                    serde_json::from_value(map[collection].clone()).map_err(|e| e.to_string())?;
                let mut groups = Map::new();
                for kind in KINDS {
                    groups.insert(kind.into(), json!([]));
                }
                for point in points {
                    let item = PreferenceVectorStore::normalized(point)?;
                    let kind = item
                        .payload
                        .get("preference_type")
                        .and_then(Value::as_str)
                        .filter(|kind| KINDS.contains(kind))
                        .ok_or_else(|| t("cli.memosPreferenceCube.invalidQdrantSnapshotType"))?;
                    groups
                        .get_mut(kind)
                        .unwrap()
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::to_value(&item).map_err(|e| e.to_string())?);
                }
                snapshot = groups.into();
            }
        }
        let collections = snapshot
            .as_object()
            .ok_or_else(|| t("cli.memosPreferenceCube.snapshotNotMap"))?;
        let mut prepared = Vec::new();
        for (kind, values) in collections {
            if !KINDS.contains(&kind.as_str()) {
                return Err(t("cli.memosPreferenceCube.unexpectedSnapshotCollection"));
            }
            let items: Vec<MilvusItem> =
                serde_json::from_value(values.clone()).map_err(|e| e.to_string())?;
            if items.len() > 10000 {
                return Err(t("cli.memosPreferenceCube.snapshotCollectionTooLarge"));
            }
            let mut seen = std::collections::HashSet::new();
            for item in &items {
                if !seen.insert(&item.id) {
                    return Err(t("cli.memosPreferenceCube.duplicateSnapshotId"));
                }
                self.check(&item.payload)?;
                let item = self.item(item.clone())?;
                poem_memory::memos_preference_adder::to_record(&item).map_err(|e| e.to_string())?;
                if item.metadata["preference_type"] != kind.as_str() {
                    return Err(t("cli.memosPreferenceCube.snapshotTypeMismatch"));
                }
            }
            prepared.push((kind, items));
        }
        if matches!(
            self.store,
            PreferenceVectorStore::Qdrant { .. } | PreferenceVectorStore::Local(_)
        ) {
            let mut seen = std::collections::HashSet::new();
            for (_, items) in &prepared {
                if items.iter().any(|item| !seen.insert(&item.id)) {
                    return Err(t("cli.memosPreferenceCube.qdrantSnapshotIdReuse"));
                }
            }
        }
        for (kind, items) in prepared {
            for chunk in items.chunks(100) {
                for item in chunk {
                    if let Some(existing) = self.store.get_by_id(kind, &item.id)? {
                        self.check(&existing.payload)?;
                    }
                }
                self.store.upsert(kind, chunk)?;
            }
        }
        Ok(())
    }
}

enum PreferenceVectorStore {
    Milvus(Milvus),
    Local(crate::memos_general_vectors::Store),
    Qdrant {
        client: poem_api::memos_qdrant::Qdrant,
        metric: &'static str,
        collection: String,
    },
}
impl PreferenceVectorStore {
    fn new(
        context: &CliContext,
        config: &poem_config::memos_vector_config::VectorDBConfigFactory,
        dimension: Option<usize>,
    ) -> Result<Self, String> {
        use poem_config::memos_vector_config::{DistanceMetric, VectorDBConfigFactory as Config};
        let metric = |value: Option<&DistanceMetric>| match value {
            Some(DistanceMetric::Euclidean) => "euclidean",
            Some(DistanceMetric::Dot) => "dot",
            _ => "cosine",
        };
        match config {
            Config::Milvus(config) => {
                if KINDS
                    .iter()
                    .any(|kind| !config.collection_name.iter().any(|name| name == kind))
                {
                    return Err(t("cli.memosPreferenceCube.milvusRequiresCollections"));
                }
                let dimension = config.validate_runtime(dimension)?;
                Ok(Self::Milvus(
                    Milvus::new(
                        &config.uri,
                        dimension,
                        metric(config.distance_metric.as_ref()),
                        config.user_name.clone(),
                        config.password.clone(),
                        crate::runtime::model_api_network_guard(context),
                    )?
                    .with_timeout(context.timeout)?,
                ))
            }
            Config::Qdrant(config) => {
                let configured = config
                    .vector_dimension
                    .map(|n| {
                        usize::try_from(n)
                            .map_err(|_| t("cli.memosPreferenceCube.invalidQdrantDimension"))
                    })
                    .transpose()?;
                if configured.is_some() && dimension.is_some() && configured != dimension {
                    return Err(t("cli.memosPreferenceCube.qdrantDimensionsDiffer"));
                }
                let dimension = configured
                    .or(dimension)
                    .filter(|n| (1..=65536).contains(n))
                    .ok_or_else(|| t("cli.memosPreferenceCube.qdrantDimensionRequired"))?;
                if config.path.is_some() {
                    let (store, store_dimension) = crate::memos_general_vectors::Store::new(
                        context,
                        &Config::Qdrant(config.clone()),
                        Some(dimension as i64),
                    )?;
                    if store_dimension != dimension {
                        return Err(t("cli.memosPreferenceCube.qdrantDimensionsDiffer"));
                    }
                    return Ok(Self::Local(store));
                }
                let endpoint = if let Some(url) = &config.url {
                    url.clone()
                } else {
                    let host = config.host.as_deref().unwrap_or("localhost");
                    let port = config.port.unwrap_or(6333);
                    if !(1..=65535).contains(&port) {
                        return Err(t("cli.memosPreferenceCube.invalidQdrantPort"));
                    }
                    let mut endpoint = reqwest::Url::parse("http://localhost")
                        .map_err(|_| t("cli.memosPreferenceCube.invalidQdrantEndpoint"))?;
                    endpoint
                        .set_host(Some(host))
                        .map_err(|_| t("cli.memosPreferenceCube.invalidQdrantHost"))?;
                    endpoint
                        .set_port(Some(port as u16))
                        .map_err(|_| t("cli.memosPreferenceCube.invalidQdrantPort"))?;
                    endpoint.to_string()
                };
                let client = poem_api::memos_qdrant::Qdrant::new(
                    &endpoint,
                    &config.collection_name,
                    dimension,
                    config.api_key.clone(),
                    crate::runtime::model_api_network_guard(context),
                )?
                .with_timeout(context.timeout)?;
                Ok(Self::Qdrant {
                    client,
                    metric: metric(config.distance_metric.as_ref()),
                    collection: config.collection_name.clone(),
                })
            }
        }
    }
    fn initialize(&self) -> Result<(), String> {
        match self {
            Self::Milvus(client) => {
                client.create_collections(&KINDS.iter().map(|s| (*s).into()).collect::<Vec<_>>())
            }
            Self::Local(store) => store.initialize(),
            Self::Qdrant { client, metric, .. } => {
                client.create_collection(metric)?;
                client.ensure_payload_indexes(&[
                    "user_id".into(),
                    "mem_cube_id".into(),
                    "session_id".into(),
                    "preference_type".into(),
                    "status".into(),
                ])
            }
        }
    }
    fn normalized(item: poem_api::memos_qdrant::VectorItem) -> Result<MilvusItem, String> {
        let mut payload = item
            .payload
            .ok_or_else(|| t("cli.memosPreferenceCube.qdrantPayloadMissing"))?;
        let memory = payload
            .remove("memory")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| t("cli.memosPreferenceCube.qdrantMemoryMissing"))?;
        let original_text = match payload.remove("original_text") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => Some(value),
            _ => return Err(t("cli.memosPreferenceCube.qdrantOriginalTextInvalid")),
        };
        Ok(MilvusItem {
            id: item.id,
            memory: Some(memory),
            original_text,
            vector: item.vector,
            payload,
            score: item.score,
        })
    }
    fn upsert(&self, kind: &str, items: &[MilvusItem]) -> Result<(), String> {
        match self {
            Self::Milvus(client) => client.upsert(kind, items),
            Self::Local(store) => {
                let points = items
                    .iter()
                    .map(|item| {
                        if item.payload.get("preference_type").and_then(Value::as_str) != Some(kind)
                        {
                            return Err(t("cli.memosPreferenceCube.localCollectionTypeMismatch"));
                        }
                        let mut payload = item.payload.clone();
                        payload.insert(
                            "memory".into(),
                            json!(
                                item.memory
                                    .as_deref()
                                    .ok_or_else(|| t("cli.memosPreferenceCube.memoryMissing"))?
                            ),
                        );
                        if let Some(text) = &item.original_text {
                            payload.insert("original_text".into(), json!(text));
                        }
                        Ok(poem_api::memos_qdrant::VectorItem {
                            id: item.id.clone(),
                            vector: item.vector.clone(),
                            payload: Some(payload),
                            score: None,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                store.add(&points)
            }
            Self::Qdrant { client, .. } => {
                let points = items
                    .iter()
                    .map(|item| {
                        if item.payload.get("preference_type").and_then(Value::as_str) != Some(kind)
                        {
                            return Err(t("cli.memosPreferenceCube.qdrantCollectionTypeMismatch"));
                        }
                        let mut payload = item.payload.clone();
                        payload.insert(
                            "memory".into(),
                            json!(
                                item.memory
                                    .as_deref()
                                    .ok_or_else(|| t("cli.memosPreferenceCube.memoryMissing"))?
                            ),
                        );
                        if let Some(text) = &item.original_text {
                            payload.insert("original_text".into(), json!(text));
                        }
                        Ok(poem_api::memos_qdrant::VectorItem {
                            id: item.id.clone(),
                            vector: item.vector.clone(),
                            payload: Some(payload),
                            score: None,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                client.upsert(&points)
            }
        }
    }
    fn get_by_id(&self, kind: &str, id: &str) -> Result<Option<MilvusItem>, String> {
        match self {
            Self::Milvus(client) => client.get_by_id(kind, id),
            Self::Local(store) => store
                .get_by_id(id)?
                .map(Self::normalized)
                .transpose()
                .and_then(|item| {
                    if item.as_ref().is_some_and(|i| {
                        i.payload.get("preference_type").and_then(Value::as_str) != Some(kind)
                    }) {
                        Err(t("cli.memosPreferenceCube.localIdOtherKind"))
                    } else {
                        Ok(item)
                    }
                }),
            Self::Qdrant { client, .. } => client
                .get_by_id(id)?
                .map(|item| {
                    let item = Self::normalized(item)?;
                    if item.payload.get("preference_type").and_then(Value::as_str) != Some(kind) {
                        return Err(t("cli.memosPreferenceCube.qdrantIdOtherKind"));
                    }
                    Ok(item)
                })
                .transpose(),
        }
    }
    fn scoped_filter(kind: &str, filter: &Value) -> Result<Map<String, Value>, String> {
        if !KINDS.contains(&kind) || !filter.is_object() {
            return Err(t("cli.memosPreferenceCube.invalidKindFilter"));
        }
        // The immutable scope is a separate MUST branch. User OR/NOT clauses
        // cannot replace it, and contradictory predicates simply match nothing.
        Ok(json!({"and":[{"preference_type":kind},filter]})
            .as_object()
            .unwrap()
            .clone())
    }
    fn get_by_filter(
        &self,
        kind: &str,
        filter: &Map<String, Value>,
        page_size: usize,
    ) -> Result<Vec<MilvusItem>, String> {
        match self {
            Self::Milvus(client) => client.get_by_filter(kind, filter, page_size),
            Self::Local(store) => store
                .get_by_filter(&Self::scoped_filter(kind, &json!(filter))?, page_size)?
                .into_iter()
                .map(Self::normalized)
                .collect(),
            Self::Qdrant { client, .. } => client
                .get_by_filter(&Self::scoped_filter(kind, &json!(filter))?, page_size)?
                .into_iter()
                .map(Self::normalized)
                .collect(),
        }
    }
    fn search(
        &self,
        kind: &str,
        vector: &[f64],
        query: &str,
        top_k: usize,
        filter: &Map<String, Value>,
        search_kind: SearchKind,
    ) -> Result<Vec<MilvusItem>, String> {
        match self {
            Self::Milvus(client) => client.search(kind, vector, query, top_k, filter, search_kind),
            Self::Local(store) => store
                .search(vector, top_k, &Self::scoped_filter(kind, &json!(filter))?)?
                .into_iter()
                .map(Self::normalized)
                .collect(),
            Self::Qdrant { client, .. } => client
                .search(vector, top_k, &Self::scoped_filter(kind, &json!(filter))?)?
                .into_iter()
                .map(Self::normalized)
                .collect(),
        }
    }
}

impl PreferenceBackend {
    fn retrieve_filtered(
        &self,
        query: &str,
        top_k: usize,
        info: Option<&Map<String, Value>>,
        search_filter: &Map<String, Value>,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.authorize(false)?;
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let embedder = crate::memos_reader_factory::embedding_client(&self.binding)?;
        let embed = |text: &str| {
            embedder
                .embed(&[text.into()])
                .map_err(failure)?
                .vectors
                .into_iter()
                .next()
                .ok_or_else(|| failure(t("cli.memosPreferenceCube.embeddingMissing")))
        };
        let query_vector = embed(query).map_err(|e| e.to_string())?;
        let cached_embed = |_: &str| Ok(query_vector.clone());
        let rerank = |query: &str, items: &[TextualMemoryItem], limit: usize| {
            self.reranker
                .as_ref()
                .unwrap()
                .rerank(query, items, Some(&query_vector), limit, None)
                .map_err(failure)
                .map(|items| {
                    items
                        .into_iter()
                        .map(|(item, score)| (item.id, score))
                        .collect()
                })
        };
        let threshold = std::env::var("PREFERENCE_SEARCH_THRESHOLD")
            .unwrap_or_else(|_| "0".into())
            .parse::<f64>()
            .map_err(|_| t("cli.memosPreferenceCube.invalidThreshold"))?;
        // An absent consumption record means the current Cube, not an empty
        // nested boolean condition (which checked Qdrant filters reject).
        let mut info = info.cloned().unwrap_or_default();
        info.remove("chat_history");
        info.remove("session_id");
        if info.is_empty() {
            info = self.scope();
        }
        poem_memory::memos_preference_retriever::retrieve(
            query,
            top_k,
            Some(&info),
            Some(&Value::Object(search_filter.clone())),
            threshold,
            self,
            &cached_embed,
            self.reranker
                .as_ref()
                .map(|_| &rerank as &poem_memory::memos_preference_retriever::PreferenceRerank<'_>),
        )
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod simple_tests {
    use super::*;
    use std::io::{Read, Write};
    #[test]
    fn simple_preference_cube_factory_executes_embedding_and_both_scoped_qdrant_buckets() {
        preference_cube_search(false, "simple_pref_text");
    }
    #[test]
    fn shared_preference_search_rechecks_grants_and_rejects_writes() {
        for backend in ["simple_pref_text", "pref_text"] {
            preference_cube_search(true, backend);
        }
    }
    fn preference_cube_search(shared: bool, backend: &str) {
        let _env = crate::test_env::lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut kinds = std::collections::BTreeSet::new();
            let mut embeddings = 0;
            while kinds.len() < 2 && std::time::Instant::now() < deadline {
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
                let (path, request) = loop {
                    let count = socket.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    bytes.extend_from_slice(&buffer[..count]);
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
                            break (
                                header
                                    .lines()
                                    .next()
                                    .unwrap()
                                    .split_whitespace()
                                    .nth(1)
                                    .unwrap()
                                    .to_owned(),
                                serde_json::from_slice::<Value>(&bytes[end + 4..end + 4 + length])
                                    .unwrap(),
                            );
                        }
                    }
                };
                let body=if path=="/v1/embeddings" {
                    embeddings+=1; assert_eq!(request["model"],"pref-embed");
                    json!({"data":[{"index":0,"embedding":[1.0,0.0]}]})
                } else {
                    assert_eq!(path,"/collections/preferences/points/query");
                    assert_eq!(request["query"],json!([1.0,0.0]));
                    assert_eq!(request["limit"],2);
                    let filter=request["filter"].to_string();
                    for value in ["user_id","alice","mem_cube_id","cube","status","activated"] { assert!(filter.contains(value),"{filter}"); }
                    let kind=KINDS.into_iter().find(|kind|filter.contains(kind)).unwrap();
                    assert!(kinds.insert(kind.to_owned()));
                    let id=if kind==KINDS[0] {"00000000-0000-4000-8000-000000000001"} else {"00000000-0000-4000-8000-000000000002"};
                    json!({"status":"ok","result":{"points":[{"id":id,"vector":[1.0,0.0],"score":0.9,"payload":{"memory":kind,"preference":"tea","preference_type":kind,"user_id":"alice","mem_cube_id":"cube","status":"activated"}}]}})
                }.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
            assert_eq!(embeddings, 1);
            assert_eq!(kinds.len(), 2);
        });
        let component = json!({"backend":"naive","config":{}});
        let config=poem_config::memos_cube_config::GeneralMemCubeConfig::parse(&json!({
            "user_id":"alice","cube_id":"cube","pref_mem":{"backend":backend,"config":{
                "extractor_llm":{"backend":"openai","config":{"api_base":format!("http://{address}/v1"),"api_key":"fixture","model_name_or_path":"pref-model","rate_limit":{"enabled":false}}},
                "embedder":{"backend":"universal_api","config":{"provider":"openai","base_url":format!("http://{address}/v1"),"api_key":"fixture","model_name_or_path":"pref-embed","embedding_dims":2}},
                "vector_db":{"backend":"qdrant","config":{"collection_name":"preferences","url":format!("http://{address}"),"vector_dimension":2}},
                "extractor":component,"adder":component,"retriever":component
            }}}),&Default::default()).unwrap();
        assert!(
            poem_memory::memos_cube::GeneralMemCube::from_config(config.clone()).is_err(),
            "unbound simple backend must not become naive storage"
        );
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.config.insert("userId".into(), "alice".into());
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.base_url = Some(format!("http://{address}/v1"));
        context.runtime_config.project.api.api_key = Some("fixture".into());
        context.runtime_config.project.api.model = Some("pref-model".into());
        context.runtime_config.project.api.retry_count = Some(0);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("currentSessionId".into(), json!("s"));
        let session = poem_protocol::SessionId::new("s").unwrap();
        let owner = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        if shared {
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
                        .create_memos_cube(&setup_owner, "cube", "Preferences", None)
                        .await?;
                    store.grant_memos_cube(&setup_owner, "cube", "bob").await
                },
                context.timeout,
            )
            .unwrap();
            context.config.insert("userId".into(), "bob".into());
        }
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":config.to_value()}));
        let cube = crate::memos_cube_runtime::from_config(&context, config).unwrap();
        let caller = if shared { "bob" } else { "alice" };
        let items = if shared {
            context.allow_write = true;
            let facade =
                crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
            facade
                .cube_register(
                    "cube",
                    poem_memory::memos_cube::MemoryType::Preference,
                    None,
                )
                .unwrap();
            let mut defaults = poem_config::memos_defaults::DefaultConfigRequest::new("unused");
            defaults.user_id = caller.into();
            let mut mos = defaults
                .mos_config(directory.path(), &Default::default())
                .unwrap();
            mos.settings.enable_textual_memory = false;
            mos.settings.enable_preference_memory = true;
            let result = facade
                .search_with_config(
                    &mos,
                    &crate::memos_service_runtime::MosSearchRequest {
                        query: "tea".into(),
                        top_k: Some(1),
                        session_id: Some("other-session".into()),
                        ..Default::default()
                    },
                    &[],
                )
                .unwrap();
            assert!(result.text_mem.is_empty());
            assert_eq!(result.pref_mem.len(), 1);
            assert_eq!(result.pref_mem[0].cube_id, "cube");
            result.pref_mem.into_iter().next().unwrap().memories
        } else {
            cube.search_in(
                caller,
                poem_memory::memos_cube::MemoryType::Preference,
                "tea",
                1,
            )
            .unwrap()
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].memory, KINDS[0]);
        assert_eq!(items[1].memory, KINDS[1]);
        if shared {
            use poem_memory::memos_cube::{MemoryType, TextualMemory};
            assert!(cube.initialize(caller, MemoryType::Preference).is_err());
            let Some(TextualMemory::Bound(backend)) = cube.pref_mem() else {
                panic!("bound backend required")
            };
            // Direct facade use must enforce permissions too, before any I/O.
            assert!(backend.add(vec![]).is_err());
            assert!(backend.delete(&[]).is_err());
            assert!(backend.initialize().is_err());
            assert!(backend.import_snapshot(json!({})).is_err());
            assert!(backend.get_memory(&[], "chat", &Map::new(), 1).is_err());
            crate::memory::run_memory_async(
                async move {
                    let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                    store.revoke_memos_cube(&owner, "cube", "bob").await
                },
                context.timeout,
            )
            .unwrap();
            assert!(backend.search("tea", 1).is_err());
            assert!(backend.get_all().is_err());
            assert!(backend.get(&items[0].id).is_err());
            assert!(backend.export_snapshot().is_err());
        }
        assert!(
            cube.search_in(
                "bob",
                poem_memory::memos_cube::MemoryType::Preference,
                "tea",
                1
            )
            .is_err()
        );
        worker.join().unwrap();
    }
}
