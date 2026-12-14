//! PolarDB Cube lifecycle binding. Tree organization/durable scheduling are
//! tracked separately and must not be silently ignored when requested.
use crate::CliContext;
use poem_config::{
    memos_cube_config::MemoryConfigFactory, memos_graph_config::GraphDBConfigFactory,
};
use poem_i18n::{t, t_with_params};
use poem_memory::{
    memos::TextualMemoryItem,
    memos_cube::{CubeExtraction, TextualMemoryBackend},
};
use serde_json::{Map, Value, json};

pub struct PolarDbCubeBackend {
    context: CliContext,
    owner: String,
    cube: String,
    reader: Value,
    keep: usize,
    reorganize: bool,
    component: Value,
    durable: bool,
    cleanup_working: bool,
}
fn bind_metadata(metadata: &mut Value, owner: &str, cube: &str) -> Result<(), String> {
    let fields = metadata
        .as_object_mut()
        .ok_or(t("cli.memosPolardbCube.metadataNotObject"))?;
    for (key, expected) in [("user_id", owner), ("mem_cube_id", cube)] {
        if fields
            .get(key)
            .is_some_and(|value| !value.is_null() && value.as_str() != Some(expected))
        {
            return Err(t("cli.memosPolardbCube.ownershipMismatch"));
        }
        fields.insert(key.into(), json!(expected));
    }
    Ok(())
}
fn bind_derived_embedding_identity(
    node: &mut TextualMemoryItem,
    identities: &std::collections::BTreeMap<String, Value>,
) -> Result<(), String> {
    let key = json!([node.memory, node.metadata["embedding"]]).to_string();
    let identity = identities
        .get(&key)
        .ok_or(t("cli.memosPolardbCube.derivedIdentityMissing"))?;
    node.metadata["embedding_model"] = identity["model"].clone();
    node.metadata["embedding_endpoint"] = identity["endpoint"].clone();
    node.metadata["embedding_used_backup"] = identity["backup"].clone();
    Ok(())
}
impl PolarDbCubeBackend {
    pub fn enqueue_optimization(
        &self,
        kind: &str,
        limit: usize,
        task: Option<&str>,
    ) -> Result<Value, String> {
        if !self.context.allow_write
            || !matches!(kind, "LongTermMemory" | "UserMemory")
            || !(20..=10000).contains(&limit)
        {
            return Err(t("cli.memosPolardbCube.optimizeInvalidOrDisabled"));
        }
        let slot = self.configured_slot()?;
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let access = crate::memory::memory_access_context(&self.context, &session);
        if access.user_id.as_deref() != Some(self.owner.as_str()) {
            return Err(t("cli.memosPolardbCube.optimizerCallerMismatch"));
        }
        let message: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(json!({
            "item_id":task.map(str::to_owned).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            "user_id":self.owner,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),"label":"polardb_optimize",
            "content":json!({"cube_id":self.cube,"slot":slot,"memory_type":kind,"candidate_limit":limit,"target_binding":self.target_binding()}).to_string()
        })).map_err(|e| e.to_string())?;
        message.validate()?;
        let tasks = vec![serde_json::to_value(&message).map_err(|e| e.to_string())?];
        self.call(json!({"operation":"add_batch_with_outbox","nodes":[],"tasks":tasks}))?;
        self.flush_organization_outbox().map_err(|e| {
            t_with_params(
                "cli.memosPolardbCube.optimizeTaskPublicationPending",
                &[
                    ("task_id", message.item_id.as_str()),
                    ("error", e.to_string().as_str()),
                ],
            )
        })?;
        Ok(json!({"task_id":message.item_id,"tasks":tasks}))
    }
    fn register_optimization_task(&self, task: &str, kind: &str) -> Result<(), String> {
        // A cancelled tombstone is a successful fence too. Publish the durable
        // preparation so the scheduler can settle it cancelled, never revive it.
        self.call(
            json!({"operation":"register_optimization_task","task_id":task,"memory_type":kind}),
        )?;
        Ok(())
    }
    pub fn optimize(&self, kind: &str, limit: usize, task: Option<&str>) -> Result<Value, String> {
        if !self.context.allow_write {
            return Err(t("cli.memosPolardbCube.optimizeWritesDisabled"));
        }
        if !matches!(kind, "LongTermMemory" | "UserMemory") || !(20..=10000).contains(&limit) {
            return Err(t("cli.memosPolardbCube.optimizeRequirements"));
        }
        self.configured_slot()?;
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let access = crate::memory::memory_access_context(&self.context, &session);
        if access.user_id.as_deref() != Some(self.owner.as_str()) {
            return Err(t("cli.memosPolardbCube.optimizerCallerMismatch"));
        }
        let task = task
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        self.optimize_task(kind, limit, &task).map_err(|e| {
            t_with_params(
                "cli.memosPolardbCube.optimizeTaskFailed",
                &[("task_id", task.as_str()), ("error", e.as_str())],
            )
        })
    }
    fn optimize_task(&self, kind: &str, limit: usize, task: &str) -> Result<Value, String> {
        self.call(json!({"operation":"initialize_organization"}))?;
        let mut record = self.call(json!({"operation":"optimization_record","task_id":task}))?;
        if record.is_null() || record["status"] == "queued" {
            let raw=self.call(json!({"operation":"optimization_candidates","memory_type":kind,"include_embedding":true}))?;
            let sources = raw
                .as_array()
                .ok_or(t("cli.memosPolardbCube.invalidOptimizationCandidates"))?;
            if sources.len() > limit {
                return Err(t("cli.memosPolardbCube.candidatesExceedLimit"));
            }
            let groups = optimization_partitions(sources)?;
            record=self.call(json!({"operation":"reserve_optimization","task_id":task,"memory_type":kind,"manifest":{"sources":sources,"groups":groups}}))?;
        }
        if record["memory_type"] != kind {
            return Err(t("cli.memosPolardbCube.taskMemoryTypeChanged"));
        }
        if record["status"] == "cancelled" {
            return Err(t("cli.memosPolardbCube.taskCancelled"));
        }
        if record["status"] == "completed" {
            return Ok(record["receipt"].clone());
        }
        let manifest = &record["manifest"];
        let groups = manifest["groups"]
            .as_array()
            .ok_or(t("cli.memosPolardbCube.optimizerGroupsMissing"))?;
        let snapshots = manifest["sources"]
            .as_array()
            .ok_or(t("cli.memosPolardbCube.optimizerSnapshotsMissing"))?;
        let started = std::time::Instant::now();
        for (index, group) in groups.iter().enumerate() {
            if started.elapsed() >= self.context.timeout {
                return Err(t("cli.memosPolardbCube.optimizeDeadline"));
            }
            let ids = group
                .as_array()
                .ok_or(t("cli.memosPolardbCube.invalidOptimizerGroupIds"))?;
            let sources = ids
                .iter()
                .map(|id| {
                    snapshots
                        .iter()
                        .find(|n| n["id"] == *id)
                        .cloned()
                        .ok_or(t("cli.memosPolardbCube.optimizerSourceMissing"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let anchor = sources
                .first()
                .and_then(|n| n["id"].as_str())
                .ok_or(t("cli.memosPolardbCube.optimizerAnchorMissing"))?;
            let child = format!("{task}:cluster:{index}");
            let saved = self
                .call(json!({"operation":"organization_plan","task_id":child,"source":anchor}))?;
            if saved.is_null() {
                // Recheck root before costly model calls; the transaction
                // repeats this check before accepting any derived output.
                let current =
                    self.call(json!({"operation":"optimization_record","task_id":task}))?;
                if current["status"] != "running" {
                    return Err(t("cli.memosPolardbCube.optimizerNoLongerRunning"));
                }
                let nodes = Self::items(json!(sources))?;
                let binding = crate::memos_reader_factory::bind(&self.context)?;
                let session = crate::memory::current_memory_session_id(&self.context)
                    .map_err(|e| e.to_string())?;
                let provider = crate::memos_reader_factory::provider(&binding, &session)?;
                let client = crate::memos_reader_factory::embedding_client(&binding)?;
                let identities = std::cell::RefCell::new(std::collections::BTreeMap::new());
                let embed = |text: &str| {
                    let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
                    let mut batch = client.embed(&[text.into()]).map_err(fail)?;
                    if batch.vectors.len() != 1 {
                        return Err(fail(t(
                            "cli.memosPolardbCube.optimizerEmbeddingCountMismatch",
                        )));
                    }
                    let vector = batch.vectors.remove(0);
                    let key = json!([text, vector]).to_string();
                    let identity = json!({"model":batch.model,"endpoint":batch.endpoint,"backup":batch.used_backup});
                    if identities
                        .borrow()
                        .get(&key)
                        .is_some_and(|old| old != &identity)
                    {
                        return Err(fail(t("cli.memosPolardbCube.optimizerConflictingIdentity")));
                    }
                    identities.borrow_mut().insert(key, identity);
                    Ok(vector)
                };
                let structure =
                    poem_memory::memos_structure::plan_cluster(&nodes, kind, 4, &*provider, &embed)
                        .map_err(|e| e.to_string())?;
                let mut parents = structure
                    .parents
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| t("cli.memosPolardbCube.cannotSerializeSummaries"))?;
                for parent in &mut parents {
                    bind_metadata(&mut parent["metadata"], &self.owner, &self.cube)?;
                    let key =
                        json!([parent["memory"], parent["metadata"]["embedding"]]).to_string();
                    let identity = identities
                        .borrow()
                        .get(&key)
                        .cloned()
                        .ok_or(t("cli.memosPolardbCube.summaryIdentityMissing"))?;
                    parent["metadata"]["embedding_model"] = identity["model"].clone();
                    parent["metadata"]["embedding_endpoint"] = identity["endpoint"].clone();
                    parent["metadata"]["embedding_used_backup"] = identity["backup"].clone();
                }
                let edges = structure
                    .parent_edges
                    .iter()
                    .map(|(parent, child)| json!({"source":parent,"target":child,"type":"PARENT"}))
                    .collect::<Vec<_>>();
                self.call(json!({"operation":"reserve_optimization_group","task_id":task,"group_index":index,"plan":{"sources":sources,"nodes":parents,"edges":edges,"result":{"operation":"optimization_cluster","root_task":task,"memory_type":kind}}}))?;
            }
            self.call(
                json!({"operation":"apply_optimization_group","task_id":task,"group_index":index}),
            )?;
        }
        self.call(json!({"operation":"complete_optimization","task_id":task}))
    }
    pub fn new(
        context: &CliContext,
        component: &MemoryConfigFactory,
        owner: &str,
        cube: &str,
    ) -> Result<Self, String> {
        let tree = component
            .tree
            .as_ref()
            .ok_or(t("cli.memosPolardbCube.treeSettingsMissing"))?;
        if !matches!(&tree.graph_db, GraphDBConfigFactory::PolarDB(_)) {
            return Err(t("cli.memosPolardbCube.graphBackendMismatch"));
        }
        let mode = tree.settings.mode.as_deref().unwrap_or("sync");
        if !matches!(mode, "sync" | "async" | "durable") {
            return Err(t("cli.memosPolardbCube.treeModeInvalid"));
        }
        let reader = json!({"backend":"simple_struct","config":{
            "llm":component.extractor_llm.as_ref().ok_or(t("cli.memosPolardbCube.extractorMissing"))?.to_value(),
            "embedder":component.embedder.as_ref().ok_or(t("cli.memosPolardbCube.embedderMissing"))?.to_value(),
            "chunker":{"backend":"markdown","config":{}}}});
        let reader = if let Some(custom) = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubeExtractionReader")
        {
            let custom = poem_config::memos_reader_config::MemReaderConfigFactory::parse(
                custom,
                &std::env::vars().collect(),
            )?;
            if custom.embedder.to_value()
                != component
                    .embedder
                    .as_ref()
                    .ok_or(t("cli.memosPolardbCube.embedderMissing"))?
                    .to_value()
            {
                return Err(t("cli.memosPolardbCube.readerEmbedderDiffer"));
            }
            custom.to_value()
        } else {
            reader
        };
        let mut execution = context.clone();
        let extra = &mut execution.runtime_config.project.legacy_extra;
        extra.insert("memoryGraph".into(), tree.graph_db.to_value());
        extra.insert("memoryRecallLlm".into(), tree.dispatcher_llm.to_value());
        extra.insert(
            "memorySearchStrategy".into(),
            json!(tree.settings.search_strategy),
        );
        extra.insert(
            "memorySearchIncludeEmbedding".into(),
            json!(tree.settings.include_embedding.unwrap_or(false)),
        );
        extra.remove("memoryInternet");
        if let Some(internet) = &tree.internet_retriever {
            extra.insert("memoryInternet".into(), internet.to_value());
        }
        extra.insert("memoryReranker".into(), tree.reranker.as_ref().map(|config| config.to_value()).unwrap_or_else(|| json!({"backend":"cosine_local","config":{"level_weights":{"topic":1.0,"concept":1.0,"fact":1.0},"level_field":"background"}})));
        extra.insert(
            "memoryCubeScope".into(),
            json!({"user_id":owner,"mem_cube_id":cube}),
        );
        extra.insert("memoryReader".into(), reader.clone());
        extra.remove("memoryEmbedding");
        let binding = crate::memos_reader_factory::bind(&execution)?;
        let primary = binding
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryEmbedding")
            .cloned()
            .ok_or(t("cli.memosPolardbCube.embeddingBindingMissing"))?;
        execution
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryEmbedding".into(), primary);
        let keep = tree
            .settings
            .memory_size
            .as_ref()
            .and_then(|m| m.get("WorkingMemory"))
            .and_then(Value::as_u64)
            .map(usize::try_from)
            .transpose()
            .map_err(|_| t("cli.memosPolardbCube.invalidCapacity"))?
            .unwrap_or(20);
        if keep > 10000 {
            return Err(t("cli.memosPolardbCube.capacityExceedsLimit"));
        }
        Ok(Self {
            context: execution,
            owner: owner.into(),
            cube: cube.into(),
            reader,
            keep,
            reorganize: tree.settings.reorganize.unwrap_or(false),
            component: component.to_value(),
            durable: mode != "sync",
            cleanup_working: mode != "async",
        })
    }
    fn call(&self, request: Value) -> Result<Value, String> {
        serde_json::from_str(&crate::memos_polardb_runtime::execute(
            &self.context,
            &request.to_string(),
        )?)
        .map_err(|_| t("cli.memosPolardbCube.invalidResponse"))
    }
    fn items(value: Value) -> Result<Vec<TextualMemoryItem>, String> {
        serde_json::from_value(value).map_err(|e| {
            t_with_params(
                "cli.memosPolardbCube.invalidMemoryRecords",
                &[("error", e.to_string().as_str())],
            )
        })
    }
    fn check_recall_tenant(&self, tenant: Option<&str>) -> Result<(), String> {
        let bound =
            self.context.runtime_config.project.legacy_extra["memoryGraph"]["config"]["user_name"]
                .as_str();
        if tenant.is_some_and(|tenant| Some(tenant) != bound) {
            return Err(t("cli.memosPolardbCube.recallTenantMismatch"));
        }
        Ok(())
    }
    fn recall_nodes(&self, ids: &[String], include_embedding: bool) -> Result<Vec<Value>, String> {
        let mut nodes: Vec<Value> =
            serde_json::from_value(self.call(json!({"operation":"get","ids":ids}))?)
                .map_err(|e| e.to_string())?;
        if !include_embedding {
            for node in &mut nodes {
                if let Some(metadata) = node.get_mut("metadata").and_then(Value::as_object_mut) {
                    metadata.remove("embedding");
                }
            }
        }
        Ok(nodes)
    }
    pub fn recall_hybrid(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
        bm25: Option<&poem_memory::memos_bm25::NodeSearcher>,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        if request.top_k > 10000 {
            return Err(t("cli.memosPolardbCube.recallLimitExceeded"));
        }
        poem_memory::memos_bound_retriever::BoundRetriever {
            graph: self,
            vectors: self,
            fulltext: self,
            working: self,
            bm25,
            lightweight_vectors: false,
        }
        .retrieve(request)
    }
    /// Searcher's keyword path after language-specific weighted term extraction.
    /// Query words are raw terms; quote them once before sending to tsquery.
    pub fn recall_keywords(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
        terms: &[String],
        reranker: Option<&crate::memos_reranker_factory::Reranker>,
    ) -> Result<Vec<(TextualMemoryItem, f64)>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        if request.top_k > 10000 {
            return Err(t("cli.memosPolardbCube.keywordLimitExceeded"));
        }
        if !matches!(
            request.memory_scope.as_str(),
            "All" | "LongTermMemory" | "UserMemory"
        ) || request.query_embedding.is_empty()
            || request.top_k == 0
        {
            return Ok(Vec::new());
        }
        let bound =
            self.context.runtime_config.project.legacy_extra["memoryGraph"]["config"]["user_name"]
                .as_str()
                .unwrap_or("");
        if bound.trim().is_empty() {
            return Err(t("cli.memosPolardbCube.keywordRequiresUserName"));
        }
        let terms = terms
            .iter()
            .filter(|term| !term.trim().is_empty())
            .map(|term| format!("'{}'", term.replace('\'', "''")))
            .collect::<Vec<_>>();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let scopes = if request.memory_scope == "All" {
            vec!["LongTermMemory", "UserMemory"]
        } else {
            vec![request.memory_scope.as_str()]
        };
        let mut hits = Vec::<Value>::new();
        for scope in scopes {
            // Upstream isolates keyword-query failures per memory scope.
            // Revalidate authorization first so revoked access cannot become empty success.
            crate::memory::validate_graph_scope_access(
                &self.context,
                &self.owner,
                &self.cube,
                false,
            )?;
            match self.call(json!({"operation":"search_by_fulltext","query_words":terms,
                "top_k":request.top_k,"memory_type":scope,"status":"activated",
                "filter":request.search_filter,"tsquery_config":"jiebaqry"}))
            {
                Ok(value) => hits.extend(
                    serde_json::from_value::<Vec<Value>>(value).map_err(|e| e.to_string())?,
                ),
                Err(error) => {
                    tracing::warn!(%error, %scope, "{}", t("cli.log.polardbKeywordSearchFailed"))
                }
            }
        }
        crate::memory::validate_graph_scope_access(&self.context, &self.owner, &self.cube, false)?;
        let mut ranked = poem_memory::memos_vector_recall::merge_hits(&hits)?;
        ranked.truncate(request.top_k);
        let ids = ranked
            .iter()
            .filter_map(|hit| hit["id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let nodes = self.recall_nodes(&ids, true)?;
        let mut nodes = nodes
            .into_iter()
            .filter_map(|node| node["id"].as_str().map(str::to_owned).map(|id| (id, node)))
            .collect::<std::collections::HashMap<_, _>>();
        let mut items = Vec::new();
        for hit in ranked {
            if let Some(mut node) = nodes.remove(hit["id"].as_str().unwrap()) {
                let metadata = node
                    .get_mut("metadata")
                    .and_then(Value::as_object_mut)
                    .ok_or(t("cli.memosPolardbCube.invalidKeywordMetadata"))?;
                let metadata = if metadata.get("metadata").is_some_and(Value::is_object) {
                    metadata
                        .get_mut("metadata")
                        .unwrap()
                        .as_object_mut()
                        .unwrap()
                } else {
                    metadata
                };
                metadata.insert("keyword_score".into(), hit["score"].clone());
                items.push(serde_json::from_value(node).map_err(|e| e.to_string())?);
            }
        }
        if let Some(reranker) = reranker {
            reranker.rerank(
                &request.query,
                &items,
                request.query_embedding.first().map(Vec::as_slice),
                request.top_k,
                request.search_filter.as_ref(),
            )
        } else {
            Ok(items.into_iter().map(|item| (item, 0.0)).collect())
        }
    }
    fn target_binding(&self) -> String {
        use sha2::{Digest, Sha256};
        let graph = &self.context.runtime_config.project.legacy_extra["memoryGraph"]["config"];
        format!(
            "{:x}",
            Sha256::digest(
                json!([
                    graph["host"],
                    graph["port"],
                    graph["db_name"],
                    graph["user_name"],
                    graph["embedding_dimension"],
                    self.owner,
                    self.cube
                ])
                .to_string()
                .as_bytes()
            )
        )
    }
    fn configured_slot(&self) -> Result<&'static str, String> {
        let config = registered_config(&self.context, &self.cube)?;
        if config.settings.user_id != self.owner {
            return Err(t("cli.memosPolardbCube.organizationOwnerChanged"));
        }
        if config.text_mem.to_value() == self.component {
            return Ok("text");
        }
        if config.pref_mem.to_value() == self.component {
            return Ok("preference");
        }
        Err(t("cli.memosPolardbCube.organizationComponentUnregistered"))
    }
    pub fn enqueue_organization(&self, ids: &[String], top_k: usize) -> Result<Value, String> {
        let tasks = self.organization_messages(ids, top_k)?;
        self.call(json!({"operation":"add_batch_with_outbox","nodes":[],"tasks":tasks}))?;
        self.flush_organization_outbox().map_err(|e| {
            t_with_params(
                "cli.memosPolardbCube.tasksPersistedPublicationPending",
                &[("error", e.as_str())],
            )
        })?;
        Ok(json!({"tasks":tasks}))
    }
    fn organization_messages(&self, ids: &[String], top_k: usize) -> Result<Vec<Value>, String> {
        if !self.context.allow_write {
            return Err(t("cli.memosPolardbCube.writesDisabled"));
        }
        if ids.is_empty()
            || ids.len() > 1000
            || ids.iter().any(|id| id.trim().is_empty())
            || !(1..=100).contains(&top_k)
        {
            return Err(t("cli.memosPolardbCube.invalidOrganizationBatch"));
        }
        let slot = self.configured_slot()?;
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let access = crate::memory::memory_access_context(&self.context, &session);
        if access.user_id.as_deref() != Some(self.owner.as_str()) {
            return Err(t("cli.memosPolardbCube.organizationCallerMismatch"));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut tasks = Vec::new();
        for id in ids.iter().filter(|id| seen.insert((*id).clone())) {
            let message: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(json!({
                "user_id":self.owner,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),"label":"polardb_organize",
                "content":json!({"cube_id":self.cube,"slot":slot,"id":id,"top_k":top_k,"target_binding":self.target_binding()}).to_string()
            })).map_err(|_| t("cli.memosPolardbCube.invalidOrganizationMessage"))?;
            tasks.push(
                serde_json::to_value(message)
                    .map_err(|_| t("cli.memosPolardbCube.cannotSerializeTask"))?,
            );
        }
        Ok(tasks)
    }
    fn flush_organization_outbox(&self) -> Result<usize, String> {
        if !self.context.allow_write {
            return Err(t("cli.memosPolardbCube.publicationWritesDisabled"));
        }
        let pending = self.call(json!({"operation":"pending_organization_tasks","limit":1000}))?;
        let mut count = 0;
        for payload in pending
            .as_array()
            .ok_or(t("cli.memosPolardbCube.invalidPendingTasks"))?
        {
            let message: poem_memory::memos_scheduler::ScheduleMessageItem =
                serde_json::from_value(payload.clone())
                    .map_err(|_| t("cli.memosPolardbCube.invalidPersistedTask"))?;
            let (request, backend) = bind_task(&self.context, &message)?;
            if request.cube_id != self.cube
                || backend.owner != self.owner
                || request.target_binding != self.target_binding()
            {
                return Err(t("cli.memosPolardbCube.persistedTaskTargetMismatch"));
            }
            let session = poem_protocol::SessionId::new(message.session_id.clone())
                .map_err(|e| e.to_string())?;
            crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
                self.context.clone(),
                session,
            )
            .enqueue(&message)
            .map_err(|e| {
                t_with_params(
                    "cli.memosPolardbCube.queuePublicationFailed",
                    &[("error", e.to_string().as_str())],
                )
            })?;
            self.call(json!({"operation":"acknowledge_organization_task","payload":payload}))?;
            count += 1;
        }
        Ok(count)
    }
    pub fn organize(&self, id: &str, top_k: usize) -> Result<Value, String> {
        let task = uuid::Uuid::new_v4().to_string();
        self.organize_with_task(id, top_k, &task).map_err(|error| {
            t_with_params(
                "cli.memosPolardbCube.organizationTaskFailed",
                &[("task_id", task.as_str()), ("error", error.as_str())],
            )
        })
    }
    pub fn organize_with_task(&self, id: &str, top_k: usize, task: &str) -> Result<Value, String> {
        if !self.context.allow_write {
            return Err(t("cli.memosPolardbCube.cubeWritesDisabled"));
        }
        if !(1..=100).contains(&top_k) {
            return Err(t("cli.memosPolardbCube.invalidOrganizationLimit"));
        }
        self.call(json!({"operation":"initialize_organization"}))?;
        let saved =
            self.call(json!({"operation":"organization_plan","task_id":task,"source":id}))?;
        if !saved.is_null() {
            return self.call(json!({"operation":"apply_organization","task_id":task,"source":id}));
        }
        let mut sources = self
            .call(json!({"operation":"get","ids":[id]}))?
            .as_array()
            .cloned()
            .ok_or(t("cli.memosPolardbCube.invalidSourceRecords"))?;
        let source = sources
            .first()
            .cloned()
            .ok_or(t("cli.memosPolardbCube.organizationSourceMissing"))?;
        let candidates = if source["metadata"]["embedding"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
        {
            let hits=self.call(json!({"operation":"search","embedding":source["metadata"]["embedding"],"top_k":top_k+1,"memory_type":source["metadata"]["memory_type"],"status":"activated"}))?;
            let ids = hits
                .as_array()
                .ok_or(t("cli.memosPolardbCube.invalidSearchRecords"))?
                .iter()
                .filter(|n| {
                    n["id"] != source["id"]
                        && n["metadata"]["memory_type"] == source["metadata"]["memory_type"]
                        && n["metadata"]["status"] == "activated"
                })
                .take(top_k)
                .map(|n| n["id"].clone())
                .collect::<Vec<_>>();
            self.call(json!({"operation":"get","ids":ids}))?
                .as_array()
                .cloned()
                .ok_or(t("cli.memosPolardbCube.invalidNeighborRecords"))?
        } else {
            let tags = source["metadata"]["tags"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            self.call(json!({"operation":"neighbors_by_tag","tags":tags,"exclude_ids":[id],"top_k":top_k,"memory_type":source["metadata"]["memory_type"],"include_embedding":true}))?
                .as_array().cloned().ok_or(t("cli.memosPolardbCube.invalidNeighborRecords"))?
        };
        sources.extend(candidates.iter().cloned());
        let source: TextualMemoryItem =
            serde_json::from_value(source).map_err(|_| t("cli.memosPolardbCube.invalidSource"))?;
        let nearest = Self::items(json!(candidates))?;
        let binding = crate::memos_reader_factory::bind(&self.context)?;
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let provider = crate::memos_reader_factory::provider(&binding, &session)?;
        let client = crate::memos_reader_factory::embedding_client(&binding)?;
        let identities = std::cell::RefCell::new(std::collections::BTreeMap::new());
        let embed = |text: &str| {
            let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
            let mut batch = client.embed(&[text.into()]).map_err(fail)?;
            if batch.vectors.len() != 1 {
                return Err(fail(t(
                    "cli.memosPolardbCube.organizationEmbeddingCountMismatch",
                )));
            }
            let vector = batch.vectors.remove(0);
            let key = json!([text, vector]).to_string();
            let identity =
                json!({"model":batch.model,"endpoint":batch.endpoint,"backup":batch.used_backup});
            if identities
                .borrow()
                .get(&key)
                .is_some_and(|old| old != &identity)
            {
                return Err(fail(t(
                    "cli.memosPolardbCube.organizationConflictingIdentity",
                )));
            }
            identities.borrow_mut().insert(key, identity);
            Ok(vector)
        };
        let mut result = poem_memory::memos_relation_detector::process_node_with_provider(
            &source,
            &nearest,
            &[],
            poem_memory::memos_relation_detector::RelationProcessingOptions {
                top_k,
                ..Default::default()
            },
            &*provider,
            &embed,
        )
        .map_err(|e| e.to_string())?;
        for node in result
            .inferred_nodes
            .iter_mut()
            .chain(result.aggregate_nodes.iter_mut())
        {
            bind_derived_embedding_identity(node, &identities.borrow())?;
        }
        let mut nodes = result
            .inferred_nodes
            .iter()
            .chain(result.aggregate_nodes.iter())
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| t("cli.memosPolardbCube.cannotSerializeDerivedNodes"))?;
        for node in &mut nodes {
            bind_metadata(&mut node["metadata"], &self.owner, &self.cube)?;
        }
        let mut edges = Vec::new();
        for relation in &result.relations {
            let label = match relation.relation_type.as_str() {
                "CAUSE" | "CONDITION" => "PARENT",
                "RELATE" | "CONFLICT" => "RELATE_TO",
                _ => continue,
            };
            edges.push(
                json!({"source":relation.source_id,"target":relation.target_id,"type":label}),
            );
        }
        for link in &result.sequence_links {
            if let (Some(source), Some(target)) = (link["from_id"].as_str(), link["to_id"].as_str())
            {
                edges.push(json!({"source":source,"target":target,"type":"FOLLOWS"}));
            }
        }
        self.call(json!({"operation":"reserve_organization","task_id":task,"source":id,"plan":{"sources":sources,"nodes":nodes,"edges":edges,"result":result}}))?;
        self.call(json!({"operation":"apply_organization","task_id":task,"source":id}))
    }
}
impl poem_memory::memos_structured_recall::StructuredGraphStore for PolarDbCubeBackend {
    fn ids_by_metadata(
        &self,
        filters: &Value,
        user_name: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<String>, String> {
        self.check_recall_tenant(user_name)?;
        serde_json::from_value(
            self.call(json!({"operation":"get_by_metadata","filters":filters,"status":status}))?,
        )
        .map_err(|e| e.to_string())
    }
    fn get_nodes(
        &self,
        ids: &[String],
        include_embedding: bool,
        user_name: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(user_name)?;
        self.recall_nodes(ids, include_embedding)
    }
}
impl poem_memory::memos_vector_recall::VectorRecallStore for PolarDbCubeBackend {
    fn search(
        &self,
        vector: &[f64],
        request: &poem_memory::memos_vector_recall::VectorRecallRequest,
        priority: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        self.check_recall_tenant(request.cube_name.as_deref())?;
        let filter = match (request.search_filter.as_ref(), priority) {
            (Some(filter), Some(priority)) => Some(json!({"and":[filter, priority]})),
            (Some(filter), None) => Some(filter.clone()),
            (None, Some(priority)) => Some(priority.clone()),
            (None, None) => None,
        };
        serde_json::from_value(self.call(json!({"operation":"search","embedding":vector,"top_k":request.top_k,"memory_type":request.memory_scope,"status":request.status,"filter":filter}))?).map_err(|e| e.to_string())
    }
    fn get_nodes(
        &self,
        ids: &[String],
        request: &poem_memory::memos_vector_recall::VectorRecallRequest,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        self.check_recall_tenant(request.cube_name.as_deref())?;
        self.recall_nodes(ids, request.include_embedding)
    }
}
impl poem_memory::memos_fulltext_recall::FulltextRecallStore for PolarDbCubeBackend {
    fn search(
        &self,
        request: &poem_memory::memos_fulltext_recall::FulltextRecallRequest,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        self.check_recall_tenant(request.cube_name.as_deref())?;
        let priority = request.search_priority.clone().unwrap_or_else(|| json!({}));
        serde_json::from_value(self.call(json!({"operation":"search_by_fulltext","query_words":request.query_words,"top_k":request.top_k,"memory_type":request.memory_scope,"status":request.status,"search_filter":priority,"filter":request.search_filter}))?).map_err(|e| e.to_string())
    }
    fn get_nodes(
        &self,
        ids: &[String],
        request: &poem_memory::memos_fulltext_recall::FulltextRecallRequest,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        self.check_recall_tenant(request.cube_name.as_deref())?;
        self.recall_nodes(ids, request.include_embedding)
    }
}
impl poem_memory::memos_bound_retriever::WorkingMemoryStore for PolarDbCubeBackend {
    fn working_memories(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        let mut items=Self::items(self.call(json!({"operation":"get_all","memory_type":"WorkingMemory","status":"activated","filter":request.search_filter}))?)?;
        if !request.include_embedding {
            for item in &mut items {
                if let Some(metadata) = item.metadata.as_object_mut() {
                    metadata.remove("embedding");
                }
            }
        }
        Ok(items)
    }
}
impl TextualMemoryBackend for PolarDbCubeBackend {
    fn initialize(&self) -> Result<(), String> {
        self.call(json!({"operation":"initialize"})).map(|_| ())
    }
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        Ok(
            Self::items(self.call(json!({"operation":"get","ids":[id]}))?)?
                .into_iter()
                .next(),
        )
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        Self::items(self.call(json!({"operation":"get_all"}))?)
    }
    fn delete(&self, ids: &[String]) -> Result<(), String> {
        self.call(json!({"operation":"delete_batch","ids":ids}))
            .map(|_| ())
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.add_with_ids(items).map(|_| ())
    }
    fn add_with_ids(&self, mut items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        if !self.context.allow_write {
            return Err(t("cli.memosPolardbCube.cubeWritesDisabled"));
        }
        for item in &mut items {
            item.to_dict_checked()?;
            bind_metadata(&mut item.metadata, &self.owner, &self.cube)?;
        }
        let plan = poem_memory::memos_tree_lifecycle::prepare_batch(
            &items,
            &chrono::Utc::now()
                .naive_utc()
                .format("%Y-%m-%dT%H:%M:%S%.6f")
                .to_string(),
        )?;
        if self.durable {
            let tasks = if self.reorganize && !plan.ids.is_empty() {
                self.organization_messages(&plan.ids, 8)?
            } else {
                Vec::new()
            };
            let mut request =
                json!({"operation":"add_batch_with_outbox","nodes":plan.nodes,"tasks":tasks});
            if self.cleanup_working {
                request["memory_type"] = json!("WorkingMemory");
                request["keep_latest"] = json!(self.keep);
            }
            self.call(request)?;
            if !tasks.is_empty() {
                self.flush_organization_outbox().map_err(|e| {
                    t_with_params(
                        "cli.memosPolardbCube.memoriesCommittedOutboxPending",
                        &[("error", e.as_str())],
                    )
                })?;
            }
        } else {
            self.call(json!({"operation":"add_batch_retaining","nodes":plan.nodes,"memory_type":"WorkingMemory","keep_latest":self.keep}))?;
        }
        if self.reorganize && !self.durable {
            for id in &plan.ids {
                self.organize(id, 8).map_err(|error| {
                    t_with_params(
                        "cli.memosPolardbCube.memoriesCommittedOrganizationIncomplete",
                        &[("error", error.as_str())],
                    )
                })?;
            }
        }
        Ok(plan.ids)
    }
    fn update(&self, id: &str, mut item: TextualMemoryItem) -> Result<(), String> {
        if id != item.id {
            return Err(t("cli.memosPolardbCube.updateIdMismatch"));
        }
        item.to_dict_checked()?;
        bind_metadata(&mut item.metadata, &self.owner, &self.cube)?;
        item.metadata["memory"] = json!(item.memory);
        let result = self.call(json!({"operation":"update","id":id,"fields":item.metadata}))?;
        if result["updated"] == true {
            Ok(())
        } else {
            Err(t("cli.memosPolardbCube.memoryNotFound"))
        }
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
        use poem_memory::{
            memos_graph_recall::RecallRequest,
            memos_search_paths::{MemoryPathBackend, SearchPath},
        };
        if !matches!(mode, "fast" | "fine") || top_k > 10000 {
            return Err(t("cli.memosPolardbCube.invalidSearchModeOrLimit"));
        }
        crate::memory::validate_graph_scope_access(&self.context, &self.owner, &self.cube, false)?;
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let fast_graph = self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memorySearchStrategy")
            .and_then(|value| value.get("fast_graph"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let goal = if mode == "fine" {
            let config = poem_config::memos_llm::LlmConfigFactory::parse(
                &self.context.runtime_config.project.legacy_extra["memoryRecallLlm"],
                &std::env::vars().collect(),
            )?;
            let model = crate::memos_llm_factory::ModelLlm::from_context(&self.context, config)?;
            poem_memory::memos_structured_recall::parse_fine_task(
                query,
                &search.context,
                &search.parser_conversation()?,
                |prompt| match model.generate_for_operation(
                    "memory_task_parse",
                    &json!([{"role":"user","content":prompt}]),
                    &Default::default(),
                )? {
                    poem_memory::memos_openai::Completion::Text(text) => Ok(text),
                    _ => Err(t("cli.memosPolardbCube.taskParserExpectedText")),
                },
            )
        } else {
            poem_memory::memos_structured_recall::parse_fast_task(
                query,
                &search.context,
                fast_graph,
            )
        };
        let mut query = query.to_owned();
        let base_texts =
            poem_memory::memos_structured_recall::task_embedding_texts(&mut query, &goal);
        let mut texts = crate::memos_structured_recall_runtime::tree_expansion_texts(
            &self.context,
            &query,
            mode,
            &goal,
        )?;
        let primary_vector_index = texts.len();
        texts.extend(base_texts);
        let vectors = if texts.is_empty() {
            Vec::new()
        } else {
            let binding = crate::memos_reader_factory::bind(&self.context)?;
            let batch = crate::memos_reader_factory::embedding_client(&binding)?.embed(&texts)?;
            if batch.vectors.len() != texts.len() {
                return Err(t("cli.memosPolardbCube.queryEmbeddingCountMismatch"));
            }
            batch.vectors
        };
        let request = RecallRequest {
            query,
            parsed_goal: serde_json::to_value(goal).map_err(|e| e.to_string())?,
            top_k,
            memory_scope: search.memory_type.clone().unwrap_or_else(|| "All".into()),
            query_embedding: vectors,
            search_filter: search.search_filter.clone(),
            search_priority: search.search_priority.clone(),
            user_name: None,
            id_filter: Some(json!(
                search
                    .info
                    .iter()
                    .filter(
                        |(key, value)| matches!(key.as_str(), "user_id" | "session_id")
                            && !value.is_null()
                    )
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect::<Map<_, _>>()
            )),
            use_fast_graph: fast_graph,
            include_embedding: true,
        };
        let reranker = if search.rerank == Some(false) {
            None
        } else {
            Some(crate::memos_reranker_factory::Reranker::from_config(
                &self.context,
                &poem_config::memos_reranker_config::RerankerConfigFactory::parse(
                    &self.context.runtime_config.project.legacy_extra["memoryReranker"],
                )?,
            )?)
        };
        let bm25_enabled = self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memorySearchStrategy")
            .and_then(|value| value.get("bm25"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let bm25 = bm25_enabled.then(poem_memory::memos_bm25::NodeSearcher::default);
        struct Backend<'a> {
            cube: &'a PolarDbCubeBackend,
            request: &'a RecallRequest,
            reranker: Option<&'a crate::memos_reranker_factory::Reranker>,
            bm25: Option<&'a poem_memory::memos_bm25::NodeSearcher>,
            primary_vector_index: usize,
        }
        impl MemoryPathBackend for Backend<'_> {
            fn recall(&self, scope: &str, top_k: usize) -> Result<Vec<TextualMemoryItem>, String> {
                let mut request = self.request.clone();
                request.memory_scope = scope.into();
                request.top_k = top_k;
                self.cube.recall_hybrid(&request, self.bm25)
            }
            fn rerank(
                &self,
                items: Vec<TextualMemoryItem>,
                top_k: usize,
            ) -> Result<Vec<(TextualMemoryItem, f64)>, String> {
                self.reranker
                    .ok_or(t("cli.memosPolardbCube.rerankerDisabled"))?
                    .rerank(
                        &self.request.query,
                        &items,
                        self.request
                            .query_embedding
                            .get(self.primary_vector_index)
                            .map(Vec::as_slice),
                        top_k,
                        self.request.search_filter.as_ref(),
                    )
            }
            fn summary_edges(&self, id: &str) -> Result<Vec<Value>, String> {
                let edges: Vec<Value> = serde_json::from_value(
                    self.cube
                        .call(json!({"operation":"get_edges","source":id,"edge_type":"SUMMARY"}))?,
                )
                .map_err(|e| e.to_string())?;
                Ok(edges
                    .into_iter()
                    .map(|edge| json!({"to":edge["target"]}))
                    .collect())
            }
        }
        let backend = Backend {
            cube: self,
            request: &request,
            reranker: reranker.as_ref(),
            bm25: bm25.as_ref(),
            primary_vector_index,
        };
        let fulltext = self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memorySearchStrategy")
            .and_then(|value| value.get("fulltext"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let terms = if fulltext {
            poem_memory::memos_keyword_terms::extract(&request.query)
        } else {
            Vec::new()
        };
        let options = search.path_options(top_k, fulltext);
        let items =
            poem_memory::memos_search_paths::retrieve(&options, &json!({}), |path, quota, _| {
                if path == SearchPath::Internet {
                    return crate::memos_internet_runtime::retrieve_tree_path(
                        &self.context,
                        &request,
                        quota,
                        search,
                        mode,
                        reranker.as_ref(),
                        request
                            .query_embedding
                            .get(primary_vector_index)
                            .map(Vec::as_slice),
                    );
                }
                if path == SearchPath::Keyword {
                    let mut keyword_request = request.clone();
                    keyword_request.top_k = quota;
                    keyword_request.query_embedding = request
                        .query_embedding
                        .get(primary_vector_index)
                        .cloned()
                        .into_iter()
                        .collect();
                    return self.recall_keywords(&keyword_request, &terms, reranker.as_ref());
                }
                poem_memory::memos_search_paths::execute_memory_path(
                    &backend,
                    path,
                    request.memory_scope.as_str(),
                    quota,
                    search.rerank.unwrap_or(true),
                )
            })?;
        let mut items = poem_memory::memos_search_finalize::finalize(
            items,
            &options,
            search.dedup.unwrap_or(true),
            false,
        )?;
        if self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memorySearchIncludeEmbedding")
            .and_then(Value::as_bool)
            != Some(true)
        {
            for item in &mut items {
                if let Some(metadata) = item.metadata.as_object_mut() {
                    metadata.remove("embedding");
                }
            }
        }
        Ok(items)
    }
    fn export_snapshot(&self) -> Result<Value, String> {
        self.call(json!({"operation":"export"}))
    }
    fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
        self.call(json!({"operation":"import","data":snapshot}))
            .map(|_| ())
    }
    fn get_memory(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &Map<String, Value>,
        max_workers: usize,
    ) -> Result<CubeExtraction, String> {
        if !matches!(msg_type, "conversation" | "chat") || !(1..=32).contains(&max_workers) {
            return Err(t("cli.memosPolardbCube.invalidExtractionInput"));
        }
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let mut info = Value::Object(info.clone());
        bind_metadata(&mut info, &self.owner, &self.cube)?;
        if info
            .get("session_id")
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(session.as_str()))
        {
            return Err(t("cli.memosPolardbCube.extractionSessionMismatch"));
        }
        info["session_id"] = json!(session);
        let mode = match info
            .as_object_mut()
            .unwrap()
            .remove("extraction_mode")
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
        {
            None | Some("fine") => crate::memos_reader_factory::ChatReadMode::Fine,
            Some("fast") => crate::memos_reader_factory::ChatReadMode::Fast,
            _ => return Err(t("cli.memosPolardbCube.extractionModeInvalid")),
        };
        let mut context = self.context.clone();
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), self.reader.clone());
        let binding = crate::memos_reader_factory::bind(&context)?;
        let client = crate::memos_reader_factory::embedding_client(&binding)?;
        let embed = |text: &str| {
            let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
            let mut batch = client.embed(&[text.into()]).map_err(fail)?;
            if batch.vectors.len() != 1 {
                return Err(fail(t(
                    "cli.memosPolardbCube.extractionEmbeddingCountMismatch",
                )));
            }
            let identity = json!({"model":batch.model,"endpoint":batch.endpoint,"used_backup":batch.used_backup});
            Ok((batch.vectors.remove(0), Some(identity)))
        };
        let mut report = CubeExtraction::default();
        for (index, conversation) in conversations.iter().enumerate() {
            match crate::memos_reader_factory::read_chat_scene_with_embedding(
                &binding,
                &session,
                &json!([conversation]),
                &info,
                None,
                mode,
                None,
                None,
                &embed,
            ) {
                Ok(groups) => report.memories.extend(groups.into_iter().flatten()),
                Err(error) => report
                    .failures
                    .push(json!({"conversation_index":index,"error":error})),
            }
        }
        Ok(report)
    }
}
fn optimization_partitions(sources: &[Value]) -> Result<Vec<Vec<String>>, String> {
    let mut spaces = std::collections::BTreeMap::<String, Vec<TextualMemoryItem>>::new();
    for source in sources {
        let node: TextualMemoryItem = serde_json::from_value(source.clone())
            .map_err(|_| t("cli.memosPolardbCube.invalidCandidateRecord"))?;
        let key = json!([
            node.metadata["embedding_model"],
            node.metadata["embedding_version"],
            node.metadata["embedding_endpoint"],
            node.metadata["embedding"].as_array().map(Vec::len),
            node.metadata["project_id"],
            node.metadata["manager_user_id"]
        ])
        .to_string();
        spaces.entry(key).or_default().push(node);
    }
    let mut groups = Vec::new();
    for nodes in spaces.into_values().filter(|v| v.len() >= 20) {
        for group in poem_memory::memos_partition::partition_default(&nodes)? {
            groups.push(group.into_iter().map(|node| node.id).collect());
        }
    }
    Ok(groups)
}
pub fn execute_optimization(
    context: &CliContext,
    cube: &str,
    slot: &str,
    kind: &str,
    limit: usize,
    task: Option<&str>,
    queued: bool,
) -> Result<Value, String> {
    let config = registered_config(context, cube)?;
    let session = crate::memory::current_memory_session_id(context).map_err(|e| e.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    if access.user_id.as_deref() != Some(config.settings.user_id.as_str()) {
        return Err(t("cli.memosPolardbCube.optimizerCubeOwnerMismatch"));
    }
    let component = match slot {
        "text" => &config.text_mem,
        "preference" => &config.pref_mem,
        _ => return Err(t("cli.memosPolardbCube.invalidOptimizerSlot")),
    };
    if !matches!(component.backend.as_str(), "tree_text" | "simple_tree_text") {
        return Err(t("cli.memosPolardbCube.optimizerRequiresTree"));
    }
    let backend = PolarDbCubeBackend::new(context, component, &config.settings.user_id, cube)?;
    if queued {
        backend.enqueue_optimization(kind, limit, task)
    } else {
        backend.optimize(kind, limit, task)
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OrganizationTask {
    cube_id: String,
    slot: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    top_k: usize,
    #[serde(default)]
    memory_type: Option<String>,
    #[serde(default)]
    candidate_limit: Option<usize>,
    target_binding: String,
}

fn registered_config(
    context: &CliContext,
    cube: &str,
) -> Result<poem_config::memos_cube_config::GeneralMemCubeConfig, String> {
    let value = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(|v| v.get(cube))
        .ok_or(t("cli.memosPolardbCube.notOperatorRegistered"))?;
    let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
        value,
        &std::env::vars().collect(),
        &context.workspace_root,
    )?;
    if config.settings.cube_id != cube {
        return Err(t("cli.memosPolardbCube.registeredCubeIdMismatch"));
    }
    Ok(config)
}
fn bind_task(
    context: &CliContext,
    message: &poem_memory::memos_scheduler::ScheduleMessageItem,
) -> Result<(OrganizationTask, PolarDbCubeBackend), String> {
    message.validate()?;
    if !context.allow_write
        || !matches!(
            message.label.as_str(),
            "polardb_organize" | "polardb_optimize"
        )
        || message.content.len() > 65536
    {
        return Err(t("cli.memosPolardbCube.invalidOrDisabledOrganizationTask"));
    }
    let request: OrganizationTask = serde_json::from_str(&message.content)
        .map_err(|_| t("cli.memosPolardbCube.invalidOrganizationPayload"))?;
    if if message.label == "polardb_optimize" {
        !request.id.is_empty()
            || request.top_k != 0
            || !matches!(
                request.memory_type.as_deref(),
                Some("LongTermMemory" | "UserMemory")
            )
            || !request
                .candidate_limit
                .is_some_and(|n| (20..=10000).contains(&n))
    } else {
        request.id.trim().is_empty()
            || !(1..=100).contains(&request.top_k)
            || request.memory_type.is_some()
            || request.candidate_limit.is_some()
    } {
        return Err(t("cli.memosPolardbCube.invalidSourceOrTopK"));
    }
    let session =
        poem_protocol::SessionId::new(message.session_id.clone()).map_err(|e| e.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    if access.user_id.as_deref() != Some(message.user_id.as_str())
        || access.workspace_id != message.mem_cube_id
    {
        return Err(t("cli.memosPolardbCube.taskPrincipalWorkspaceMismatch"));
    }
    let config = registered_config(context, &request.cube_id)?;
    if config.settings.user_id != message.user_id {
        return Err(t("cli.memosPolardbCube.taskCubeOwnerMismatch"));
    }
    let component = match request.slot.as_str() {
        "text" => &config.text_mem,
        "preference" => &config.pref_mem,
        _ => return Err(t("cli.memosPolardbCube.invalidOrganizationSlot")),
    };
    if !matches!(component.backend.as_str(), "tree_text" | "simple_tree_text") {
        return Err(t("cli.memosPolardbCube.organizationRequiresTree"));
    }
    let mut execution = context.clone();
    execution
        .config
        .insert("currentSessionId".into(), message.session_id.clone());
    let backend = PolarDbCubeBackend::new(
        &execution,
        component,
        &config.settings.user_id,
        &request.cube_id,
    )?;
    if backend.target_binding() != request.target_binding {
        return Err(t("cli.memosPolardbCube.queuedTargetChanged"));
    }
    Ok((request, backend))
}
pub fn handle_organization_tasks(
    context: &CliContext,
    messages: &[poem_memory::memos_scheduler::ScheduleMessageItem],
) -> Result<Value, String> {
    let bound = messages
        .iter()
        .map(|m| bind_task(context, m))
        .collect::<Result<Vec<_>, _>>()?;
    let mut results = Vec::new();
    for (message, (request, backend)) in messages.iter().zip(bound) {
        let result = if message.label == "polardb_optimize" {
            backend.optimize(
                request
                    .memory_type
                    .as_deref()
                    .ok_or(t("cli.memosPolardbCube.optimizerMemoryTypeMissing"))?,
                request
                    .candidate_limit
                    .ok_or(t("cli.memosPolardbCube.optimizerLimitMissing"))?,
                Some(&message.item_id),
            )?
        } else {
            backend.organize_with_task(&request.id, request.top_k, &message.item_id)?
        };
        results.push(json!({"task_id":message.item_id,"result":result}));
    }
    Ok(json!(results))
}
pub struct OrganizationHandler(pub CliContext);
impl poem_memory::memos_dispatcher::MessageHandler for OrganizationHandler {
    fn handle(
        &self,
        messages: &[poem_memory::memos_scheduler::ScheduleMessageItem],
    ) -> Result<Value, String> {
        handle_organization_tasks(&self.0, messages)
    }
    fn cancelled_tasks(
        &self,
        messages: &[poem_memory::memos_scheduler::ScheduleMessageItem],
    ) -> Result<Vec<String>, String> {
        let mut cancelled = Vec::new();
        for message in messages {
            let (request, backend) = bind_task(&self.0, message)?;
            if message.label == "polardb_optimize" {
                if backend
                    .call(json!({"operation":"optimization_record","task_id":message.item_id}))?["status"]
                    == "cancelled"
                {
                    cancelled.push(message.item_id.clone());
                }
                continue;
            }
            if backend.call(json!({"operation":"organization_cancelled","task_id":message.item_id,"source":request.id}))?==true {
                cancelled.push(message.item_id.clone());
            }
        }
        Ok(cancelled)
    }
}
pub(crate) fn fence_scheduler_cancellation(
    context: &CliContext,
    message: &poem_memory::memos_scheduler::ScheduleMessageItem,
) -> Result<(), String> {
    let (request, backend) = bind_task(context, message)?;
    if message.label == "polardb_optimize" {
        let result = backend.call(json!({"operation":"cancel_optimization","task_id":message.item_id,"memory_type":request.memory_type}))?;
        return if result["cancelled"] == true {
            Ok(())
        } else {
            Err(t("cli.memosPolardbCube.optimizerAlreadyCompleted"))
        };
    }
    let result = backend.call(
        json!({"operation":"cancel_organization","task_id":message.item_id,"source":request.id}),
    )?;
    if result["cancelled"] != true {
        return Err(t("cli.memosPolardbCube.organizationAlreadyCommitted"));
    }
    Ok(())
}
pub fn flush_configured_organization_outboxes(context: &CliContext) -> Result<usize, String> {
    if !context.allow_write {
        return Err(t("cli.memosPolardbCube.publicationWritesDisabled"));
    }
    let Some(cubes) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(Value::as_object)
    else {
        return Ok(0);
    };
    let session = crate::memory::current_memory_session_id(context).map_err(|e| e.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    let mut count = 0;
    for id in cubes.keys() {
        let config = registered_config(context, id)?;
        if access.user_id.as_deref() != Some(config.settings.user_id.as_str()) {
            continue;
        }
        for component in [&config.text_mem, &config.pref_mem] {
            if component
                .tree
                .as_ref()
                .is_some_and(|t| matches!(&t.graph_db, GraphDBConfigFactory::PolarDB(_)))
            {
                count += PolarDbCubeBackend::new(context, component, &config.settings.user_id, id)?
                    .flush_organization_outbox()?;
            }
        }
    }
    Ok(count)
}
pub fn enqueue_periodic_optimization(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    settings: &poem_config::memory_scheduler::MemorySchedulerSettings,
    now: i64,
) -> Result<bool, crate::CliError> {
    enqueue_periodic_optimization_with_registration(
        context,
        session,
        settings,
        now,
        |backend, task, kind| backend.register_optimization_task(task, kind),
    )
}
fn enqueue_periodic_optimization_with_registration(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    settings: &poem_config::memory_scheduler::MemorySchedulerSettings,
    now: i64,
    register: impl Fn(&PolarDbCubeBackend, &str, &str) -> Result<(), String>,
) -> Result<bool, crate::CliError> {
    let failure = |reason: String| crate::CliError::Config { reason };
    if !context.allow_write
        || !settings.enabled
        || !settings.graph_optimization
        || settings.graph_optimization_target != "polardb"
        || crate::memory::memory_mode(context)? != "memos"
    {
        return Ok(false);
    }
    let cubes = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(Value::as_object)
        .ok_or_else(|| failure(t("cli.memosPolardbCube.periodicRequiresCubes")))?;
    let access = crate::memory::memory_access_context(context, session);
    let preflight_access = access.clone();
    let preflight_path = crate::memory::persistent_memory_database_path(context);
    let interval = i64::try_from(settings.graph_optimization_interval)
        .map_err(|_| failure(t("cli.memosPolardbCube.invalidOptimizationInterval")))?;
    if !crate::memory::run_memory_async(
        async move {
            if let Some(parent) = preflight_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(preflight_path).await?;
            store
                .structure_optimization_due(
                    &preflight_access,
                    &preflight_access.workspace_id,
                    now,
                    interval,
                )
                .await
        },
        context.timeout,
    )? {
        return Ok(false);
    }
    let mut execution = context.clone();
    execution
        .config
        .insert("currentSessionId".into(), session.as_str().into());
    let mut tasks = Vec::new();
    for (id, value) in cubes {
        if value["user_id"].as_str() != access.user_id.as_deref() {
            continue;
        }
        for (slot, field) in [("text", "text_mem"), ("preference", "pref_mem")] {
            if value[field]["config"]["graph_db"]["backend"] != "polardb" {
                continue;
            }
            let config = registered_config(&execution, id).map_err(failure)?;
            let component = if slot == "text" {
                &config.text_mem
            } else {
                &config.pref_mem
            };
            if !matches!(component.backend.as_str(), "tree_text" | "simple_tree_text") {
                return Err(failure(t("cli.memosPolardbCube.optimizerRequiresTree")));
            }
            let backend =
                PolarDbCubeBackend::new(&execution, component, &config.settings.user_id, id)
                    .map_err(failure)?;
            for kind in ["LongTermMemory", "UserMemory"] {
                let message: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(json!({
                    "user_id":access.user_id,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),
                    "label":"polardb_optimize","content":json!({"cube_id":id,"slot":slot,"memory_type":kind,"candidate_limit":10000,"target_binding":backend.target_binding()}).to_string(),
                    "info":{"trigger_source":"Periodic"}
                })).map_err(|e| failure(e.to_string()))?;
                tasks.push(serde_json::to_value(message).map_err(|e| failure(e.to_string()))?);
            }
        }
    }
    if tasks.is_empty() {
        return Ok(false);
    }
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    let interval = i64::try_from(settings.graph_optimization_interval)
        .map_err(|_| failure(t("cli.memosPolardbCube.invalidOptimizationInterval")))?;
    let prepare_access = access.clone();
    let prepare_cube = cube.clone();
    let prepare_path = path.clone();
    let prepared = crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(prepare_path).await?;
            store
                .prepare_due_polardb_optimization(
                    &prepare_access,
                    &prepare_cube,
                    now,
                    interval,
                    &tasks,
                )
                .await
        },
        context.timeout,
    )?;
    let Some(tasks) = prepared else {
        return Ok(false);
    };
    // Rebind the winning durable payload, not this process's discarded proposal.
    for task in &tasks {
        let message = serde_json::from_value(task.clone())
            .map_err(|e: serde_json::Error| failure(e.to_string()))?;
        let (request, backend) = bind_task(&execution, &message).map_err(failure)?;
        register(
            &backend,
            &message.item_id,
            request
                .memory_type
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosPolardbCube.optimizerTypeMissing")))?,
        )
        .map_err(failure)?;
    }
    crate::memory::run_memory_async(
        async move {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store
                .commit_prepared_polardb_optimization(&access, &cube, now, &tasks)
                .await
        },
        context.timeout,
    )
}
#[cfg(test)]
mod tests {
    #[test]
    fn derived_embedding_provenance_is_bound_to_exact_text_and_vector() {
        let mut node = TextualMemoryItem::new("derived fact");
        node.metadata["embedding"] = json!([1.0, 0.0]);
        node.metadata["embedding_model"] = json!("stale-model");
        let identities = std::collections::BTreeMap::from([
            (
                json!(["derived fact", [1.0, 0.0]]).to_string(),
                json!({"model":"actual-backup","endpoint":"http://backup","backup":true}),
            ),
            (
                json!(["derived fact", [0.0, 1.0]]).to_string(),
                json!({"model":"other","endpoint":"http://other","backup":false}),
            ),
        ]);
        bind_derived_embedding_identity(&mut node, &identities).unwrap();
        assert_eq!(node.metadata["embedding_model"], "actual-backup");
        assert_eq!(node.metadata["embedding_endpoint"], "http://backup");
        assert_eq!(node.metadata["embedding_used_backup"], true);
        node.memory = "different fact".into();
        assert!(bind_derived_embedding_identity(&mut node, &identities).is_err());
    }
    #[test]
    fn periodic_optimizer_persists_pairs_without_connecting_to_age() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.config.insert("userId".into(), "alice".into());
        context.runtime_config.project.sandbox = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let model = json!({"backend":"ollama","config":{"model_name_or_path":"fixture-model"}});
        let raw = json!({"user_id":"alice","cube_id":"cube","text_mem":{"backend":"tree_text","config":{
            "extractor_llm":model,"dispatcher_llm":model,"embedder":{"backend":"ollama","config":{"model_name_or_path":"fixture-embed","embedding_dims":1024}},
            "graph_db":{"backend":"polardb","config":{"host":"127.0.0.1","port":9,"user":"fixture","password":"fixture","db_name":"fixture","user_name":"tenant","use_multi_db":false,"auto_create":false,"embedding_dimension":1024}}
        }}});
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":raw}));
        let session = poem_protocol::SessionId::new("periodic-polardb").unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        let setup_access = access.clone();
        let setup_path = path.clone();
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = setup_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_access).await?;
                store
                    .create_memos_cube(&setup_access, &setup_access.workspace_id, "workspace", None)
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(&json!({"enabled":true,"graph_optimization":true,"graph_optimization_target":"polardb","graph_optimization_interval":100})).unwrap();
        let mut readonly = context.clone();
        readonly.allow_write = false;
        assert!(
            !crate::memos_structure_runtime::enqueue_periodic_optimization(
                &readonly, &session, &settings, 100
            )
            .unwrap()
        );
        let register = |_: &PolarDbCubeBackend, _: &str, _: &str| Ok(());
        let first_ids = std::cell::RefCell::new(Vec::new());
        assert!(
            enqueue_periodic_optimization_with_registration(
                &context,
                &session,
                &settings,
                100,
                |_, id, _| {
                    first_ids.borrow_mut().push(id.to_owned());
                    if first_ids.borrow().len() == 2 {
                        Err("graph registration interrupted after first task".into())
                    } else {
                        Ok(())
                    }
                }
            )
            .is_err()
        );
        let check_path = path.clone();
        let check_access = access.clone();
        let before_publish = crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(check_path).await?;
                store
                    .claim_scheduler_tasks(
                        &check_access,
                        "alice",
                        &check_access.workspace_id,
                        "early-lease",
                        100,
                        30,
                        10,
                    )
                    .await
            },
            context.timeout,
        )
        .unwrap();
        assert!(before_publish.is_empty());
        // After a partial remote registration, reopen the database and reuse
        // both durable IDs instead of creating orphan graph registrations.
        let replay_ids = std::cell::RefCell::new(Vec::new());
        assert!(
            enqueue_periodic_optimization_with_registration(
                &context,
                &session,
                &settings,
                100,
                |_, id, _| {
                    replay_ids.borrow_mut().push(id.to_owned());
                    Ok(())
                }
            )
            .unwrap()
        );
        assert_eq!(*first_ids.borrow(), *replay_ids.borrow());
        assert!(
            !enqueue_periodic_optimization_with_registration(
                &context, &session, &settings, 100, register
            )
            .unwrap()
        );
        assert!(
            !enqueue_periodic_optimization_with_registration(
                &context, &session, &settings, 201, register
            )
            .unwrap()
        );
        let tasks = crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store
                    .claim_scheduler_tasks(
                        &access,
                        "alice",
                        &access.workspace_id,
                        "test-lease",
                        201,
                        30,
                        10,
                    )
                    .await
            },
            context.timeout,
        )
        .unwrap();
        assert_eq!(tasks.len(), 2);
        for task in tasks {
            let message = serde_json::from_value(task).unwrap();
            let (request, _) = bind_task(&context, &message).unwrap();
            assert!(matches!(
                request.memory_type.as_deref(),
                Some("LongTermMemory" | "UserMemory")
            ));
            assert_eq!(request.candidate_limit, Some(10000));
        }
    }
    #[test]
    fn optimizer_partitions_keep_small_incompatible_spaces_separate() {
        let mut sources = Vec::new();
        for model in ["a", "b"] {
            for i in 0..19 {
                let id = uuid::Uuid::from_u128(if model == "a" { i + 1 } else { i + 101 });
                sources.push(json!({"id":id.to_string(),"memory":"fact","metadata":{"embedding":[1.0,0.0],"embedding_model":model,"embedding_endpoint":"http://fixture","memory_type":"LongTermMemory","status":"activated"}}));
            }
        }
        assert!(optimization_partitions(&sources).unwrap().is_empty());
        assert!(optimization_partitions(&[]).unwrap().is_empty());
        assert!(optimization_partitions(&[json!("invalid")]).is_err());
    }
    use super::*;
    #[test]
    fn cube_factory_binds_polardb_without_connecting_and_readonly_add_is_rejected() {
        let model = json!({"backend":"ollama","config":{"model_name_or_path":"fixture-model"}});
        let raw = json!({"user_id":"alice","cube_id":"cube","text_mem":{"backend":"tree_text","config":{
            "extractor_llm":model,"dispatcher_llm":model,"embedder":{"backend":"ollama","config":{"model_name_or_path":"fixture-embed","embedding_dims":1024}},
            "graph_db":{"backend":"polardb","config":{"host":"127.0.0.1","port":9,"user":"fixture","password":"fixture","db_name":"fixture","user_name":"tenant","use_multi_db":false,"auto_create":false,"embedding_dimension":1024}}
        }}});
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path());
        context.allow_write = false;
        context.config.insert("userId".into(), "alice".into());
        let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
            &raw,
            &std::env::vars().collect(),
            &context.workspace_root,
        )
        .unwrap();
        let backend = PolarDbCubeBackend::new(&context, &config.text_mem, "alice", "cube").unwrap();
        assert_eq!(
            backend.context.runtime_config.project.legacy_extra["memoryGraph"]["backend"],
            "polardb"
        );
        assert_eq!(
            backend.context.runtime_config.project.legacy_extra["memoryCubeScope"],
            json!({"user_id":"alice","mem_cube_id":"cube"})
        );
        let mut foreign_reader = backend.context.clone();
        foreign_reader
            .config
            .insert("userId".into(), "mallory".into());
        assert!(
            crate::memos_polardb_runtime::execute(
                &foreign_reader,
                r#"{"operation":"get","ids":[]}"#
            )
            .unwrap_err()
            .contains("current principal")
        );
        foreign_reader.allow_write = true;
        assert!(
            crate::memos_polardb_runtime::execute(&foreign_reader, r#"{"operation":"clear"}"#)
                .unwrap_err()
                .contains("current principal")
        );
        assert!(
            backend
                .add(vec![TextualMemoryItem::new("memory")])
                .unwrap_err()
                .contains("writes disabled")
        );
        assert!(crate::memos_cube_runtime::from_config(&context, config).is_ok());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":raw}));
        let config = registered_config(&context, "cube").unwrap();
        let optimize_request = json!({"operation":"optimize","cube_id":"cube","slot":"text","memory_type":"LongTermMemory","candidate_limit":100});
        assert!(crate::memos_polardb_runtime::handles_cube_request(
            &context,
            &optimize_request.to_string()
        ));
        let mut foreign_request = optimize_request.clone();
        foreign_request["cube_id"] = json!("unregistered");
        assert!(!crate::memos_polardb_runtime::handles_cube_request(
            &context,
            &foreign_request.to_string()
        ));
        let backend = PolarDbCubeBackend::new(&context, &config.text_mem, "alice", "cube").unwrap();
        let tasks = backend
            .organization_messages(&["a".into(), "a".into()], 8)
            .unwrap();
        assert_eq!(tasks.len(), 1);
        let message: poem_memory::memos_scheduler::ScheduleMessageItem =
            serde_json::from_value(tasks[0].clone()).unwrap();
        let (request, _) = bind_task(&context, &message).unwrap();
        assert_eq!(request.id, "a");
        assert_eq!(request.slot, "text");
        let mut optimizer = message.clone();
        optimizer.label = "polardb_optimize".into();
        let mut optimization_payload = json!({"cube_id":"cube","slot":"text","memory_type":"LongTermMemory","candidate_limit":100,"target_binding":backend.target_binding()});
        optimizer.content = optimization_payload.to_string();
        assert!(bind_task(&context, &optimizer).is_ok());
        optimization_payload["candidate_limit"] = json!(19);
        optimizer.content = optimization_payload.to_string();
        assert!(bind_task(&context, &optimizer).is_err());
        let queued = json!({"operation":"enqueue_optimize","cube_id":"cube","slot":"text","memory_type":"LongTermMemory","candidate_limit":100});
        assert!(crate::memos_polardb_runtime::handles_cube_request(
            &context,
            &queued.to_string()
        ));
        let mut readonly = context.clone();
        readonly.allow_write = false;
        assert!(
            crate::memos_polardb_runtime::execute(&readonly, &queued.to_string())
                .unwrap_err()
                .contains("writes disabled")
        );
        let mut changed = message.clone();
        let mut payload: Value = serde_json::from_str(&changed.content).unwrap();
        payload["target_binding"] = json!("wrong-target");
        changed.content = payload.to_string();
        assert!(bind_task(&context, &changed).is_err());
        let mut foreign = context.clone();
        foreign.config.insert("userId".into(), "mallory".into());
        assert!(bind_task(&foreign, &message).is_err());
        for mode in ["async", "durable"] {
            let mut altered =
                context.runtime_config.project.legacy_extra["memoryCubes"]["cube"].clone();
            altered["text_mem"]["config"]["mode"] = json!(mode);
            let config =
                poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
                    &altered,
                    &std::env::vars().collect(),
                    &context.workspace_root,
                )
                .unwrap();
            let backend =
                PolarDbCubeBackend::new(&context, &config.text_mem, "alice", "cube").unwrap();
            assert!(backend.optimize("WorkingMemory", 100, None).is_err());
            assert!(backend.optimize("LongTermMemory", 0, None).is_err());
            assert!(backend.durable);
            assert_eq!(backend.cleanup_working, mode != "async");
        }
    }
    #[test]
    fn cube_scope_binds_missing_fields_but_rejects_foreign_owner() {
        let mut metadata = json!({"user_id":null,"custom":1});
        bind_metadata(&mut metadata, "u", "c").unwrap();
        assert_eq!(
            metadata,
            json!({"user_id":"u","mem_cube_id":"c","custom":1})
        );
        assert!(bind_metadata(&mut json!({"user_id":"foreign"}), "u", "c").is_err());
        assert!(bind_metadata(&mut json!({"mem_cube_id":"foreign"}), "u", "c").is_err());
        assert!(bind_metadata(&mut Value::Null, "u", "c").is_err());
    }
}
