//! Structured recall backed by fresh authorized canonical SQLite records.
use crate::CliContext;
use poem_i18n::t;
use poem_memory::memos_structured_recall::StructuredGraphStore;
use poem_protocol::SessionId;
use serde_json::{Value, json};

pub struct CanonicalGraphStore {
    context: CliContext,
    session: SessionId,
}

/// Explicit HTTP Neo4j logical-tenant read binding; no Bolt endpoint guessing.
pub struct Neo4jGraphStore {
    graph: poem_api::memos_neo4j::TenantGraph,
    cube_scope: Option<(String, String)>,
    allowed_ids: Option<std::collections::HashSet<String>>,
}
/// Owns the providers and BM25 cache used by one logical Neo4j tenant.
pub struct Neo4jRecallRuntime {
    store: Neo4jGraphStore,
    bm25: Option<poem_memory::memos_bm25::NodeSearcher>,
    expansion: Option<QueryExpansion>,
    internet: Option<crate::memos_internet_runtime::InternetRetriever>,
    manual_close_internet: bool,
}
struct QueryExpansion {
    model: crate::memos_llm_factory::ModelLlm,
    embedder: crate::memos_embedding_runtime::ConfiguredEmbedding,
    mode: String,
    dimensions: usize,
}
/// Shared Searcher COT prompt execution for persistent tree backends.
/// A simple/failed decomposition adds no extra embedding requests.
pub(crate) fn tree_expansion_texts(
    context: &CliContext,
    query: &str,
    mode: &str,
    goal: &poem_memory::memos_structured_recall::ParsedTaskGoal,
) -> Result<Vec<String>, String> {
    let enabled = context
        .runtime_config
        .project
        .legacy_extra
        .get("memorySearchStrategy")
        .and_then(|value| value.get("cot"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !enabled {
        return Ok(Vec::new());
    }
    let config = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryRecallLlm")
        .ok_or_else(|| t("cli.memosStructuredRecall.treeCotDispatcherMissing"))?;
    let config =
        poem_config::memos_llm::LlmConfigFactory::parse(config, &std::env::vars().collect())?;
    let model = crate::memos_llm_factory::ModelLlm::from_context(context, config)?;
    let questions = poem_memory::memos_cot::expand(query, mode, &goal.context, 3, |prompt| {
        let overrides = poem_memory::memos_openai::Overrides {
            temperature: Some(0.0),
            top_p: Some(1.0),
            ..Default::default()
        };
        match model.generate_for_operation(
            "memory_query_expand",
            &json!([{"role":"user","content":prompt}]),
            &overrides,
        )? {
            poem_memory::memos_openai::Completion::Text(text) => Ok(text),
            _ => Err(t("cli.memosStructuredRecall.treeCotExpectedText")),
        }
    });
    Ok(if questions.len() > 1 {
        questions
    } else {
        Vec::new()
    })
}
impl QueryExpansion {
    fn vectors(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
    ) -> Result<Vec<Vec<f64>>, String> {
        let goal: poem_memory::memos_structured_recall::ParsedTaskGoal =
            serde_json::from_value(request.parsed_goal.clone()).map_err(|e| e.to_string())?;
        let questions = poem_memory::memos_cot::expand(
            &request.query,
            &self.mode,
            &goal.context,
            3,
            |prompt| {
                let overrides = poem_memory::memos_openai::Overrides {
                    temperature: Some(0.0),
                    top_p: Some(1.0),
                    ..Default::default()
                };
                match self.model.generate_for_operation(
                    "memory_query_expand",
                    &json!([{"role":"user","content":prompt}]),
                    &overrides,
                )? {
                    poem_memory::memos_openai::Completion::Text(text) => Ok(text),
                    _ => Err(t("cli.memosStructuredRecall.cotExpectedText")),
                }
            },
        );
        let mut vectors = if questions.len() > 1 {
            self.embedder.embed(&questions)?
        } else {
            vec![]
        };
        if vectors.len()
            != if questions.len() > 1 {
                questions.len()
            } else {
                0
            }
            || vectors.iter().any(|v| v.len() != self.dimensions)
        {
            return Err(t("cli.memosStructuredRecall.cotEmbeddingMismatch"));
        }
        vectors.extend(request.query_embedding.clone());
        Ok(vectors)
    }
}
impl Neo4jRecallRuntime {
    pub fn with_allowed_ids(mut self, ids: &[String]) -> Result<Self, String> {
        if ids.len() > 10000 {
            return Err(t("cli.memosStructuredRecall.candidateIdsExceedLimit"));
        }
        self.store.allowed_ids = Some(ids.iter().cloned().collect());
        Ok(self)
    }
    /// Scope every recall branch before ranking to one owner and Cube, even when
    /// several Cubes share the same Neo4j logical tenant.
    pub fn with_cube_scope(mut self, owner: &str, cube: &str) -> Result<Self, String> {
        if owner.trim().is_empty() || cube.trim().is_empty() {
            return Err(t("cli.memosStructuredRecall.invalidCubeScope"));
        }
        self.store.cube_scope = Some((owner.into(), cube.into()));
        Ok(self)
    }

    pub fn with_internet(
        mut self,
        context: &CliContext,
        manual_close: bool,
        mode: &str,
    ) -> Result<Self, String> {
        self.internet =
            crate::memos_internet_runtime::InternetRetriever::from_context(context, mode)?;
        self.manual_close_internet = manual_close;
        Ok(self)
    }
    pub fn with_query_expansion(
        mut self,
        context: &CliContext,
        mode: &str,
        dimensions: usize,
    ) -> Result<Self, String> {
        let config = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryRecallLlm")
            .ok_or_else(|| t("cli.memosStructuredRecall.cotRequiresRecallLlm"))?;
        let config =
            poem_config::memos_llm::LlmConfigFactory::parse(config, &std::env::vars().collect())?
                .resolve_with_preferences(
                    "reason",
                    context
                        .runtime_config
                        .project
                        .legacy_extra
                        .get("runtimePreferences")
                        .unwrap_or(&serde_json::Value::Null),
                )
                .map_err(|error| error)?;
        let model = crate::memos_llm_factory::ModelLlm::from_context(context, config)?;
        let embedder = crate::memos_embedding_runtime::ConfiguredEmbedding::from_context(context)?;
        self.expansion = Some(QueryExpansion {
            model,
            embedder,
            mode: mode.into(),
            dimensions,
        });
        Ok(self)
    }
    pub fn retrieve_paths(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
        options: &poem_memory::memos_search_paths::PathOptions,
        info: &Value,
        reranker: Option<&crate::memos_reranker_factory::Reranker>,
    ) -> Result<Vec<(poem_memory::memos::TextualMemoryItem, f64)>, String> {
        use poem_memory::memos_search_paths::{self, SearchPath};
        self.store.check_tenant(request.user_name.as_deref())?;
        if options.fulltext {
            return Err(t("cli.memosStructuredRecall.keywordBackendRequired"));
        }
        memos_search_paths::retrieve(options, info, |path, quota, id_filter| {
            // Original Searcher skips Internet when no internet provider is bound.
            if path == SearchPath::Internet {
                let Some(internet) = &self.internet else {
                    return Ok(vec![]);
                };
                if !matches!(request.memory_scope.as_str(), "All" | "OuterMemory") {
                    return Ok(vec![]);
                }
                let goal: poem_memory::memos_structured_recall::ParsedTaskGoal =
                    serde_json::from_value(request.parsed_goal.clone())
                        .map_err(|e| e.to_string())?;
                if self.manual_close_internet && !goal.internet_search {
                    return Ok(vec![]);
                }
                let items = internet.retrieve(
                    &request.query,
                    quota
                        .checked_mul(2)
                        .ok_or_else(|| t("cli.memosStructuredRecall.internetQuotaOverflow"))?,
                    info,
                )?;
                return if let Some(reranker) = reranker {
                    reranker.rerank(
                        &request.query,
                        &items,
                        request.query_embedding.first().map(Vec::as_slice),
                        quota,
                        None,
                    )
                } else {
                    Ok(items
                        .into_iter()
                        .take(quota)
                        .map(|item| (item, 0.0))
                        .collect())
                };
            }
            let mut scoped = request.clone();
            scoped.id_filter = Some(Value::Object(id_filter.clone()));
            self.retrieve_memory_path_with_reranker(
                &scoped,
                path,
                &request.memory_scope,
                quota,
                reranker,
            )
        })
    }
    pub fn retrieve_memory_path(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
        path: poem_memory::memos_search_paths::SearchPath,
        memory_type: &str,
        top_k: usize,
    ) -> Result<Vec<(poem_memory::memos::TextualMemoryItem, f64)>, String> {
        self.retrieve_memory_path_with_reranker(request, path, memory_type, top_k, None)
    }
    pub fn retrieve_memory_path_with_reranker(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
        path: poem_memory::memos_search_paths::SearchPath,
        memory_type: &str,
        top_k: usize,
        reranker: Option<&crate::memos_reranker_factory::Reranker>,
    ) -> Result<Vec<(poem_memory::memos::TextualMemoryItem, f64)>, String> {
        self.store.check_tenant(request.user_name.as_deref())?;
        if matches!(
            path,
            poem_memory::memos_search_paths::SearchPath::Skill
                | poem_memory::memos_search_paths::SearchPath::Preference
        ) && poem_memory::memos_search_paths::memory_scopes(path, memory_type, top_k)?.is_empty()
        {
            return Ok(vec![]);
        }
        let expanded = if path != poem_memory::memos_search_paths::SearchPath::Working {
            self.expansion
                .as_ref()
                .map(|expansion| expansion.vectors(request))
                .transpose()?
        } else {
            None
        };
        struct Backend<'a> {
            runtime: &'a Neo4jRecallRuntime,
            request: &'a poem_memory::memos_graph_recall::RecallRequest,
            reranker: Option<&'a crate::memos_reranker_factory::Reranker>,
            expanded: Option<&'a Vec<Vec<f64>>>,
        }
        impl poem_memory::memos_search_paths::MemoryPathBackend for Backend<'_> {
            fn recall(
                &self,
                scope: &str,
                top_k: usize,
            ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, String> {
                let mut request = self.request.clone();
                request.memory_scope = scope.into();
                request.top_k = top_k;
                if let Some(vectors) = self.expanded {
                    request.query_embedding = vectors.clone();
                }
                self.runtime.retrieve(&request)
            }
            fn rerank(
                &self,
                items: Vec<poem_memory::memos::TextualMemoryItem>,
                top_k: usize,
            ) -> Result<Vec<(poem_memory::memos::TextualMemoryItem, f64)>, String> {
                self.reranker
                    .ok_or_else(|| t("cli.memosStructuredRecall.rerankerNotConfigured"))?
                    .rerank(
                        &self.request.query,
                        &items,
                        self.request.query_embedding.first().map(Vec::as_slice),
                        top_k,
                        self.request.search_filter.as_ref(),
                    )
            }
            fn summary_edges(&self, id: &str) -> Result<Vec<Value>, String> {
                self.runtime
                    .store
                    .graph
                    .get_edges(id, "SUMMARY", "OUTGOING")
            }
        }
        self.store.check_tenant(request.user_name.as_deref())?;
        poem_memory::memos_search_paths::execute_memory_path(
            &Backend {
                runtime: self,
                request,
                reranker,
                expanded: expanded.as_ref(),
            },
            path,
            memory_type,
            top_k,
            reranker.is_some(),
        )
    }
    pub fn from_config(
        config: &poem_config::memos_graph_config::Neo4jConfig,
        guard: poem_sandbox::NetworkGuard,
        timeout: std::time::Duration,
        use_bm25: bool,
        initialize_indexes: bool,
    ) -> Result<Self, String> {
        use poem_config::memos_graph_config::GraphUri;
        if config.use_multi_db || config.auto_create {
            return Err(t("cli.memosStructuredRecall.neo4jLifecycleNotBound"));
        }
        let GraphUri::Single(endpoint) = &config.uri else {
            return Err(t("cli.memosStructuredRecall.neo4jNeedsEndpoint"));
        };
        let tenant = config
            .user_name
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| t("cli.memosStructuredRecall.neo4jTenantRequired"))?;
        let dimensions = usize::try_from(config.embedding_dimension)
            .ok()
            .filter(|d| *d > 0 && *d <= 65536)
            .ok_or_else(|| t("cli.memosStructuredRecall.neo4jEmbeddingDimensionInvalid"))?;
        let client = poem_api::memos_neo4j::Neo4jHttp::new(
            endpoint,
            &config.db_name,
            config.user.clone(),
            config.password.clone(),
            guard,
            timeout,
        )?;
        if initialize_indexes {
            client.create_index(&poem_api::memos_neo4j::VectorIndexConfig {
                dimensions,
                ..Default::default()
            })?;
        }
        Ok(Self {
            store: Neo4jGraphStore::new(poem_api::memos_neo4j::TenantGraph::new(client, tenant)?),
            bm25: use_bm25.then(Default::default),
            expansion: None,
            internet: None,
            manual_close_internet: true,
        })
    }
    pub fn retrieve(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, String> {
        self.store.check_tenant(request.user_name.as_deref())?;
        poem_memory::memos_bound_retriever::BoundRetriever {
            graph: &self.store,
            vectors: &self.store,
            fulltext: &self.store,
            working: &self.store,
            bm25: self.bm25.as_ref(),
            lightweight_vectors: false,
        }
        .retrieve(request)
    }
}
impl poem_memory::memos_fulltext_recall::FulltextRecallStore for Neo4jGraphStore {
    fn search(
        &self,
        request: &poem_memory::memos_fulltext_recall::FulltextRecallRequest,
    ) -> Result<Vec<Value>, String> {
        self.check_tenant(request.user_name.as_deref())?;
        self.check_tenant(request.cube_name.as_deref())?;
        // The upstream Neo4j driver explicitly returns [] for fulltext recall.
        Ok(vec![])
    }
    fn get_nodes(
        &self,
        ids: &[String],
        request: &poem_memory::memos_fulltext_recall::FulltextRecallRequest,
    ) -> Result<Vec<Value>, String> {
        self.check_tenant(request.user_name.as_deref())?;
        self.check_tenant(request.cube_name.as_deref())?;
        self.get_scoped_nodes(ids, request.include_embedding)
    }
}
impl Neo4jGraphStore {
    pub fn new(graph: poem_api::memos_neo4j::TenantGraph) -> Self {
        Self {
            graph,
            cube_scope: None,
            allowed_ids: None,
        }
    }
    fn scoped_filter(&self, filter: Option<&Value>) -> Option<Value> {
        let mut filters = Vec::new();
        if let Some((owner, cube)) = &self.cube_scope {
            filters.push(json!({"user_id":owner,"mem_cube_id":cube}));
        }
        if let Some(ids) = &self.allowed_ids {
            filters.push(json!({"id":{"in":ids}}));
        }
        if let Some(filter) = filter {
            filters.push(filter.clone());
        }
        match filters.len() {
            0 => None,
            1 => filters.pop(),
            _ => Some(json!({"and":filters})),
        }
    }
    fn scoped_nodes(&self, nodes: Vec<Value>) -> Vec<Value> {
        nodes
            .into_iter()
            .filter(|node| {
                self.allowed_ids
                    .as_ref()
                    .is_none_or(|ids| node["id"].as_str().is_some_and(|id| ids.contains(id)))
                    && self.cube_scope.as_ref().is_none_or(|(owner, cube)| {
                        node["metadata"]["user_id"].as_str() == Some(owner.as_str())
                            && node["metadata"]["mem_cube_id"].as_str() == Some(cube.as_str())
                    })
            })
            .collect()
    }
    fn get_scoped_nodes(
        &self,
        ids: &[String],
        include_embedding: bool,
    ) -> Result<Vec<Value>, String> {
        Ok(self.scoped_nodes(self.graph.get_nodes(ids, include_embedding)?))
    }
    fn check_tenant(&self, user_name: Option<&str>) -> Result<(), String> {
        if user_name.is_some_and(|name| name != self.graph.tenant()) {
            return Err(t("cli.memosStructuredRecall.neo4jTenantMismatch"));
        }
        Ok(())
    }
}
impl StructuredGraphStore for Neo4jGraphStore {
    fn ids_by_metadata(
        &self,
        filters: &Value,
        user_name: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<String>, String> {
        self.check_tenant(user_name)?;
        let mut filters = filters
            .as_array()
            .ok_or_else(|| t("cli.memosStructuredRecall.neo4jFiltersNotList"))?
            .clone();
        if let Some((owner, cube)) = &self.cube_scope {
            filters.push(json!({"field":"user_id","op":"=","value":owner}));
            filters.push(json!({"field":"mem_cube_id","op":"=","value":cube}));
        }
        if let Some(ids) = &self.allowed_ids {
            filters.push(json!({"field":"id","op":"in","value":ids}));
        }
        self.graph.ids_by_metadata(&filters, status)
    }
    fn get_nodes(
        &self,
        ids: &[String],
        include_embedding: bool,
        user_name: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        self.check_tenant(user_name)?;
        self.get_scoped_nodes(ids, include_embedding)
    }
}
impl poem_memory::memos_vector_recall::VectorRecallStore for Neo4jGraphStore {
    fn search(
        &self,
        vector: &[f64],
        request: &poem_memory::memos_vector_recall::VectorRecallRequest,
        priority: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        self.check_tenant(request.user_name.as_deref())?;
        self.check_tenant(request.cube_name.as_deref())?;
        self.graph.search_by_embedding(
            vector,
            request.top_k,
            Some(&request.memory_scope),
            Some(&request.status),
            priority,
            self.scoped_filter(request.search_filter.as_ref()).as_ref(),
        )
    }
    fn get_nodes(
        &self,
        ids: &[String],
        request: &poem_memory::memos_vector_recall::VectorRecallRequest,
    ) -> Result<Vec<Value>, String> {
        self.check_tenant(request.user_name.as_deref())?;
        self.check_tenant(request.cube_name.as_deref())?;
        self.get_scoped_nodes(ids, request.include_embedding)
    }
}
impl CanonicalGraphStore {
    pub fn new(context: CliContext, session: SessionId) -> Self {
        Self { context, session }
    }
    fn nodes(
        &self,
        include_embedding: bool,
        user_name: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        Ok(
            crate::memory::list_persistent_memories(&self.context, &self.session)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|entry| {
                    user_name.is_none_or(|cube| {
                        entry.metadata["mem_cube_id"]
                            .as_str()
                            .unwrap_or(&entry.workspace_id)
                            == cube
                    })
                })
                .map(|entry| {
                    let mut metadata = entry.metadata.as_object().cloned().unwrap_or_default();
                    metadata.insert("user_id".into(), json!(entry.owner_user_id));
                    metadata.insert("session_id".into(), json!(entry.thread_id.as_str()));
                    metadata.insert(
                        "user_name".into(),
                        json!(
                            entry.metadata["mem_cube_id"]
                                .as_str()
                                .unwrap_or(&entry.workspace_id)
                        ),
                    );
                    metadata.entry("key").or_insert(json!(entry.key));
                    metadata
                        .entry("memory_type")
                        .or_insert(json!("LongTermMemory"));
                    metadata.entry("status").or_insert(json!("activated"));
                    if !include_embedding {
                        metadata.remove("embedding");
                    }
                    json!({"id":entry.id,"memory":entry.value,"metadata":metadata})
                })
                .collect(),
        )
    }
}
impl poem_memory::memos_bound_retriever::WorkingMemoryStore for Neo4jGraphStore {
    fn working_memories(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, String> {
        self.check_tenant(request.user_name.as_deref())?;
        let nodes = self.graph.get_all_memory_items(
            "WorkingMemory",
            Some("activated"),
            self.scoped_filter(request.search_filter.as_ref()).as_ref(),
            request.include_embedding,
        )?;
        self.scoped_nodes(nodes)
            .into_iter()
            .map(|node| serde_json::from_value(node).map_err(|e| e.to_string()))
            .collect()
    }
}
impl StructuredGraphStore for CanonicalGraphStore {
    fn ids_by_metadata(
        &self,
        filters: &Value,
        user_name: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let filters = filters
            .as_array()
            .ok_or_else(|| t("cli.memosStructuredRecall.metadataFiltersNotList"))?;
        for filter in filters {
            if filter["field"].as_str().is_none()
                || !matches!(filter["op"].as_str(), Some("=" | "in" | "contains"))
            {
                return Err(t("cli.memosStructuredRecall.unsupportedMetadataFilter"));
            }
            if matches!(filter["op"].as_str(), Some("in" | "contains"))
                && !filter["value"].is_array()
            {
                return Err(t("cli.memosStructuredRecall.membershipFilterNotArray"));
            }
        }
        Ok(self
            .nodes(false, user_name)?
            .into_iter()
            .filter(|node| {
                status.is_none_or(|status| node["metadata"]["status"] == status)
                    && filters.iter().all(|filter| {
                        let value = &node["metadata"][filter["field"].as_str().unwrap()];
                        match filter["op"].as_str().unwrap() {
                            "=" => value == &filter["value"],
                            "in" => filter["value"].as_array().unwrap().contains(value),
                            "contains" => value.as_array().is_some_and(|values| {
                                filter["value"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .any(|wanted| values.contains(wanted))
                            }),
                            _ => false,
                        }
                    })
            })
            .filter_map(|node| node["id"].as_str().map(str::to_owned))
            .collect())
    }
    fn get_nodes(
        &self,
        ids: &[String],
        include_embedding: bool,
        user_name: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        let ids = ids
            .iter()
            .map(String::as_str)
            .collect::<std::collections::HashSet<_>>();
        Ok(self
            .nodes(include_embedding, user_name)?
            .into_iter()
            .filter(|node| node["id"].as_str().is_some_and(|id| ids.contains(id)))
            .collect())
    }
}

impl poem_memory::memos_bound_retriever::WorkingMemoryStore for CanonicalGraphStore {
    fn working_memories(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
    ) -> Result<Vec<poem_memory::memos::TextualMemoryItem>, String> {
        let mut filters = vec![json!({"field":"memory_type","op":"=","value":"WorkingMemory"})];
        if let Some(filter) = &request.search_filter {
            for (key, value) in filter
                .as_object()
                .ok_or_else(|| t("cli.memosStructuredRecall.workingFilterNotObject"))?
            {
                if matches!(key.as_str(), "and" | "or") || value.is_object() {
                    return Err(t("cli.memosStructuredRecall.graphFilterProviderRequired"));
                }
                filters.push(json!({"field":key,"op":"=","value":value}));
            }
        }
        let ids = self.ids_by_metadata(
            &json!(filters),
            request.user_name.as_deref(),
            Some("activated"),
        )?;
        self.get_nodes(
            &ids,
            request.include_embedding,
            request.user_name.as_deref(),
        )?
        .into_iter()
        .map(|node| serde_json::from_value(node).map_err(|e| e.to_string()))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_memory::memos_structured_recall::{ParsedTaskGoal, retrieve};
    #[test]
    fn neo4j_cube_scope_excludes_other_cube_and_owner_with_same_logical_tenant() {
        use poem_config::memos_graph_config::{GraphUri, Neo4jConfig};
        let config = Neo4jConfig {
            uri: GraphUri::Single("http://127.0.0.1:7474".into()),
            user: "user".into(),
            password: "password".into(),
            db_name: "neo4j".into(),
            auto_create: false,
            use_multi_db: false,
            user_name: Some("shared-tenant".into()),
            embedding_dimension: 2,
            vec_config: None,
        };
        let runtime = Neo4jRecallRuntime::from_config(
            &config,
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests(),
            std::time::Duration::from_secs(1),
            false,
            false,
        )
        .unwrap()
        .with_cube_scope("alice", "destination")
        .unwrap();
        let items = runtime.store.scoped_nodes(vec![
            json!({"id":"source","metadata":{"user_name":"shared-tenant","user_id":"alice","mem_cube_id":"source"}}),
            json!({"id":"destination","metadata":{"user_name":"shared-tenant","user_id":"alice","mem_cube_id":"destination"}}),
            json!({"id":"other-owner","metadata":{"user_name":"shared-tenant","user_id":"bob","mem_cube_id":"destination"}}),
        ]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "destination");
        let filter = json!({"or":[{"mem_cube_id":"source"},{"mem_cube_id":"destination"}]});
        assert_eq!(
            runtime.store.scoped_filter(Some(&filter)),
            Some(json!({"and":[{"user_id":"alice","mem_cube_id":"destination"},filter]}))
        );
    }
    #[test]
    fn neo4j_cli_auto_embedding_reaches_recall_and_rejects_dimension_mismatch() {
        use std::io::{Read, Write};
        for (dimension, mode, rerank) in [
            (2, "fast", true),
            (3, "fast", true),
            (2, "fine", true),
            (3, "fine", true),
            (2, "fine", false),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let mut counts = [0usize; 6];
                for _ in 0..(if dimension == 2 {
                    4 + usize::from(mode == "fine" && rerank)
                } else {
                    1
                }) + usize::from(mode == "fine")
                {
                    let (mut socket, _) = listener.accept().unwrap();
                    socket
                        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let request = loop {
                        let mut chunk = [0; 4096];
                        let n = socket.read(&mut chunk).unwrap();
                        assert!(n > 0);
                        bytes.extend_from_slice(&chunk[..n]);
                        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            let headers = String::from_utf8_lossy(&bytes[..end]);
                            let length: usize = headers
                                .lines()
                                .find_map(|line| {
                                    line.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse().unwrap())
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
                    let id = "00000000-0000-4000-8000-000000000001";
                    let body=if request.get("documents").is_some() {
                        counts[5]+=1;assert_eq!(request["query"],"orchid garden");assert_eq!(request["documents"],json!(["orchid"]));json!({"results":[{"index":0,"relevance_score":0.7}]})
                    }else if request.get("messages").is_some() {
                        counts[4]+=1;
                        // messages[0] is the host policy system message; the rendered conversation is the user message.
                        assert!(request["messages"][1]["content"].as_str().unwrap().contains("user: prior question"));
                        json!({"choices":[{"message":{"role":"assistant","content":"{\"memories\":[\"orchid garden\"],\"rephrased_instruction\":\"orchid garden\"}"},"finish_reason":"stop"}]})
                    }else if request.get("input").is_some() {
                        counts[0]+=1;assert_eq!(request["input"],json!(["orchid garden"]));assert_eq!(request["model"],"embed");
                        json!({"data":[{"index":0,"embedding":[0.25,0.75]}]})
                    }else{
                        assert_eq!(request["parameters"]["tenant"],"tenant");
                        let query=request["statement"].as_str().unwrap();
                        if query.contains("vector.similarity.cosine") {
                            counts[1]+=1;assert_eq!(request["parameters"]["embedding"],json!([0.25,0.75]));
                            json!({"data":{"fields":["id","score"],"values":[[id,0.9]]}})
                        }else if query.contains("properties(n)") {
                            counts[2]+=1;json!({"data":{"fields":["node"],"values":[[{"id":id,"memory":"orchid","memory_type":"LongTermMemory","status":"activated","user_name":"tenant"}]]}})
                        }else {counts[3]+=1;json!({"data":{"fields":["id"],"values":[]}})}
                    }.to_string();
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                }
                counts
            });
            let mut context =
                CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
            crate::memos_openai_runtime::tests::select_api(
                &mut context,
                &format!("http://{address}/v1"),
                "parser",
            );
            context.runtime_config.project.legacy_extra.insert("memoryGraph".into(),json!({"backend":"neo4j","config":{"uri":format!("http://{address}"),"user":"user","password":"pass","db_name":"neo4j","use_multi_db":false,"auto_create":false,"user_name":"tenant","embedding_dimension":dimension}}));
            context.runtime_config.project.legacy_extra.insert("memoryRecallLlm".into(),json!({"backend":"openai","config":{"model_name_or_path":"parser","api_key":"test-key","api_base":format!("http://{address}/v1"),"rate_limit":{"enabled":false}}}));
            context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"model":"embed","dimensions":2,"baseUrl":format!("http://{address}/v1"),"apiKey":"test-key"}));
            context.runtime_config.project.legacy_extra.insert("memoryReranker".into(),json!({"backend":"http_bge","config":{"reranker_url":format!("http://{address}/rerank")}}));
            let mut input = json!({"query":"orchid garden","memory_scope":"LongTermMemory","top_k":5,"user_name":"tenant","mode":mode,"context":"background","conversation":[{"role":"user","content":"prior question"}]});
            if mode == "fine" {
                input["path"] = json!("long_term_and_user");
                input["rerank"] = json!(rerank);
            }
            let result = crate::memory::render_memory_recall(&context, &input.to_string());
            if dimension == 2 {
                let output = result.unwrap();
                let items: Vec<poem_memory::memos::TextualMemoryItem> = if mode == "fine" {
                    let pairs: Vec<(poem_memory::memos::TextualMemoryItem, f64)> =
                        serde_json::from_str(&output).unwrap();
                    assert_eq!(pairs[0].1, if rerank { 0.7 } else { 0.0 });
                    pairs.into_iter().map(|(item, _)| item).collect()
                } else {
                    serde_json::from_str(&output).unwrap()
                };
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].memory, "orchid");
                assert_eq!(items[0].metadata["relativity"], 0.9);
                assert_eq!(
                    server.join().unwrap(),
                    [
                        1,
                        1,
                        1,
                        1,
                        usize::from(mode == "fine"),
                        usize::from(mode == "fine" && rerank)
                    ]
                );
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("dimension mismatch")
                );
                assert_eq!(
                    server.join().unwrap(),
                    [1, 0, 0, 0, usize::from(mode == "fine"), 0]
                );
            }
        }
    }
    #[test]
    fn neo4j_runtime_combines_graph_and_vector_http_branches() {
        use poem_config::memos_graph_config::{GraphUri, Neo4jConfig};
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut counts = [0usize; 3];
            for _ in 0..4 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let request = loop {
                    let mut chunk = [0; 4096];
                    let n = socket.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap())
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
                assert_eq!(request["parameters"]["tenant"], "tenant");
                let id = "00000000-0000-4000-8000-000000000001";
                let query = request["statement"].as_str().unwrap();
                let body=if query.contains("vector.similarity.cosine") {
                    counts[0]+=1;json!({"data":{"fields":["id","score"],"values":[[id,0.9]]}})
                }else if query.contains("properties(n)") {
                    counts[1]+=1;json!({"data":{"fields":["node"],"values":[[{"id":id,"memory":"orchid","key":"flowers","memory_type":"LongTermMemory","status":"activated","user_name":"tenant"}]]}})
                }else {counts[2]+=1;json!({"data":{"fields":["id"],"values":[[id]]}})}.to_string();
                write!(
                    socket,
                    "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
            counts
        });
        let config = Neo4jConfig {
            uri: GraphUri::Single(format!("http://{address}")),
            user: "user".into(),
            password: "password".into(),
            db_name: "neo4j".into(),
            auto_create: false,
            use_multi_db: false,
            user_name: Some("tenant".into()),
            embedding_dimension: 2,
            vec_config: None,
        };
        let runtime = Neo4jRecallRuntime::from_config(
            &config,
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests(),
            std::time::Duration::from_secs(5),
            false,
            false,
        )
        .unwrap();
        let request=serde_json::from_value(json!({"memory_scope":"LongTermMemory","top_k":5,"parsed_goal":{"keys":["flowers"]},"query_embedding":[[1.0,0.0]],"user_name":"tenant","use_fast_graph":true})).unwrap();
        let items = runtime
            .retrieve_memory_path(
                &request,
                poem_memory::memos_search_paths::SearchPath::LongTermAndUser,
                "LongTermMemory",
                5,
            )
            .unwrap()
            .into_iter()
            .map(|(item, score)| {
                assert_eq!(score, 0.0);
                item
            })
            .collect::<Vec<_>>();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].memory, "orchid");
        assert_eq!(items[0].metadata["relativity"], 0.9);
        assert_eq!(server.join().unwrap(), [1, 2, 1]);
    }
    #[test]
    fn neo4j_runtime_factory_retrieves_working_memory_over_http() {
        use poem_config::memos_graph_config::{GraphUri, Neo4jConfig};
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let request = loop {
                let mut chunk = [0; 4096];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length: usize = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break serde_json::from_slice::<Value>(&bytes[end + 4..end + 4 + length])
                            .unwrap();
                    }
                }
            };
            assert_eq!(request["parameters"]["tenant"], "tenant");
            assert_eq!(request["parameters"]["memory_type"], "WorkingMemory");
            let nodes=["00000000-0000-4000-8000-000000000001","00000000-0000-4000-8000-000000000002"].map(|id|json!([{ "id":id,"memory":id,"memory_type":"WorkingMemory","status":"activated","user_name":"tenant","embedding":[1.0]}]));
            let body = json!({"data":{"fields":["node"],"values":nodes}}).to_string();
            write!(
                socket,
                "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let mut config = Neo4jConfig {
            uri: GraphUri::Single(format!("http://{address}")),
            user: "user".into(),
            password: "password".into(),
            db_name: "neo4j".into(),
            auto_create: false,
            use_multi_db: false,
            user_name: Some("tenant".into()),
            embedding_dimension: 768,
            vec_config: None,
        };
        let guard = || {
            poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                .with_loopback_for_tests()
        };
        let runtime = Neo4jRecallRuntime::from_config(
            &config,
            guard(),
            std::time::Duration::from_secs(5),
            true,
            false,
        )
        .unwrap();
        let mut request = poem_memory::memos_graph_recall::RecallRequest {
            query: String::new(),
            parsed_goal: Value::Null,
            top_k: 1,
            memory_scope: "WorkingMemory".into(),
            query_embedding: vec![],
            search_filter: None,
            search_priority: None,
            user_name: Some("other".into()),
            id_filter: None,
            use_fast_graph: true,
            include_embedding: false,
        };
        assert!(runtime.retrieve(&request).is_err());
        request.user_name = Some("tenant".into());
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.legacy_extra.insert(
            "memoryGraph".into(),
            json!({"backend":"neo4j","config":config}),
        );
        let output = crate::memory::render_memory_recall(
            &context,
            r#"{"memory_scope":"WorkingMemory","top_k":1,"user_name":"tenant"}"#,
        )
        .unwrap();
        let items: Vec<poem_memory::memos::TextualMemoryItem> =
            serde_json::from_str(&output).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].memory, "00000000-0000-4000-8000-000000000001");
        server.join().unwrap();
        config.use_multi_db = true;
        assert!(
            Neo4jRecallRuntime::from_config(
                &config,
                guard(),
                std::time::Duration::from_secs(5),
                false,
                false
            )
            .is_err()
        );
    }
    #[test]
    fn structured_recall_queries_canonical_records_and_excludes_other_cube() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        let session = SessionId::new("structured").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        for (key, cube) in [("allowed", cube.as_str()), ("other", "other-cube")] {
            crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,key,key,"test",None,json!({"mem_cube_id":cube,"memory_type":"LongTermMemory","key":"flowers","tags":["garden","orchid"],"embedding":[1.0,0.0]})).unwrap();
        }
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "working",
            "active working memory",
            "test",
            None,
            json!({"mem_cube_id":cube,"memory_type":"WorkingMemory","key":"working","tags":[]}),
        )
        .unwrap();
        let store = CanonicalGraphStore::new(context, session);
        let goal = ParsedTaskGoal {
            keys: vec!["flowers".into()],
            ..Default::default()
        };
        let items = retrieve(&store, &goal, "LongTermMemory", Some(&cube), false, false).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].memory, "allowed");
        assert!(items[0].metadata["embedding"].is_null());
        let goal = ParsedTaskGoal {
            tags: vec!["garden".into(), "orchid".into()],
            ..Default::default()
        };
        let included = retrieve(&store, &goal, "LongTermMemory", Some(&cube), true, true).unwrap();
        assert_eq!(included.len(), 1);
        assert_eq!(included[0].metadata["embedding"], json!([1.0, 0.0]));
        let searcher = poem_memory::memos_bm25::NodeSearcher::default();
        let filter = json!({"key":"flowers","user_id":"root"});
        let request = poem_memory::memos_bm25::GraphRecallRequest {
            query: "orchid",
            goal: &goal,
            memory_scope: "LongTermMemory",
            user_name: Some(&cube),
            search_filter: Some(&filter),
            top_k: 5,
            include_embedding: false,
        };
        let recalled =
            poem_memory::memos_bm25::recall_from_graph(&store, Some(&searcher), &request).unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].memory, "allowed");
        assert!(
            poem_memory::memos_bm25::recall_from_graph(&store, None, &request)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            searcher.cache_names().unwrap(),
            vec![format!("{cube}flowersroot")]
        );
        let working_request = poem_memory::memos_graph_recall::RecallRequest {
            query: String::new(),
            parsed_goal: Value::Null,
            top_k: 5,
            memory_scope: "WorkingMemory".into(),
            query_embedding: vec![],
            search_filter: Some(json!({"user_id":"root"})),
            search_priority: None,
            user_name: Some(cube),
            id_filter: None,
            use_fast_graph: false,
            include_embedding: false,
        };
        let working = poem_memory::memos_bound_retriever::WorkingMemoryStore::working_memories(
            &store,
            &working_request,
        )
        .unwrap();
        assert_eq!(working.len(), 1);
        assert_eq!(working[0].memory, "active working memory");
    }
}
