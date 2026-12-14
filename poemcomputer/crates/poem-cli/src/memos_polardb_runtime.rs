//! Trusted operator-configured PolarDB execution for memory tree commands.
use crate::CliContext;
use poem_api::{
    memos_polardb::PolarDbGraph,
    memos_postgres::{ConnectionConfig, CubeScope},
};
use poem_config::memos_graph_config::GraphDBConfigFactory;
use poem_i18n::t;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FulltextRequest {
    query_words: Vec<String>,
    #[serde(default = "fulltext_top_k")]
    top_k: usize,
    #[serde(default)]
    threshold: Option<f64>,
    #[serde(default)]
    memory_type: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default = "empty_object")]
    search_filter: Value,
    #[serde(default)]
    filter: Option<Value>,
    #[serde(default)]
    return_fields: Vec<String>,
    #[serde(default = "fulltext_column")]
    tsvector_field: String,
    #[serde(default)]
    tsquery_config: Option<String>,
}
fn fulltext_top_k() -> usize {
    10
}
fn fulltext_column() -> String {
    "properties_tsvector_zh".into()
}
impl FulltextRequest {
    fn options(&self, ranked: bool) -> poem_api::memos_polardb::FulltextOptions<'_> {
        poem_api::memos_polardb::FulltextOptions {
            words: &self.query_words,
            top_k: ranked.then_some(self.top_k),
            threshold: self.threshold,
            memory_type: self.memory_type.as_deref(),
            status: self.status.as_deref(),
            search_filter: &self.search_filter,
            filter: self.filter.as_ref(),
            return_fields: &self.return_fields,
            tsvector_field: &self.tsvector_field,
            tsquery_config: self.tsquery_config.as_deref().unwrap_or(if ranked {
                "jiebacfg"
            } else {
                "jiebaqry"
            }),
        }
    }
}

/// Route registered Cube optimization independently of the default graph backend.
pub fn handles_cube_request(context: &CliContext, input: &str) -> bool {
    let Ok(request) = serde_json::from_str::<Value>(input) else {
        return false;
    };
    if !matches!(
        request["operation"].as_str(),
        Some("optimize" | "enqueue_optimize")
    ) {
        return false;
    }
    let (Some(cube), Some(slot)) = (request["cube_id"].as_str(), request["slot"].as_str()) else {
        return false;
    };
    let component = match slot {
        "text" => "text_mem",
        "preference" => "pref_mem",
        _ => return false,
    };
    context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(|cubes| cubes.get(cube))
        .is_some_and(|config| {
            config[component]["config"]["graph_db"]["backend"].as_str() == Some("polardb")
        })
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    GetUserNamesByMemoryIds {
        memory_ids: Vec<String>,
    },
    ExistUserName {
        user_name: String,
    },
    CreateIndex {},
    CreateFulltextIndex {
        tsvector_field: String,
        tsquery_config: String,
    },
    #[serde(alias = "delete_node_by_params")]
    DeleteNodeByPrams {
        #[serde(default)]
        memory_ids: Vec<String>,
        #[serde(default)]
        file_ids: Vec<String>,
        #[serde(default)]
        filter: Option<Value>,
    },
    DeleteNodeByMemCubeId {
        delete_record_id: String,
        #[serde(default)]
        hard_delete: bool,
    },
    RecoverMemoryByMemCubeId {
        delete_record_id: String,
    },
    SearchByFulltext(FulltextRequest),
    SearchByKeywordsTfidf(FulltextRequest),
    RegisterOptimizationTask {
        task_id: String,
        memory_type: String,
    },
    EnqueueOptimize {
        cube_id: String,
        slot: String,
        memory_type: String,
        candidate_limit: usize,
        #[serde(default)]
        task_id: Option<String>,
    },
    Optimize {
        cube_id: String,
        slot: String,
        memory_type: String,
        candidate_limit: usize,
        #[serde(default)]
        task_id: Option<String>,
    },
    ReserveOptimizationGroup {
        task_id: String,
        group_index: usize,
        plan: Value,
    },
    ApplyOptimizationGroup {
        task_id: String,
        group_index: usize,
    },
    CompleteOptimization {
        task_id: String,
    },
    CancelOptimization {
        task_id: String,
        memory_type: String,
    },
    OptimizationRecord {
        task_id: String,
    },
    ReserveOptimization {
        task_id: String,
        memory_type: String,
        manifest: Value,
    },
    EdgeExists {
        source: String,
        target: String,
        edge_type: String,
    },
    OptimizationCandidates {
        memory_type: String,
        #[serde(default)]
        include_embedding: bool,
    },
    ChildrenWithEmbeddings {
        id: String,
    },
    Subgraph {
        center_id: String,
        #[serde(default = "default_subgraph_depth")]
        depth: usize,
        #[serde(default = "activated")]
        center_status: String,
    },
    CountNodes {
        #[serde(default)]
        memory_type: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        filter: Option<Value>,
        #[serde(default)]
        include_deleted: bool,
    },
    GetGroupedCounts {
        group_fields: Vec<String>,
        #[serde(default)]
        filter: Option<Value>,
        #[serde(default)]
        include_deleted: bool,
    },
    Clear {},
    OrganizationCancelled {
        task_id: String,
        source: String,
    },
    AddBatchWithOutbox {
        nodes: Vec<Value>,
        tasks: Vec<Value>,
        #[serde(default)]
        memory_type: Option<String>,
        #[serde(default)]
        keep_latest: Option<usize>,
    },
    PendingOrganizationTasks {
        #[serde(default = "default_limit")]
        limit: usize,
    },
    AcknowledgeOrganizationTask {
        payload: Value,
    },
    NeighborsByTag {
        tags: Vec<String>,
        #[serde(default)]
        exclude_ids: Vec<String>,
        #[serde(default = "default_limit")]
        top_k: usize,
        #[serde(default = "default_overlap")]
        min_overlap: usize,
        #[serde(default)]
        include_embedding: bool,
        #[serde(default)]
        memory_type: Option<String>,
    },
    SearchByKeywordsLike {
        query_word: String,
        #[serde(default)]
        filter: Option<Value>,
        #[serde(default)]
        memory_type: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default = "empty_object")]
        search_filter: Value,
        #[serde(default)]
        return_fields: Vec<String>,
    },
    GetByMetadata {
        filters: Value,
        #[serde(default)]
        filter: Option<Value>,
        #[serde(default)]
        status: Option<String>,
    },
    CancelOrganization {
        task_id: String,
        source: String,
    },
    InitializeOrganization {},
    OrganizationPlan {
        task_id: String,
        source: String,
    },
    ReserveOrganization {
        task_id: String,
        source: String,
        plan: Value,
    },
    ApplyOrganization {
        task_id: String,
        source: String,
    },
    ApplyDerived {
        sources: Vec<Value>,
        nodes: Vec<Value>,
        edges: Vec<Value>,
    },
    DeleteBatch {
        ids: Vec<String>,
    },
    RetainLatest {
        memory_type: String,
        keep_latest: usize,
    },
    AddBatchRetaining {
        nodes: Vec<Value>,
        memory_type: String,
        keep_latest: usize,
    },
    GetAll {
        #[serde(default)]
        filter: Option<Value>,
        #[serde(default)]
        memory_type: Option<String>,
        #[serde(default)]
        status: Option<String>,
    },
    AddBatch {
        nodes: Vec<Value>,
    },
    Initialize {},
    Export {},
    Import {
        data: Value,
    },
    Get {
        ids: Vec<String>,
    },
    FeedbackGet {
        ids: Vec<String>,
    },
    FeedbackResult {
        task_id: String,
    },
    ApplyFeedbackPlan {
        task_id: String,
        data: Value,
    },
    Add {
        id: String,
        memory: String,
        metadata: Value,
    },
    Update {
        id: String,
        fields: Value,
    },
    Delete {
        id: String,
    },
    Search {
        embedding: Value,
        #[serde(default)]
        filter: Option<Value>,
        #[serde(default)]
        memory_type: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default = "default_limit")]
        top_k: usize,
    },
    AddEdge {
        source: String,
        target: String,
        edge_type: String,
    },
    DeleteEdge {
        source: String,
        target: String,
        edge_type: String,
    },
    GetEdges {
        source: String,
        edge_type: String,
    },
    Path {
        source: String,
        target: String,
        #[serde(default = "default_depth")]
        depth: usize,
        #[serde(default = "any_edge")]
        edge_type: String,
    },
}
fn empty_object() -> Value {
    json!({})
}
fn default_subgraph_depth() -> usize {
    2
}
fn activated() -> String {
    "activated".into()
}
fn default_overlap() -> usize {
    1
}
fn default_limit() -> usize {
    5
}
fn default_depth() -> usize {
    3
}
fn any_edge() -> String {
    "ANY".into()
}
impl Request {
    fn write(&self) -> bool {
        matches!(
            self,
            Self::Add { .. }
                | Self::CreateIndex { .. }
                | Self::CreateFulltextIndex { .. }
                | Self::DeleteNodeByPrams { .. }
                | Self::DeleteNodeByMemCubeId { .. }
                | Self::RecoverMemoryByMemCubeId { .. }
                | Self::Optimize { .. }
                | Self::ReserveOptimizationGroup { .. }
                | Self::ApplyOptimizationGroup { .. }
                | Self::CompleteOptimization { .. }
                | Self::EnqueueOptimize { .. }
                | Self::RegisterOptimizationTask { .. }
                | Self::CancelOptimization { .. }
                | Self::ReserveOptimization { .. }
                | Self::Clear { .. }
                | Self::AddBatchWithOutbox { .. }
                | Self::AcknowledgeOrganizationTask { .. }
                | Self::CancelOrganization { .. }
                | Self::InitializeOrganization { .. }
                | Self::ReserveOrganization { .. }
                | Self::ApplyOrganization { .. }
                | Self::ApplyDerived { .. }
                | Self::DeleteBatch { .. }
                | Self::RetainLatest { .. }
                | Self::AddBatchRetaining { .. }
                | Self::AddBatch { .. }
                | Self::ApplyFeedbackPlan { .. }
                | Self::Initialize { .. }
                | Self::Import { .. }
                | Self::Update { .. }
                | Self::Delete { .. }
                | Self::AddEdge { .. }
                | Self::DeleteEdge { .. }
        )
    }
}
fn parse(input: &str, allow_write: bool) -> Result<Request, String> {
    if input.len() > 16 * 1024 * 1024 {
        return Err(t("cli.memosPolardbRuntime.requestExceedsLimit"));
    }
    let request: Request =
        serde_json::from_str(input).map_err(|_| t("cli.memosPolardbRuntime.invalidRequest"))?;
    if request.write() && !allow_write {
        return Err(t("cli.memosPolardbRuntime.writesDisabled"));
    }
    Ok(request)
}
pub fn execute(context: &CliContext, input: &str) -> Result<String, String> {
    let request = parse(input, context.allow_write)?;
    if let Request::Optimize {
        cube_id,
        slot,
        memory_type,
        candidate_limit,
        task_id,
    }
    | Request::EnqueueOptimize {
        cube_id,
        slot,
        memory_type,
        candidate_limit,
        task_id,
    } = &request
    {
        return serde_json::to_string(&crate::memos_polardb_cube::execute_optimization(
            context,
            cube_id,
            slot,
            memory_type,
            *candidate_limit,
            task_id.as_deref(),
            matches!(request, Request::EnqueueOptimize { .. }),
        )?)
        .map_err(|_| t("cli.memosPolardbRuntime.serializeOptimizerResult"));
    }
    let raw = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryGraph")
        .ok_or_else(|| t("cli.memosPolardbRuntime.memoryGraphMissing"))?;
    let GraphDBConfigFactory::PolarDB(config) =
        GraphDBConfigFactory::parse(raw, &context.workspace_root)?
    else {
        return Err(t("cli.memosPolardbRuntime.requiresPolardbBackend"));
    };
    let auto_create = config.auto_create;
    if auto_create && !context.allow_write {
        return Err(t("cli.memosPolardbRuntime.autoCreateRequiresWrites"));
    }
    let scope: CubeScope = serde_json::from_value(
        context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubeScope")
            .cloned()
            .ok_or_else(|| t("cli.memosPolardbRuntime.scopeRequired"))?,
    )
    .map_err(|_| t("cli.memosPolardbRuntime.invalidScope"))?;
    // auto_create performs DDL even for an otherwise read-only request.
    // A shared read grant must never authorize that initialization.
    crate::memory::validate_graph_scope_access(
        context,
        &scope.user_id,
        &scope.mem_cube_id,
        request.write() || auto_create,
    )?;
    let tenant = config
        .user_name
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| scope.user_id.clone());
    let connection = ConnectionConfig {
        host: config.host,
        port: u16::try_from(config.port).map_err(|_| t("cli.memosPolardbRuntime.invalidPort"))?,
        user: config.user,
        password: config.password,
        schema: format!("{}_graph", config.db_name),
        database: config.db_name,
        dimension: usize::try_from(config.embedding_dimension)
            .map_err(|_| t("cli.memosPolardbRuntime.invalidDimension"))?,
        max_connections: u32::try_from(config.maxconn)
            .map_err(|_| t("cli.memosPolardbRuntime.invalidPoolSize"))?,
    };
    let guard = crate::runtime::model_api_network_guard(context);
    let timeout = context.timeout;
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| t("cli.memosPolardbRuntime.initRuntimeFailed"))?
            .block_on(async move {
                let graph =
                    PolarDbGraph::connect(connection, tenant, scope, guard, timeout).await?;
                if auto_create && !matches!(&request, Request::Initialize {}) {
                    graph.initialize().await?;
                }
                let output = match request {
                    Request::Optimize {..} | Request::EnqueueOptimize {..}=>return Err(t("cli.memosPolardbRuntime.optimizerThroughCube")),
                    Request::ReserveOptimizationGroup {task_id,group_index,plan}=>graph.reserve_optimization_group(&task_id,group_index,&plan).await?,
                    Request::ApplyOptimizationGroup {task_id,group_index}=>graph.apply_optimization_group(&task_id,group_index).await?,
                    Request::CompleteOptimization {task_id}=>graph.complete_optimization(&task_id).await?,
                    Request::CancelOptimization {task_id,memory_type}=>{
                        graph.initialize_organization_journal().await?;
                        graph.cancel_optimization(&task_id,&memory_type).await?
                    }
                    Request::OptimizationRecord {task_id}=>json!(graph.optimization_record(&task_id).await?),
                    Request::CreateIndex {}=>graph.create_indexes().await?,
                    Request::CreateFulltextIndex { tsvector_field, tsquery_config }=>graph.create_fulltext_index(&tsvector_field, &tsquery_config).await?,
                    Request::DeleteNodeByPrams {memory_ids,file_ids,filter}=>json!({"deleted":graph.delete_nodes_by_params(&memory_ids,&file_ids,filter.as_ref()).await?}),
                    Request::DeleteNodeByMemCubeId {delete_record_id,hard_delete}=>json!({"deleted":graph.delete_cube_memories(&delete_record_id,hard_delete).await?}),
                    Request::RecoverMemoryByMemCubeId {delete_record_id}=>json!({"recovered":graph.recover_cube_memories(&delete_record_id).await?}),
                    Request::SearchByFulltext(request)=>json!(graph.search_by_fulltext(request.options(true)).await?),
                    Request::SearchByKeywordsTfidf(request)=>json!(graph.search_by_fulltext(request.options(false)).await?),
                    Request::RegisterOptimizationTask {task_id,memory_type}=>{
                        graph.initialize_organization_journal().await?;
                        graph.register_optimization_task(&task_id,&memory_type).await?
                    }
                    Request::ReserveOptimization {task_id,memory_type,manifest}=>{
                        graph.initialize_organization_journal().await?;
                        graph.reserve_optimization(&task_id,&memory_type,&manifest).await?
                    }
                    Request::EdgeExists {source,target,edge_type}=>json!(graph.edge_exists(&source,&target,&edge_type).await?),
                    Request::OptimizationCandidates {memory_type,include_embedding}=>json!(graph.optimization_candidates(&memory_type,include_embedding).await?),
                    Request::ChildrenWithEmbeddings {id}=>json!(graph.get_children_with_embeddings(&id).await?),
                    Request::Subgraph {center_id,depth,center_status}=>graph.get_subgraph(&center_id,depth,&center_status).await?,
                    Request::CountNodes { memory_type,status,filter,include_deleted } => json!({"count":graph.count_nodes(memory_type.as_deref(),status.as_deref(),filter.as_ref(),include_deleted).await?}),
                    Request::GetGroupedCounts {group_fields,filter,include_deleted} => json!(graph.get_grouped_counts(&group_fields,filter.as_ref(),include_deleted).await?),
                    Request::Clear {} => json!({"deleted":graph.clear().await?}),
                    Request::OrganizationCancelled { task_id, source } => {
                        json!(graph.organization_cancelled(&task_id, &source).await?)
                    }
                    Request::AddBatchWithOutbox {
                        nodes,
                        tasks,
                        memory_type,
                        keep_latest,
                    } => {
                        let retention = match (memory_type.as_deref(), keep_latest) {
                            (None, None) => None,
                            (Some(kind), Some(keep)) => Some((kind, keep)),
                            _ => {
                                return Err(t("cli.memosPolardbRuntime.retentionTogether"));
                            }
                        };
                        graph.initialize_organization_journal().await?;
                        graph
                            .add_nodes_with_outbox(&nodes, &tasks, retention)
                            .await?
                    }
                    Request::PendingOrganizationTasks { limit } => {
                        json!(graph.pending_organization_tasks(limit).await?)
                    }
                    Request::AcknowledgeOrganizationTask { payload } => {
                        graph.acknowledge_organization_task(&payload).await?;
                        json!({"acknowledged":true})
                    }
                    Request::NeighborsByTag {
                        tags,
                        exclude_ids,
                        top_k,
                        min_overlap,
                        include_embedding,
                        memory_type,
                    } => {
                        json!(
                            graph
                                .get_neighbors_by_tag(
                                    &tags,
                                    &exclude_ids,
                                    top_k,
                                    min_overlap,
                                    include_embedding,
                                    memory_type.as_deref()
                                )
                                .await?
                        )
                    }
                    Request::SearchByKeywordsLike {
                        query_word,
                        filter,
                        memory_type,
                        status,
                        search_filter,
                        return_fields,
                    } => {
                        json!(
                            graph
                                .search_by_keywords_like_filtered(
                                    &query_word,
                                    memory_type.as_deref(),
                                    status.as_deref(),
                                    &search_filter,
                                    &return_fields,
                                    filter.as_ref()
                                )
                                .await?
                        )
                    }
                    Request::GetByMetadata {
                        filters,
                        status,
                        filter,
                    } => {
                        json!(
                            graph
                                .get_by_metadata_filtered(
                                    &filters,
                                    status.as_deref(),
                                    filter.as_ref()
                                )
                                .await?
                        )
                    }
                    Request::CancelOrganization { task_id, source } => {
                        graph.initialize_organization_journal().await?;
                        graph.cancel_organization(&task_id, &source).await?
                    }
                    Request::InitializeOrganization {} => {
                        graph.initialize_organization_journal().await?;
                        json!({"initialized":true})
                    }
                    Request::OrganizationPlan { task_id, source } => {
                        json!(graph.organization_plan(&task_id, &source).await?)
                    }
                    Request::ReserveOrganization {
                        task_id,
                        source,
                        plan,
                    } => {
                        graph
                            .reserve_organization_plan(&task_id, &source, &plan)
                            .await?
                    }
                    Request::ApplyOrganization { task_id, source } => {
                        graph.apply_organization_plan(&task_id, &source).await?
                    }
                    Request::ApplyDerived {
                        sources,
                        nodes,
                        edges,
                    } => graph.apply_derived_plan(&sources, &nodes, &edges).await?,
                    Request::DeleteBatch { ids } => {
                        json!({"deleted":graph.delete_nodes(&ids).await?})
                    }
                    Request::RetainLatest {
                        memory_type,
                        keep_latest,
                    } => json!({"deleted":graph.retain_latest(&memory_type,keep_latest).await?}),
                    Request::AddBatchRetaining {
                        nodes,
                        memory_type,
                        keep_latest,
                    } => {
                        graph
                            .add_nodes_retaining(&nodes, &memory_type, keep_latest)
                            .await?
                    }
                    Request::GetAll {
                        filter,
                        memory_type,
                        status,
                    } => json!(
                        graph
                            .get_all_filtered(
                                memory_type.as_deref(),
                                status.as_deref(),
                                filter.as_ref()
                            )
                            .await?
                    ),
                    Request::AddBatch { nodes } => {
                        json!({"written":graph.add_nodes(&nodes).await?})
                    }
                    Request::Initialize {} => {
                        graph.initialize().await?;
                        json!({"initialized":true})
                    }
                    Request::Export {} => graph.export_graph().await?,
                    Request::Import { data } => graph.import_graph(&data).await?,
                    Request::Get { ids } => json!(graph.get_nodes(&ids).await?),
                    Request::FeedbackGet { ids } => json!(graph.feedback_nodes(&ids).await?),
                    Request::FeedbackResult { task_id } => json!(graph.feedback_result(&task_id).await?),
                    Request::ApplyFeedbackPlan { task_id, data } => graph.apply_feedback_plan(&task_id,
                        data["updates"].as_array().ok_or_else(|| t("cli.memosPolardbRuntime.feedbackUpdatesMissing"))?,
                        data["additions"].as_array().ok_or_else(|| t("cli.memosPolardbRuntime.feedbackAdditionsMissing"))?).await?,
                    Request::GetUserNamesByMemoryIds {memory_ids}=>graph.get_user_names_by_memory_ids(&memory_ids).await?,
                    Request::ExistUserName {user_name}=>graph.exist_user_name(&user_name).await?,
                    Request::Add {
                        id,
                        memory,
                        metadata,
                    } => {
                        graph.add_node(&id, &memory, metadata).await?;
                        json!({"written":1})
                    }
                    Request::Update { id, fields } => {
                        json!({"updated":graph.update_node(&id,fields).await?})
                    }
                    Request::Delete { id } => json!({"deleted":graph.delete_node(&id).await?}),
                    Request::Search {
                        embedding,
                        filter,
                        top_k,
                        memory_type,
                        status,
                    } => {
                        json!(
                            graph
                                .search_by_embedding_with_filter(
                                    &embedding,
                                    top_k,
                                    memory_type.as_deref(),
                                    status.as_deref(),
                                    filter.as_ref()
                                )
                                .await?
                        )
                    }
                    Request::AddEdge {
                        source,
                        target,
                        edge_type,
                    } => json!({"added":graph.add_edge(&source,&target,&edge_type).await?}),
                    Request::DeleteEdge {
                        source,
                        target,
                        edge_type,
                    } => json!({"deleted":graph.delete_edge(&source,&target,&edge_type).await?}),
                    Request::GetEdges { source, edge_type } => {
                        json!(graph.get_edges(&source, &edge_type).await?)
                    }
                    Request::Path {
                        source,
                        target,
                        depth,
                        edge_type,
                    } => json!(graph.get_path(&source, &target, depth, &edge_type).await?),
                };
                serde_json::to_string(&output)
                    .map_err(|_| t("cli.memosPolardbRuntime.serializeResponse"))
            })
    })
    .join()
    .map_err(|_| t("cli.memosPolardbRuntime.workerPanicked"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_read_does_not_authorize_automatic_graph_initialization() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.config.insert("userId".into(), "alice".into());
        context.allow_write = true;
        let session = poem_protocol::SessionId::new("polardb-auto-create-acl").unwrap();
        let owner = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.ensure_memos_identity(&owner).await?;
                store
                    .create_memos_user(&owner, "bob", "Bob", poem_db::memos_users::UserRole::User)
                    .await?;
                store
                    .create_memos_cube(&owner, "cube", "Shared graph", None)
                    .await?;
                store.grant_memos_cube(&owner, "cube", "bob").await
            },
            context.timeout,
        )
        .unwrap();
        context.config.insert("userId".into(), "bob".into());
        assert!(
            crate::memory::validate_graph_scope_access(&context, "alice", "cube", false).is_ok()
        );
        let extra = &mut context.runtime_config.project.legacy_extra;
        extra.insert(
            "memoryCubeScope".into(),
            json!({"user_id":"alice","mem_cube_id":"cube"}),
        );
        extra.insert(
            "memoryGraph".into(),
            json!({"backend":"polardb","config":{
                "host":"127.0.0.1","port":1,"user":"unused","password":"unused",
                "db_name":"unused","embedding_dimension":768,"auto_create":true
            }}),
        );
        for request in [
            json!({"operation":"get","ids":[]}),
            json!({"operation":"export"}),
            json!({"operation":"count_nodes"}),
        ] {
            let error = execute(&context, &request.to_string()).unwrap_err();
            assert!(error.contains("current principal"), "{error}");
        }
    }
    #[test]
    fn command_contract_rejects_untrusted_fields_and_readonly_writes() {
        for request in [
            json!({"operation":"create_fulltext_index","tsvector_field":"properties_tsvector_zh","tsquery_config":"jiebacfg"}),
            json!({"operation":"optimize","cube_id":"c","slot":"text","memory_type":"LongTermMemory","candidate_limit":100}),
            json!({"operation":"reserve_optimization_group","task_id":"t","group_index":0,"plan":{}}),
            json!({"operation":"apply_optimization_group","task_id":"t","group_index":0}),
            json!({"operation":"complete_optimization","task_id":"t"}),
            json!({"operation":"cancel_optimization","task_id":"t","memory_type":"LongTermMemory"}),
            json!({"operation":"reserve_optimization","task_id":"t","memory_type":"LongTermMemory","manifest":{"sources":[],"groups":[]}}),
            json!({"operation":"clear"}),
            json!({"operation":"add_batch_with_outbox","nodes":[],"tasks":[]}),
            json!({"operation":"acknowledge_organization_task","payload":{}}),
            json!({"operation":"cancel_organization","task_id":"t","source":"s"}),
            json!({"operation":"initialize_organization"}),
            json!({"operation":"reserve_organization","task_id":"t","source":"s","plan":{}}),
            json!({"operation":"apply_organization","task_id":"t","source":"s"}),
            json!({"operation":"apply_derived","sources":[],"nodes":[],"edges":[]}),
            json!({"operation":"delete_batch","ids":["a","b"]}),
            json!({"operation":"retain_latest","memory_type":"WorkingMemory","keep_latest":0}),
            json!({"operation":"add_batch_retaining","nodes":[],"memory_type":"WorkingMemory","keep_latest":20}),
            json!({"operation":"add_batch","nodes":[]}),
            json!({"operation":"initialize"}),
            json!({"operation":"add","id":"x","memory":"m","metadata":{}}),
            json!({"operation":"update","id":"x","fields":{}}),
            json!({"operation":"delete","id":"x"}),
            json!({"operation":"import","data":{"nodes":[],"edges":[]}}),
            json!({"operation":"add_edge","source":"x","target":"y","edge_type":"FOLLOWS"}),
            json!({"operation":"delete_edge","source":"x","target":"y","edge_type":"FOLLOWS"}),
        ] {
            assert!(
                matches!(parse(&request.to_string(), false),Err(message) if message.contains("writes disabled"))
            );
            assert!(parse(&request.to_string(), true).is_ok());
        }
        assert!(parse(r#"{"operation":"get","ids":["x"]}"#, false).is_ok());
        assert!(parse(r#"{"operation":"export"}"#, false).is_ok());
        assert!(
            parse(
                r#"{"operation":"optimization_record","task_id":"t"}"#,
                false
            )
            .is_ok()
        );
        assert!(
            parse(
                r#"{"operation":"edge_exists","source":"a","target":"b","edge_type":"PARENT"}"#,
                false
            )
            .is_ok()
        );
        assert!(parse(r#"{"operation":"optimization_candidates","memory_type":"LongTermMemory","include_embedding":true}"#, false).is_ok());
        assert!(parse(r#"{"operation":"subgraph","center_id":"root"}"#, false).is_ok());
        assert!(
            parse(
                r#"{"operation":"children_with_embeddings","id":"root"}"#,
                false
            )
            .is_ok()
        );
        assert!(
            parse(
                r#"{"operation":"pending_organization_tasks","limit":100}"#,
                false
            )
            .is_ok()
        );
        let keyword = parse(
            r#"{"operation":"search_by_keywords_like","query_word":"%hello_%"}"#,
            false,
        )
        .unwrap();
        let Request::SearchByKeywordsLike {
            search_filter,
            return_fields,
            status,
            ..
        } = keyword
        else {
            panic!("wrong keyword operation")
        };
        assert_eq!(search_filter, json!({}));
        assert!(return_fields.is_empty());
        assert!(status.is_none());
        assert!(parse(r#"{"operation":"search_by_keywords_like","query_word":"%x%","user_name":"foreign"}"#, false).is_err());
        for operation in [
            "delete_node_by_mem_cube_id",
            "recover_memory_by_mem_cube_id",
        ] {
            let request = json!({"operation":operation,"delete_record_id":"batch"});
            assert!(parse(&request.to_string(), false).is_err());
            assert!(parse(&request.to_string(), true).is_ok());
            let mut foreign = request;
            foreign["mem_cube_id"] = json!("foreign");
            assert!(parse(&foreign.to_string(), true).is_err());
        }
        for operation in ["delete_node_by_prams", "delete_node_by_params"] {
            let request = json!({"operation":operation,"memory_ids":["a"],"file_ids":["file"],"filter":{"status":"activated"}});
            assert!(parse(&request.to_string(), false).is_err());
            assert!(parse(&request.to_string(), true).is_ok());
            let mut foreign = request;
            foreign["writable_cube_ids"] = json!(["foreign"]);
            assert!(parse(&foreign.to_string(), true).is_err());
        }
        assert!(parse(r#"{"operation":"create_index"}"#, false).is_err());
        assert!(parse(r#"{"operation":"create_index"}"#, true).is_ok());
        assert!(parse(r#"{"operation":"create_index","label":"foreign"}"#, true).is_err());
        assert!(
            parse(
                r#"{"operation":"get_user_names_by_memory_ids","memory_ids":["a","missing"]}"#,
                false
            )
            .is_ok()
        );
        assert!(
            parse(
                r#"{"operation":"exist_user_name","user_name":"tenant"}"#,
                false
            )
            .is_ok()
        );
        assert!(parse(r#"{"operation":"get_user_names_by_memory_ids","memory_ids":[],"user_name":"foreign"}"#, false).is_err());
        let Request::SearchByFulltext(fulltext) = parse(
            r#"{"operation":"search_by_fulltext","query_words":["中文","rust"]}"#,
            false,
        )
        .unwrap() else {
            panic!("wrong fulltext operation")
        };
        assert_eq!(fulltext.options(true).top_k, Some(10));
        assert_eq!(fulltext.options(true).tsquery_config, "jiebacfg");
        let Request::SearchByKeywordsTfidf(keywords) = parse(
            r#"{"operation":"search_by_keywords_tfidf","query_words":["中文"]}"#,
            false,
        )
        .unwrap() else {
            panic!("wrong tfidf operation")
        };
        assert_eq!(keywords.options(false).top_k, None);
        assert_eq!(keywords.options(false).tsquery_config, "jiebaqry");
        assert!(
            parse(
                r#"{"operation":"search_by_fulltext","query_words":[],"user_name":"foreign"}"#,
                false
            )
            .is_err()
        );
        assert!(parse(r#"{"operation":"get_by_metadata","filters":[{"field":"tags","op":"contains","value":"a"}],"status":"activated"}"#, false).is_ok());
        assert!(
            parse(
                r#"{"operation":"get_by_metadata","filters":[],"user_name":"foreign"}"#,
                false
            )
            .is_err()
        );
        assert!(
            parse(
                r#"{"operation":"get_all","memory_type":"WorkingMemory","status":"activated"}"#,
                false
            )
            .is_ok()
        );
        assert!(parse(r#"{"operation":"get","ids":["x"],"host":"evil"}"#, true).is_err());
        assert!(parse(r#"{"operation":"count_nodes"}"#, false).is_ok());
        assert!(
            parse(
                r#"{"operation":"get_grouped_counts","group_fields":["memory_type"]}"#,
                false
            )
            .is_ok()
        );
        assert!(parse(r#"{"operation":"clear","user_name":"foreign"}"#, true).is_err());
        assert!(parse(r#"{"operation":"delete"}"#, true).is_err());
    }
}
