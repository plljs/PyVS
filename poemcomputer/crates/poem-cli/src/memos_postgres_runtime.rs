//! PostgreSQL execution and persistent Cube binding. Credentials and endpoints
//! come exclusively from operator configuration, never from request JSON.
use crate::CliContext;
use poem_api::memos_postgres::{ConnectionConfig, CubeScope, PostgresGraph};
use poem_config::{
    memos_cube_config::MemoryConfigFactory,
    memos_graph_config::{GraphDBConfigFactory, PostgresConfig},
};
use poem_i18n::{t, t_with_params};
use poem_memory::{
    memos::TextualMemoryItem,
    memos_cube::{CubeExtraction, TextualMemoryBackend},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::future::Future;

fn search_include_embedding(
    search: &poem_memory::memos_cube::SearchContext,
    project: &std::collections::BTreeMap<String, Value>,
) -> bool {
    search.include_embedding.unwrap_or_else(|| {
        project
            .get("memorySearchIncludeEmbedding")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    })
}

fn connection(config: &PostgresConfig) -> Result<ConnectionConfig, String> {
    Ok(ConnectionConfig {
        host: config.host.clone(),
        port: u16::try_from(config.port)
            .ok()
            .filter(|p| *p > 0)
            .ok_or(t("cli.memosPostgresRuntime.invalidPort"))?,
        user: config.user.clone(),
        password: config.password.clone(),
        database: config.db_name.clone(),
        schema: config.schema_name.clone(),
        dimension: usize::try_from(config.embedding_dimension)
            .map_err(|_| t("cli.memosPostgresRuntime.invalidDimension"))?,
        max_connections: u32::try_from(config.maxconn)
            .map_err(|_| t("cli.memosPostgresRuntime.invalidPoolSize"))?,
    })
}
fn blocking<T: Send + 'static, F: Future<Output = Result<T, String>> + Send + 'static>(
    future: F,
) -> Result<T, String> {
    // A dedicated thread also permits callers already inside a Tokio runtime.
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| t("cli.memosPostgresRuntime.initRuntimeFailed"))?
            .block_on(future)
    })
    .join()
    .map_err(|_| t("cli.memosPostgresRuntime.workerPanicked"))?
}
async fn connect(
    context: CliContext,
    config: PostgresConfig,
    scope: Option<CubeScope>,
    write: bool,
) -> Result<PostgresGraph, String> {
    if let Some(scope) = &scope {
        crate::memory::validate_graph_scope_access(
            &context,
            &scope.user_id,
            &scope.mem_cube_id,
            write,
        )?;
    }
    let tenant = config
        .user_name
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| scope.as_ref().map(|s| s.user_id.clone()))
        .ok_or(t("cli.memosPostgresRuntime.tenantMissing"))?;
    PostgresGraph::connect(
        connection(&config)?,
        tenant,
        scope,
        crate::runtime::model_api_network_guard(&context),
        context.timeout,
    )
    .await
}
fn configured(context: &CliContext) -> Result<PostgresConfig, String> {
    let value = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryGraph")
        .ok_or(t("cli.memosPostgresRuntime.graphConfigMissing"))?;
    let GraphDBConfigFactory::Postgres(config) =
        GraphDBConfigFactory::parse(value, &context.workspace_root)?
    else {
        return Err(t("cli.memosPostgresRuntime.requiresPostgresBackend"));
    };
    Ok(config)
}
fn scope(context: &CliContext, write: bool) -> Result<Option<CubeScope>, String> {
    let scope: Option<CubeScope> = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope")
        .map(|v| {
            serde_json::from_value(v.clone())
                .map_err(|_| t("cli.memosPostgresRuntime.invalidImmutableScope"))
        })
        .transpose()?;
    if let Some(scope) = &scope {
        let principal = context
            .config
            .get("userId")
            .or_else(|| context.config.get("accountId"))
            .map(String::as_str);
        if principal != Some(scope.user_id.as_str()) {
            return Err(t("cli.memosPostgresRuntime.scopeMismatch"));
        }
        crate::memory::validate_graph_scope_access(
            context,
            &scope.user_id,
            &scope.mem_cube_id,
            write,
        )?;
    }
    Ok(scope)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    nodes: Vec<Value>,
    #[serde(default)]
    fields: Map<String, Value>,
    #[serde(default)]
    filter: Option<Value>,
    #[serde(default)]
    filters: Vec<Value>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    edge_type: Option<String>,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    depth: Option<usize>,
    #[serde(default)]
    embedding: Vec<f64>,
    #[serde(default)]
    top_k: Option<usize>,
    #[serde(default)]
    threshold: Option<f64>,
    #[serde(default)]
    memory_type: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    keep_latest: Option<usize>,
    #[serde(default)]
    file_ids: Vec<String>,
    #[serde(default)]
    include_embedding: bool,
    #[serde(default)]
    group_fields: Vec<String>,
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    cube_id: Option<String>,
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    candidate_limit: Option<usize>,
}
pub fn execute(context: &CliContext, input: &str) -> Result<String, String> {
    if input.len() > 16 * 1024 * 1024 {
        return Err(t("cli.memosPostgresRuntime.requestTooLarge"));
    }
    let request: Request =
        serde_json::from_str(input).map_err(|_| t("cli.memosPostgresRuntime.invalidRequest"))?;
    if matches!(
        request.operation.as_str(),
        "organize" | "enqueue_organize" | "optimize" | "enqueue_optimize" | "cancel_optimize"
    ) {
        let backend = configured_cube_backend(
            context,
            request
                .cube_id
                .as_deref()
                .ok_or(t("cli.memosPostgresRuntime.orgCubeIdRequired"))?,
            request.slot.as_deref().unwrap_or("text"),
        )?;
        let output = if request.operation == "cancel_optimize" {
            backend.writable()?;
            let task = request
                .task_id
                .as_deref()
                .ok_or(t("cli.memosPostgresRuntime.taskIdRequired"))?
                .to_owned();
            let memory_type = request
                .memory_type
                .as_deref()
                .unwrap_or("LongTermMemory")
                .to_owned();
            backend.call(move |graph| async move {
                graph.cancel_optimization(&task, &memory_type).await
            })?
        } else if request.operation == "optimize" {
            backend.optimize(
                request.memory_type.as_deref().unwrap_or("LongTermMemory"),
                request.candidate_limit.unwrap_or(10000),
                request.task_id.as_deref(),
            )?
        } else if request.operation == "enqueue_optimize" {
            backend.enqueue_optimization(
                request.memory_type.as_deref().unwrap_or("LongTermMemory"),
                request.candidate_limit.unwrap_or(10000),
            )?
        } else if request.operation == "enqueue_organize" {
            backend.enqueue_organization(&request.ids, request.top_k.unwrap_or(8))?
        } else {
            backend.organize(
                request
                    .id
                    .as_deref()
                    .ok_or(t("cli.memosPostgresRuntime.orgIdRequired"))?,
                request.top_k.unwrap_or(8),
            )?
        };
        return serde_json::to_string(&output)
            .map_err(|_| t("cli.memosPostgresRuntime.serializeOrgResult"));
    }
    let write = !matches!(
        request.operation.as_str(),
        "get"
            | "feedback_get"
            | "feedback_result"
            | "get_all"
            | "search"
            | "neighbors"
            | "path"
            | "subgraph"
            | "edge_exists"
            | "export"
            | "grouped_counts"
            | "get_by_metadata"
            | "optimization_candidates"
            | "detect_conflicts"
    );
    if write && !context.allow_write {
        return Err(t("cli.memosPostgresRuntime.writesDisabled"));
    }
    let config = configured(context)?;
    let scope = scope(context, write)?;
    let context = context.clone();
    blocking(async move {
        let graph = connect(context, config, scope, write).await?;
        let required = |value: Option<&str>, name: &str| {
            value.map(str::to_owned).ok_or_else(|| {
                t_with_params("cli.memosPostgresRuntime.requiredField", &[("name", name)])
            })
        };
        let output = match request.operation.as_str() {
            "initialize" => {
                graph.initialize().await?;
                json!({"initialized":true})
            }
            "feedback_get" => json!(graph.feedback_nodes(&request.ids).await?),
            "feedback_result" => json!(
                graph
                    .feedback_result(&required(request.task_id.as_deref(), "task_id")?)
                    .await?
            ),
            "apply_feedback_plan" => {
                let data = request
                    .data
                    .as_ref()
                    .ok_or(t("cli.memosPostgresRuntime.feedbackDataMissing"))?;
                graph
                    .apply_feedback_plan(
                        &required(request.task_id.as_deref(), "task_id")?,
                        data["updates"]
                            .as_array()
                            .ok_or(t("cli.memosPostgresRuntime.feedbackUpdatesMissing"))?,
                        data["additions"]
                            .as_array()
                            .ok_or(t("cli.memosPostgresRuntime.feedbackAdditionsMissing"))?,
                    )
                    .await?
            }
            "get" => json!(
                graph
                    .get_nodes(
                        &request
                            .ids
                            .iter()
                            .cloned()
                            .chain(request.id.iter().cloned())
                            .collect::<Vec<_>>(),
                        request.include_embedding
                    )
                    .await?
            ),
            "get_all" => json!(
                graph
                    .get_all(
                        request.memory_type.as_deref(),
                        request.status.as_deref(),
                        request.filter.as_ref(),
                        request.include_embedding
                    )
                    .await?
            ),
            "add" => json!({"written":graph.add_nodes(&request.nodes).await?}),
            "update" => {
                json!({"updated":graph.update_node(&required(request.id.as_deref(),"id")?,&request.fields).await?})
            }
            "delete" => {
                json!({"deleted":graph.delete_by_parameters(&request.ids.iter().cloned().chain(request.id.iter().cloned()).collect::<Vec<_>>(),&request.file_ids,request.filter.as_ref()).await?})
            }
            "clear" => json!({"deleted":graph.clear().await?}),
            "retain_latest" => {
                json!({"deleted":graph.retain_latest(&required(request.memory_type.as_deref(),"memory_type")?,request.keep_latest.unwrap_or(20)).await?})
            }
            "search" => json!(
                graph
                    .search(
                        &request.embedding,
                        request.top_k.unwrap_or(5),
                        request.memory_type.as_deref(),
                        request.status.as_deref(),
                        request.threshold,
                        request.filter.as_ref()
                    )
                    .await?
            ),
            "add_edge" => {
                json!({"added":graph.add_edge(&required(request.source.as_deref(),"source")?,&required(request.target.as_deref(),"target")?,&required(request.edge_type.as_deref(),"edge_type")?).await?})
            }
            "delete_edge" => {
                json!({"deleted":graph.delete_edge(&required(request.source.as_deref(),"source")?,&required(request.target.as_deref(),"target")?,&required(request.edge_type.as_deref(),"edge_type")?).await?})
            }
            "edge_exists" => json!(
                graph
                    .edge_exists(
                        &required(request.source.as_deref(), "source")?,
                        &required(request.target.as_deref(), "target")?,
                        &required(request.edge_type.as_deref(), "edge_type")?
                    )
                    .await?
            ),
            "neighbors" => json!(
                graph
                    .neighbors(
                        &required(request.id.as_deref(), "id")?,
                        &required(request.edge_type.as_deref(), "edge_type")?,
                        request.direction.as_deref().unwrap_or("out")
                    )
                    .await?
            ),
            "path" => json!(
                graph
                    .path(
                        &required(request.source.as_deref(), "source")?,
                        &required(request.target.as_deref(), "target")?,
                        request.depth.unwrap_or(3)
                    )
                    .await?
            ),
            "subgraph" => json!(
                graph
                    .subgraph(
                        &required(request.id.as_deref(), "id")?,
                        request.depth.unwrap_or(2)
                    )
                    .await?
            ),
            "grouped_counts" => json!(
                graph
                    .grouped_counts(&request.group_fields, request.filter.as_ref())
                    .await?
            ),
            "get_by_metadata" => json!(
                graph
                    .get_by_metadata(&request.filters, request.status.as_deref())
                    .await?
            ),
            "optimization_candidates" => json!(
                graph
                    .optimization_candidates(
                        &required(request.memory_type.as_deref(), "memory_type")?,
                        request.include_embedding
                    )
                    .await?
            ),
            "export" => graph.export_graph(request.include_embedding).await?,
            "import" => {
                graph
                    .import_graph(
                        request
                            .data
                            .as_ref()
                            .ok_or(t("cli.memosPostgresRuntime.importDataRequired"))?,
                    )
                    .await?
            }
            "detect_conflicts" => json!(graph.detect_conflicts()),
            "deduplicate" => {
                graph.deduplicate_nodes();
                Value::Null
            }
            "merge" => json!(graph.merge_nodes(
                &required(request.source.as_deref(), "source")?,
                &required(request.target.as_deref(), "target")?
            )?),
            _ => return Err(t("cli.memosPostgresRuntime.unknownOperation")),
        };
        graph.close().await;
        serde_json::to_string(&output).map_err(|_| t("cli.memosPostgresRuntime.serializeResult"))
    })
}

/// Route Cube-local operations using operator configuration even when the
/// legacy workspace-wide memoryGraph setting is absent or uses another backend.
pub fn handles_cube_request(context: &CliContext, input: &str) -> bool {
    let Ok(request) = serde_json::from_str::<Value>(input) else {
        return false;
    };
    if !matches!(
        request["operation"].as_str(),
        Some("organize" | "enqueue_organize" | "optimize" | "enqueue_optimize" | "cancel_optimize")
    ) {
        return false;
    }
    let Some(cube) = request["cube_id"].as_str() else {
        return false;
    };
    let slot = match request["slot"].as_str().unwrap_or("text") {
        "text" => "text_mem",
        "preference" => "pref_mem",
        _ => return false,
    };
    let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(|v| v.get(cube))
    else {
        return false;
    };
    value[slot]["config"]["graph_db"]["backend"].as_str() == Some("postgres")
}

fn validate_optimization(scope: &str, limit: usize) -> Result<(), String> {
    if !matches!(scope, "LongTermMemory" | "UserMemory") || !(20..=10000).contains(&limit) {
        return Err(t("cli.memosPostgresRuntime.optimizationRequirements"));
    }
    Ok(())
}

fn configured_cube_backend(
    context: &CliContext,
    cube: &str,
    slot: &str,
) -> Result<PostgresCubeBackend, String> {
    let value = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(|v| v.get(cube))
        .ok_or(t("cli.memosPostgresRuntime.cubeNotConfigured"))?;
    let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
        value,
        &std::env::vars().collect(),
        &context.workspace_root,
    )?;
    let session = crate::memory::current_memory_session_id(context).map_err(|e| e.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    if config.settings.cube_id != cube
        || access.user_id.as_deref() != Some(config.settings.user_id.as_str())
    {
        return Err(t("cli.memosPostgresRuntime.orgCubeOwnershipMismatch"));
    }
    let component = match slot {
        "text" => &config.text_mem,
        "preference" => &config.pref_mem,
        _ => return Err(t("cli.memosPostgresRuntime.invalidOrgSlot")),
    };
    if !matches!(component.backend.as_str(), "tree_text" | "simple_tree_text") {
        return Err(t("cli.memosPostgresRuntime.orgRequiresTree"));
    }
    PostgresCubeBackend::new(context, component, &config.settings.user_id, cube)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrganizationTask {
    cube_id: String,
    slot: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    top_k: usize,
    target_binding: String,
    #[serde(default)]
    memory_type: Option<String>,
    #[serde(default)]
    candidate_limit: Option<usize>,
}
/// Queue data selects an operator-registered component, never a connection
/// string. Re-resolve permissions and target identity on every delivery.
pub struct OptimizationHandler(pub CliContext);
pub(crate) fn fence_scheduler_cancellation(
    context: &CliContext,
    message: &poem_memory::memos_scheduler::ScheduleMessageItem,
) -> Result<(), String> {
    message.validate()?;
    if matches!(
        message.label.as_str(),
        "polardb_organize" | "polardb_optimize"
    ) {
        return crate::memos_polardb_cube::fence_scheduler_cancellation(context, message);
    }
    if message.label != "postgres_optimize" {
        return Ok(());
    }
    if !context.allow_write {
        return Err(t("cli.memosPostgresRuntime.cancelWritesDisabled"));
    }
    let request: OrganizationTask = serde_json::from_str(&message.content)
        .map_err(|_| t("cli.memosPostgresRuntime.invalidCancelPayload"))?;
    let session =
        poem_protocol::SessionId::new(message.session_id.clone()).map_err(|e| e.to_string())?;
    let access = crate::memory::memory_access_context(context, &session);
    if access.workspace_id != message.mem_cube_id
        || access.user_id.as_deref() != Some(message.user_id.as_str())
    {
        return Err(t("cli.memosPostgresRuntime.cancelScopeMismatch"));
    }
    let mut execution = context.clone();
    execution
        .config
        .insert("currentSessionId".into(), message.session_id.clone());
    let backend = configured_cube_backend(&execution, &request.cube_id, &request.slot)?;
    if backend.target_binding() != request.target_binding {
        return Err(t("cli.memosPostgresRuntime.cancelTargetChanged"));
    }
    let memory_type = request
        .memory_type
        .ok_or(t("cli.memosPostgresRuntime.memoryTypeMissing"))?;
    let id = message.item_id.clone();
    backend.call(move |graph| async move {
        graph
            .request_optimization_cancellation(&id, &memory_type)
            .await
    })
}
impl poem_memory::memos_dispatcher::MessageHandler for OptimizationHandler {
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
            message.validate()?;
            if message.label != "postgres_optimize" {
                return Err(t("cli.memosPostgresRuntime.invalidCancelLabel"));
            }
            let request: OrganizationTask = serde_json::from_str(&message.content)
                .map_err(|_| t("cli.memosPostgresRuntime.invalidCancelPayload"))?;
            let session = poem_protocol::SessionId::new(message.session_id.clone())
                .map_err(|e| e.to_string())?;
            let access = crate::memory::memory_access_context(&self.0, &session);
            if access.workspace_id != message.mem_cube_id
                || access.user_id.as_deref() != Some(message.user_id.as_str())
            {
                return Err(t("cli.memosPostgresRuntime.cancelScopeMismatch"));
            }
            let mut context = self.0.clone();
            context
                .config
                .insert("currentSessionId".into(), message.session_id.clone());
            let backend = configured_cube_backend(&context, &request.cube_id, &request.slot)?;
            if backend.target_binding() != request.target_binding {
                return Err(t("cli.memosPostgresRuntime.cancelTargetChanged"));
            }
            let id = message.item_id.clone();
            if backend.call(move |graph| async move { graph.optimization_cancelled(&id).await })? {
                cancelled.push(message.item_id.clone());
            }
        }
        Ok(cancelled)
    }
}
pub fn handle_organization_tasks(
    context: &CliContext,
    messages: &[poem_memory::memos_scheduler::ScheduleMessageItem],
) -> Result<Value, String> {
    if !context.allow_write {
        return Err(t("cli.memosPostgresRuntime.orgWritesDisabled"));
    }
    let mut bound = Vec::new();
    for message in messages {
        message.validate()?;
        if !matches!(
            message.label.as_str(),
            "postgres_organize" | "postgres_optimize"
        ) || message.content.len() > 65536
        {
            return Err(t("cli.memosPostgresRuntime.invalidOrgTask"));
        }
        let request: OrganizationTask = serde_json::from_str(&message.content)
            .map_err(|_| t("cli.memosPostgresRuntime.invalidOrgPayload"))?;
        if message.label == "postgres_optimize" {
            validate_optimization(
                request
                    .memory_type
                    .as_deref()
                    .ok_or(t("cli.memosPostgresRuntime.memoryTypeMissing"))?,
                request
                    .candidate_limit
                    .ok_or(t("cli.memosPostgresRuntime.candidateLimitMissing"))?,
            )?;
        } else if request.id.trim().is_empty() || !(1..=100).contains(&request.top_k) {
            return Err(t("cli.memosPostgresRuntime.invalidOrgNodeTopK"));
        }
        let session =
            poem_protocol::SessionId::new(message.session_id.clone()).map_err(|e| e.to_string())?;
        let access = crate::memory::memory_access_context(context, &session);
        if access.user_id.as_deref() != Some(message.user_id.as_str())
            || access.workspace_id != message.mem_cube_id
        {
            return Err(t("cli.memosPostgresRuntime.orgTaskOwnershipMismatch"));
        }
        let mut execution = context.clone();
        execution
            .config
            .insert("currentSessionId".into(), message.session_id.clone());
        let backend = configured_cube_backend(&execution, &request.cube_id, &request.slot)?;
        if backend.target_binding() != request.target_binding {
            return Err(t("cli.memosPostgresRuntime.queuedTargetChanged"));
        }
        bound.push((
            message.item_id.clone(),
            message.label.clone(),
            request,
            backend,
        ));
    }
    let mut results = Vec::new();
    for (task, label, request, backend) in bound {
        let result = if label == "postgres_optimize" {
            backend.optimize(
                request.memory_type.as_deref().unwrap(),
                request.candidate_limit.unwrap(),
                Some(&task),
            )?
        } else {
            backend.organize_with_task(&request.id, request.top_k, Some(&task))?
        };
        results.push(json!({"task_id":task,"result":result}));
    }
    Ok(json!(results))
}

/// Re-publish unsent transactional outbox entries before the shared worker
/// claims tasks. No in-memory notification is needed after a process crash.
/// Atomically enqueue both memory scopes for every owned operator-bound tree
/// slot. Target validation does not open a PostgreSQL connection.
pub fn enqueue_periodic_optimization(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    settings: &poem_config::memory_scheduler::MemorySchedulerSettings,
    now: i64,
) -> Result<bool, crate::CliError> {
    let failure = |reason: String| crate::CliError::Config { reason };
    if !context.allow_write
        || !settings.enabled
        || !settings.graph_optimization
        || settings.graph_optimization_target != "postgres"
        || crate::memory::memory_mode(context)? != "memos"
    {
        return Ok(false);
    }
    let Some(cubes) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubes")
        .and_then(Value::as_object)
    else {
        return Err(failure(t("cli.memosPostgresRuntime.periodicRequiresCubes")));
    };
    let access = crate::memory::memory_access_context(context, session);
    let mut execution = context.clone();
    execution
        .config
        .insert("currentSessionId".into(), session.as_str().into());
    let mut tasks = Vec::new();
    for (id, value) in cubes {
        // Other owners' configuration must never produce tasks for this caller.
        if value["user_id"].as_str() != access.user_id.as_deref() {
            continue;
        }
        for (slot, field) in [("text", "text_mem"), ("preference", "pref_mem")] {
            if value[field]["config"]["graph_db"]["backend"] != "postgres" {
                continue;
            }
            let backend = configured_cube_backend(&execution, id, slot).map_err(failure)?;
            for scope in ["LongTermMemory", "UserMemory"] {
                let message: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(json!({
                    "user_id":access.user_id,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),
                    "label":"postgres_optimize","content":json!({"cube_id":id,"slot":slot,
                        "memory_type":scope,"candidate_limit":10000,"target_binding":backend.target_binding()}).to_string(),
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
        .map_err(|_| failure(t("cli.memosPostgresRuntime.invalidInterval")))?;
    crate::memory::run_memory_async(
        async move {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store
                .enqueue_due_structure_optimization(&access, &cube, now, interval, &tasks)
                .await
        },
        context.timeout,
    )
}

pub fn flush_configured_organization_outboxes(context: &CliContext) -> Result<usize, String> {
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
    let mut submitted = 0;
    for (id, value) in cubes {
        let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
            value,
            &std::env::vars().collect(),
            &context.workspace_root,
        )?;
        if access.user_id.as_deref() != Some(config.settings.user_id.as_str()) {
            continue;
        }
        if config.settings.cube_id != *id {
            return Err(t("cli.memosPostgresRuntime.registeredIdMismatch"));
        }
        for component in [&config.text_mem, &config.pref_mem] {
            if component
                .tree
                .as_ref()
                .is_some_and(|tree| matches!(&tree.graph_db, GraphDBConfigFactory::Postgres(_)))
            {
                submitted +=
                    PostgresCubeBackend::new(context, component, &config.settings.user_id, id)?
                        .flush_organization_outbox()?;
            }
        }
    }
    Ok(submitted)
}

/// Persistent backend for operator-configured PostgreSQL tree Cube slots.
pub struct PostgresCubeBackend {
    context: CliContext,
    config: PostgresConfig,
    scope: CubeScope,
    reader: Value,
    working_limit: usize,
    reorganize: bool,
    durable: bool,
    cleanup_working: bool,
    component: Value,
}
// Share the existing Rust hybrid-recall algorithms with this persistent backend.
// Every branch opens through call_with_access, retaining live Cube authorization.
impl poem_memory::memos_structured_recall::StructuredGraphStore for PostgresCubeBackend {
    fn ids_by_metadata(
        &self,
        filters: &Value,
        user_name: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<String>, String> {
        self.check_recall_tenant(user_name)?;
        let filters = filters
            .as_array()
            .ok_or(t("cli.memosPostgresRuntime.metadataFiltersNotList"))?
            .clone();
        let status = status.map(str::to_owned);
        self.call_with_access(false, move |graph| async move {
            graph.get_by_metadata(&filters, status.as_deref()).await
        })
    }
    fn get_nodes(
        &self,
        ids: &[String],
        include_embedding: bool,
        user_name: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(user_name)?;
        let ids = ids.to_vec();
        self.call_with_access(false, move |graph| async move {
            graph.get_nodes(&ids, include_embedding).await
        })
    }
}
impl poem_memory::memos_vector_recall::VectorRecallStore for PostgresCubeBackend {
    fn search(
        &self,
        vector: &[f64],
        request: &poem_memory::memos_vector_recall::VectorRecallRequest,
        priority: Option<&Value>,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        self.check_recall_tenant(request.cube_name.as_deref())?;
        let vector = vector.to_vec();
        let kind = request.memory_scope.clone();
        let status = request.status.clone();
        let top_k = request.top_k;
        let conditions = match (request.search_filter.as_ref(), priority) {
            (Some(filter), Some(priority)) => Some(json!({"and":[filter, priority]})),
            (Some(filter), None) => Some(filter.clone()),
            (None, Some(priority)) => Some(priority.clone()),
            (None, None) => None,
        };
        self.call_with_access(false, move |graph| async move {
            graph
                .search(
                    &vector,
                    top_k,
                    Some(&kind),
                    Some(&status),
                    None,
                    conditions.as_ref(),
                )
                .await
        })
    }
    fn get_nodes(
        &self,
        ids: &[String],
        request: &poem_memory::memos_vector_recall::VectorRecallRequest,
    ) -> Result<Vec<Value>, String> {
        self.check_recall_tenant(request.cube_name.as_deref())?;
        poem_memory::memos_structured_recall::StructuredGraphStore::get_nodes(
            self,
            ids,
            request.include_embedding,
            request.user_name.as_deref(),
        )
    }
}
impl poem_memory::memos_bound_retriever::WorkingMemoryStore for PostgresCubeBackend {
    fn working_memories(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        self.check_recall_tenant(request.user_name.as_deref())?;
        let conditions = request.search_filter.clone();
        let embedding = request.include_embedding;
        self.call_with_access(false, move |graph| async move {
            graph
                .get_all(
                    Some("WorkingMemory"),
                    Some("activated"),
                    conditions.as_ref(),
                    embedding,
                )
                .await?
                .into_iter()
                .map(Self::item)
                .collect()
        })
    }
}
impl PostgresCubeBackend {
    /// Run the shared graph/vector/BM25/working algorithms against this Cube.
    /// The caller supplies the parsed fast/fine task and its query embeddings.
    pub fn recall_hybrid(
        &self,
        request: &poem_memory::memos_graph_recall::RecallRequest,
        bm25: Option<&poem_memory::memos_bm25::NodeSearcher>,
    ) -> Result<Vec<TextualMemoryItem>, String> {
        use poem_memory::memos_graph_recall::{RecallBackend, RecallBranch, RecallRequest};
        self.check_recall_tenant(request.user_name.as_deref())?;
        if request.top_k > 10000 {
            return Err(t("cli.memosPostgresRuntime.recallLimitExceeded"));
        }
        // Validate before launching any branch or requesting model/vector work.
        if request.memory_scope != "WorkingMemory" {
            serde_json::from_value::<poem_memory::memos_structured_recall::ParsedTaskGoal>(
                request.parsed_goal.clone(),
            )
            .map_err(|e| {
                t_with_params(
                    "cli.memosPostgresRuntime.invalidParsedTask",
                    &[("error", e.to_string().as_str())],
                )
            })?;
        }
        struct Backend<'a> {
            cube: &'a PostgresCubeBackend,
            bm25: Option<&'a poem_memory::memos_bm25::NodeSearcher>,
        }
        impl RecallBackend for Backend<'_> {
            fn recall(
                &self,
                branch: RecallBranch,
                request: &RecallRequest,
            ) -> Result<Vec<TextualMemoryItem>, String> {
                let goal = || {
                    serde_json::from_value::<poem_memory::memos_structured_recall::ParsedTaskGoal>(
                        request.parsed_goal.clone(),
                    )
                    .map_err(|e| e.to_string())
                };
                match branch {
                    RecallBranch::Working => {
                        poem_memory::memos_bound_retriever::WorkingMemoryStore::working_memories(
                            self.cube, request,
                        )
                    }
                    RecallBranch::Graph => poem_memory::memos_structured_recall::retrieve(
                        self.cube,
                        &goal()?,
                        &request.memory_scope,
                        request.user_name.as_deref(),
                        request.include_embedding,
                        request.use_fast_graph,
                    ),
                    RecallBranch::Vector => poem_memory::memos_vector_recall::retrieve(
                        self.cube,
                        &poem_memory::memos_vector_recall::VectorRecallRequest {
                            vectors: request.query_embedding.clone(),
                            memory_scope: request.memory_scope.clone(),
                            top_k: request.top_k,
                            max_num: 20,
                            status: "activated".into(),
                            cube_name: None,
                            user_name: request.user_name.clone(),
                            search_filter: request.search_filter.clone(),
                            search_priority: request.search_priority.clone(),
                            include_embedding: request.include_embedding,
                            lightweight: false,
                        },
                    ),
                    RecallBranch::Bm25 => poem_memory::memos_bm25::recall_from_graph(
                        self.cube,
                        self.bm25,
                        &poem_memory::memos_bm25::GraphRecallRequest {
                            query: &request.query,
                            goal: &goal()?,
                            memory_scope: &request.memory_scope,
                            user_name: request.user_name.as_deref(),
                            search_filter: request.id_filter.as_ref(),
                            top_k: request.top_k,
                            include_embedding: request.include_embedding,
                        },
                    ),
                    RecallBranch::Fulltext => {
                        Err(t("cli.memosPostgresRuntime.fulltextUnsupported"))
                    }
                }
            }
        }
        poem_memory::memos_graph_recall::retrieve(
            &Backend { cube: self, bm25 },
            request,
            bm25.is_some(),
        )
    }
    fn check_recall_tenant(&self, user_name: Option<&str>) -> Result<(), String> {
        if user_name.is_some_and(|name| self.config.user_name.as_deref() != Some(name)) {
            return Err(t("cli.memosPostgresRuntime.recallTenantMismatch"));
        }
        Ok(())
    }
    pub fn new(
        context: &CliContext,
        component: &MemoryConfigFactory,
        owner: &str,
        cube: &str,
    ) -> Result<Self, String> {
        let settings = component
            .tree
            .as_ref()
            .ok_or(t("cli.memosPostgresRuntime.treeSettingsMissing"))?;
        let GraphDBConfigFactory::Postgres(config) = &settings.graph_db else {
            return Err(t("cli.memosPostgresRuntime.cubeRequiresPostgresBackend"));
        };
        let mode = settings.settings.mode.as_deref().unwrap_or("sync");
        if !matches!(mode, "sync" | "async" | "durable") {
            return Err(t("cli.memosPostgresRuntime.treeModeInvalid"));
        }
        let reader = json!({"backend":"simple_struct","config":{
            "llm":component.extractor_llm.as_ref().ok_or(t("cli.memosPostgresRuntime.cubeExtractorMissing"))?.to_value(),
            "embedder":component.embedder.as_ref().ok_or(t("cli.memosPostgresRuntime.cubeEmbedderMissing"))?.to_value(),
            "chunker":{"backend":"markdown","config":{}}}});
        let mut execution = context.clone();
        execution
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryRecallLlm".into(), settings.dispatcher_llm.to_value());
        execution.runtime_config.project.legacy_extra.insert(
            "memorySearchStrategy".into(),
            json!(settings.settings.search_strategy),
        );
        execution.runtime_config.project.legacy_extra.insert(
            "memorySearchIncludeEmbedding".into(),
            json!(settings.settings.include_embedding.unwrap_or(false)),
        );
        execution
            .runtime_config
            .project
            .legacy_extra
            .remove("memoryInternet");
        if let Some(internet) = &settings.internet_retriever {
            execution
                .runtime_config
                .project
                .legacy_extra
                .insert("memoryInternet".into(), internet.to_value());
        }
        execution
            .runtime_config
            .project
            .legacy_extra
            .remove("memoryReranker");
        if let Some(reranker) = &settings.reranker {
            execution
                .runtime_config
                .project
                .legacy_extra
                .insert("memoryReranker".into(), reranker.to_value());
        } else {
            execution.runtime_config.project.legacy_extra.insert("memoryReranker".into(), json!({"backend":"cosine_local","config":{"level_weights":{"topic":1.0,"concept":1.0,"fact":1.0},"level_field":"background"}}));
        }
        execution
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubeReader".into(), reader.clone());
        // Derive the embedding binding from this Cube, never from a different
        // Cube's inherited memoryEmbedding setting.
        let mut reader_context = execution.clone();
        reader_context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), reader.clone());
        let binding = crate::memos_reader_factory::bind(&reader_context)?;
        let primary = binding
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryEmbedding")
            .cloned()
            .ok_or(t("cli.memosPostgresRuntime.cubeEmbedderBindingMissing"))?;
        execution
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryEmbedding".into(), primary);
        let scope = CubeScope {
            user_id: owner.into(),
            mem_cube_id: cube.into(),
        };
        let working_limit = settings
            .settings
            .memory_size
            .as_ref()
            .and_then(|v| v.get("WorkingMemory"))
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(20);
        Ok(Self {
            context: execution,
            config: config.clone(),
            scope,
            reader,
            working_limit,
            reorganize: settings.settings.reorganize.unwrap_or(false),
            durable: mode != "sync",
            cleanup_working: mode != "async",
            component: component.to_value(),
        })
    }
    fn call<
        T: Send + 'static,
        F: FnOnce(PostgresGraph) -> P + Send + 'static,
        P: Future<Output = Result<T, String>> + Send + 'static,
    >(
        &self,
        operation: F,
    ) -> Result<T, String> {
        self.call_with_access(true, operation)
    }
    fn call_with_access<
        T: Send + 'static,
        F: FnOnce(PostgresGraph) -> P + Send + 'static,
        P: Future<Output = Result<T, String>> + Send + 'static,
    >(
        &self,
        write: bool,
        operation: F,
    ) -> Result<T, String> {
        let context = self.context.clone();
        let config = self.config.clone();
        let scope = self.scope.clone();
        blocking(async move {
            let graph = connect(context, config, Some(scope), write).await?;
            let result = operation(graph.clone()).await;
            graph.close().await;
            result
        })
    }
    fn writable(&self) -> Result<(), String> {
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.scope.user_id,
            &self.scope.mem_cube_id,
            true,
        )?;
        if self.context.allow_write {
            Ok(())
        } else {
            Err(t("cli.memosPostgresRuntime.cubeWritesDisabled"))
        }
    }
    fn item(value: Value) -> Result<TextualMemoryItem, String> {
        serde_json::from_value(value).map_err(|e| e.to_string())
    }
    pub fn organize(&self, id: &str, top_k: usize) -> Result<Value, String> {
        self.organize_with_task(id, top_k, None)
    }
    /// Persist the original partition before model work. Each group has its own
    /// immutable plan/receipt, so a retry never repartitions only the remainder.
    pub fn optimize(&self, scope: &str, limit: usize, task: Option<&str>) -> Result<Value, String> {
        self.writable()?;
        validate_optimization(scope, limit)?;
        let task = task
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        self.optimize_task(scope, limit, &task).map_err(|error| {
            t_with_params(
                "cli.memosPostgresRuntime.optimizeTaskFailed",
                &[("task", task.as_str()), ("error", error.as_str())],
            )
        })
    }
    fn finish_optimization(&self, task: &str, scope: &str) -> Result<(), String> {
        let task = task.to_owned();
        let scope = scope.to_owned();
        self.call(move |graph| async move { graph.complete_optimization(&task, &scope).await })
    }
    fn optimize_task(&self, scope: &str, limit: usize, task: &str) -> Result<Value, String> {
        let task = task.to_owned();
        let lookup = task.clone();
        let record =
            self.call(move |graph| async move { graph.organization_record(&lookup).await })?;
        if record.as_ref().is_some_and(|record| {
            record["plan"]["result"]["operation"] != "optimize"
                || record["plan"]["result"]["memory_type"] != scope
        }) {
            return Err(t("cli.memosPostgresRuntime.taskBoundElsewhere"));
        }
        if record
            .as_ref()
            .is_none_or(|record| record["receipt"].is_null())
        {
            let claim_task = task.clone();
            let memory_type = scope.to_owned();
            self.call(move |graph| async move {
                graph.claim_optimization(&claim_task, &memory_type).await
            })?;
        }
        let started = std::time::Instant::now();
        let manifest = if let Some(record) = record {
            let plan = record["plan"].clone();
            if plan["result"]["operation"] != "optimize" || plan["result"]["memory_type"] != scope {
                return Err(t("cli.memosPostgresRuntime.taskBoundElsewhere"));
            }
            plan
        } else {
            let scope_name = scope.to_owned();
            let raw = self.call(move |graph| async move {
                graph.optimization_candidates(&scope_name, true).await
            })?;
            let total = raw.len();
            if total > limit {
                return Err(t("cli.memosPostgresRuntime.candidatesExceedLimit"));
            }
            let mut spaces = std::collections::BTreeMap::<String, Vec<TextualMemoryItem>>::new();
            for snapshot in &raw {
                let node = Self::item(snapshot.clone())?;
                let key = json!([
                    node.metadata["embedding_model"],
                    node.metadata["embedding_version"],
                    node.metadata["embedding"].as_array().map(Vec::len),
                    node.metadata["project_id"],
                    node.metadata["manager_user_id"]
                ])
                .to_string();
                spaces.entry(key).or_default().push(node);
            }
            let mut groups = Vec::new();
            for nodes in spaces.into_values().filter(|nodes| nodes.len() >= 20) {
                for group in poem_memory::memos_partition::partition_default(&nodes)? {
                    groups.push(group.into_iter().map(|node| node.id).collect::<Vec<_>>());
                }
            }
            if groups.is_empty() {
                let reserve_task = task.clone();
                let memory_type = scope.to_owned();
                self.call(move |graph| async move {
                    graph
                        .reserve_optimization_noop(&reserve_task, &memory_type, total)
                        .await
                })?
            } else {
                let anchor = raw[0]["id"]
                    .as_str()
                    .ok_or(t("cli.memosPostgresRuntime.sourceIdMissing"))?
                    .to_owned();
                let plan = json!({"sources":raw,"nodes":[],"edges":[],
                "result":{"operation":"optimize","memory_type":scope,"groups":groups}});
                let reserve_task = task.clone();
                self.call(move |graph| async move {
                    graph
                        .reserve_organization_plan(&reserve_task, &anchor, &plan)
                        .await
                })?
            }
        };
        let snapshots = manifest["sources"]
            .as_array()
            .ok_or(t("cli.memosPostgresRuntime.manifestSourcesMissing"))?;
        if manifest["result"]["operation"] != "optimize"
            || manifest["result"]["memory_type"] != scope
        {
            return Err(t("cli.memosPostgresRuntime.manifestScopeMismatch"));
        }
        let groups: Vec<Vec<String>> = serde_json::from_value(manifest["result"]["groups"].clone())
            .map_err(|_| t("cli.memosPostgresRuntime.manifestGroupsInvalid"))?;
        if groups.is_empty() {
            self.finish_optimization(&task, scope)?;
            return Ok(
                json!({"task_id":task,"candidates":manifest["result"]["candidates"].as_u64().unwrap_or(snapshots.len() as u64),"parents":0,"clusters":0,"linked_edges":0}),
            );
        }
        let by_id = snapshots
            .iter()
            .map(|v| {
                Ok((
                    v["id"]
                        .as_str()
                        .ok_or(t("cli.memosPostgresRuntime.sourceIdMissing"))?
                        .to_owned(),
                    v.clone(),
                ))
            })
            .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
        let mut parents = 0;
        let mut linked = 0;
        let mut clusters = 0;
        for (index, ids) in groups.iter().enumerate() {
            let child_task = format!("{task}:cluster:{index}");
            let anchor = ids
                .first()
                .ok_or(t("cli.memosPostgresRuntime.emptyGroup"))?
                .clone();
            let lookup = child_task.clone();
            let existing =
                self.call(move |graph| async move { graph.organization_record(&lookup).await })?;
            if existing.is_none() {
                if started.elapsed() >= self.context.timeout {
                    return Err(t_with_params(
                        "cli.memosPostgresRuntime.deadlineReached",
                        &[("task", task.as_str())],
                    ));
                }
                let sources = ids
                    .iter()
                    .map(|id| {
                        by_id
                            .get(id)
                            .cloned()
                            .ok_or(t("cli.memosPostgresRuntime.groupSourceMissing"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let nodes = sources
                    .iter()
                    .cloned()
                    .map(Self::item)
                    .collect::<Result<Vec<_>, _>>()?;
                let mut execution = self.context.clone();
                execution
                    .runtime_config
                    .project
                    .legacy_extra
                    .insert("memoryReader".into(), self.reader.clone());
                let binding = crate::memos_reader_factory::bind(&execution)?;
                let session = crate::memory::current_memory_session_id(&execution)
                    .map_err(|e| e.to_string())?;
                let provider = crate::memos_reader_factory::provider(&binding, &session)?;
                let embedder =
                    crate::memos_embedding_runtime::ConfiguredEmbedding::from_context(&execution)?;
                let embed = |text: &str| {
                    let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
                    embedder
                        .embed(&[text.into()])
                        .map_err(fail)?
                        .into_iter()
                        .next()
                        .ok_or_else(|| fail(t("cli.memosPostgresRuntime.summaryEmbeddingMissing")))
                };
                let structure = poem_memory::memos_structure::plan_cluster(
                    &nodes, scope, 4, &*provider, &embed,
                )
                .map_err(|error| {
                    t_with_params(
                        "cli.memosPostgresRuntime.clusterFailed",
                        &[
                            ("task", task.as_str()),
                            ("index", index.to_string().as_str()),
                            ("error", error.to_string().as_str()),
                        ],
                    )
                })?;
                let parents = structure
                    .parents
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| t("cli.memosPostgresRuntime.encodeParentsFailed"))?;
                let edges = structure
                    .parent_edges
                    .iter()
                    .map(|(parent, child)| json!([parent, child, "PARENT"]))
                    .collect::<Vec<_>>();
                let plan = json!({"sources":sources,"nodes":parents,"edges":edges,"result":{"operation":"optimization_cluster","root_task":task,"memory_type":scope}});
                let reserve_task = child_task.clone();
                let reserve_source = anchor.clone();
                self.call(move |graph| async move {
                    graph
                        .reserve_organization_plan(&reserve_task, &reserve_source, &plan)
                        .await
                })?;
            }
            let receipt = self
                .call(move |graph| async move {
                    graph.apply_organization_plan(&child_task, &anchor).await
                })
                .map_err(|error| {
                    t_with_params(
                        "cli.memosPostgresRuntime.clusterPriorCommitted",
                        &[
                            ("task", task.as_str()),
                            ("index", index.to_string().as_str()),
                            ("error", error.as_str()),
                        ],
                    )
                })?;
            parents += receipt["written_nodes"].as_u64().unwrap_or(0);
            linked += receipt["linked_edges"].as_u64().unwrap_or(0);
            clusters += 1;
        }
        let anchor = snapshots[0]["id"]
            .as_str()
            .ok_or(t("cli.memosPostgresRuntime.manifestSourceMissing"))?
            .to_owned();
        let complete_task = task.clone();
        self.call(move |graph| async move {
            graph.apply_organization_plan(&complete_task, &anchor).await
        })
        .map_err(|error| {
            t_with_params(
                "cli.memosPostgresRuntime.receiptsRemainSaved",
                &[("task", task.as_str()), ("error", error.as_str())],
            )
        })?;
        self.finish_optimization(&task, scope)?;
        Ok(
            json!({"task_id":task,"candidates":snapshots.len(),"parents":parents,"clusters":clusters,"linked_edges":linked}),
        )
    }
    pub fn enqueue_optimization(&self, scope: &str, limit: usize) -> Result<Value, String> {
        self.writable()?;
        validate_optimization(scope, limit)?;
        let slot = self.configured_slot()?;
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let access = crate::memory::memory_access_context(&self.context, &session);
        if access.user_id.as_deref() != Some(self.scope.user_id.as_str()) {
            return Err(t("cli.memosPostgresRuntime.optimizationCallerMismatch"));
        }
        let message: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(json!({
            "user_id":self.scope.user_id,"mem_cube_id":access.workspace_id,"session_id":session.as_str(),
            "label":"postgres_optimize","content":json!({"cube_id":self.scope.mem_cube_id,"slot":slot,
                "memory_type":scope,"candidate_limit":limit,"target_binding":self.target_binding()}).to_string()
        })).map_err(|_| t("cli.memosPostgresRuntime.encodeOptimizationTask"))?;
        let task = message.item_id.clone();
        let payload = serde_json::to_value(message)
            .map_err(|_| t("cli.memosPostgresRuntime.encodeOptimizationOutbox"))?;
        self.call(move |graph| async move { graph.enqueue_organization_tasks(&[payload]).await })?;
        self.flush_organization_outbox()?;
        Ok(json!({"task_id":task}))
    }
    fn target_binding(&self) -> String {
        use sha2::{Digest, Sha256};
        format!(
            "{:x}",
            Sha256::digest(
                json!([
                    self.config.host,
                    self.config.port,
                    self.config.db_name,
                    self.config.schema_name,
                    self.config.user_name,
                    self.config.embedding_dimension,
                    self.scope.user_id,
                    self.scope.mem_cube_id
                ])
                .to_string()
                .as_bytes()
            )
        )
    }
    fn configured_slot(&self) -> Result<&'static str, String> {
        let value = self
            .context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryCubes")
            .and_then(|v| v.get(&self.scope.mem_cube_id))
            .ok_or(t("cli.memosPostgresRuntime.durableRequiresCube"))?;
        let config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse_with_directory(
            value,
            &std::env::vars().collect(),
            &self.context.workspace_root,
        )?;
        if config.settings.user_id != self.scope.user_id
            || config.settings.cube_id != self.scope.mem_cube_id
        {
            return Err(t("cli.memosPostgresRuntime.orgCubeOwnershipMismatch"));
        }
        if config.text_mem.to_value() == self.component {
            return Ok("text");
        }
        if config.pref_mem.to_value() == self.component {
            return Ok("preference");
        }
        Err(t("cli.memosPostgresRuntime.componentNotRegistered"))
    }
    pub fn enqueue_organization(&self, ids: &[String], top_k: usize) -> Result<Value, String> {
        let messages = self.organization_messages(ids, top_k)?;
        let payloads = messages
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| t("cli.memosPostgresRuntime.encodeOrgOutbox"))?;
        self.call(move |graph| async move { graph.enqueue_organization_tasks(&payloads).await })?;
        self.flush_organization_outbox()?;
        Ok(
            json!({"tasks":messages.iter().map(|message| json!({"task_id":message.item_id})).collect::<Vec<_>>()}),
        )
    }
    fn organization_messages(
        &self,
        ids: &[String],
        top_k: usize,
    ) -> Result<Vec<poem_memory::memos_scheduler::ScheduleMessageItem>, String> {
        self.writable()?;
        if ids.is_empty()
            || ids.len() > 1000
            || ids.iter().any(|id| id.trim().is_empty())
            || !(1..=100).contains(&top_k)
        {
            return Err(t("cli.memosPostgresRuntime.invalidOrgBatch"));
        }
        let slot = self.configured_slot()?;
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let access = crate::memory::memory_access_context(&self.context, &session);
        if access.user_id.as_deref() != Some(self.scope.user_id.as_str()) {
            return Err(t("cli.memosPostgresRuntime.orgCallerMismatch"));
        }
        let mut tasks = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in ids.iter().filter(|id| seen.insert((*id).clone())) {
            let message: poem_memory::memos_scheduler::ScheduleMessageItem =
                serde_json::from_value(json!({
                    "user_id":self.scope.user_id,"mem_cube_id":access.workspace_id,
                    "session_id":session.as_str(),"label":"postgres_organize",
                    "content":json!({"cube_id":self.scope.mem_cube_id,"slot":slot,"id":id,
                        "top_k":top_k,"target_binding":self.target_binding()}).to_string()
                }))
                .map_err(|_| t("cli.memosPostgresRuntime.encodeOrgTask"))?;
            tasks.push(message);
        }
        Ok(tasks)
    }
    fn flush_organization_outbox(&self) -> Result<usize, String> {
        self.writable()?;
        let pending =
            self.call(|graph| async move { graph.pending_organization_tasks(1000).await })?;
        let mut submitted = 0;
        for payload in pending {
            let message: poem_memory::memos_scheduler::ScheduleMessageItem =
                serde_json::from_value(payload)
                    .map_err(|_| t("cli.memosPostgresRuntime.invalidPersistedOrgTask"))?;
            if message.user_id != self.scope.user_id
                || !matches!(
                    message.label.as_str(),
                    "postgres_organize" | "postgres_optimize"
                )
            {
                return Err(t("cli.memosPostgresRuntime.persistedOrgOwnershipMismatch"));
            }
            let session = poem_protocol::SessionId::new(message.session_id.clone())
                .map_err(|e| e.to_string())?;
            let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
                self.context.clone(),
                session,
            );
            queue.enqueue(&message).map_err(|e| {
                t_with_params(
                    "cli.memosPostgresRuntime.orgRemainsInOutbox",
                    &[("error", e.to_string().as_str())],
                )
            })?;
            let task = message.item_id;
            self.call(
                move |graph| async move { graph.acknowledge_organization_task(&task).await },
            )?;
            submitted += 1;
        }
        Ok(submitted)
    }
    fn organize_with_task(
        &self,
        id: &str,
        top_k: usize,
        task: Option<&str>,
    ) -> Result<Value, String> {
        self.writable()?;
        if !(1..=100).contains(&top_k) {
            return Err(t("cli.memosPostgresRuntime.topKRange"));
        }
        if let Some(task) = task {
            let lookup_task = task.to_owned();
            let source = id.to_owned();
            let existing = self.call(move |graph| async move {
                graph.organization_plan(&lookup_task, &source).await
            })?;
            if existing.is_some() {
                let task = task.to_owned();
                let source = id.to_owned();
                return self.call(move |graph| async move {
                    graph.apply_organization_plan(&task, &source).await
                });
            }
        }
        let id = id.to_owned();
        let (source, nearest) = self.call(move |graph| async move {
            let source = graph
                .get_nodes(&[id.clone()], true)
                .await?
                .into_iter()
                .next()
                .ok_or(t("cli.memosPostgresRuntime.orgSourceMissing"))?;
            let nearest = if let Some(values) = source["metadata"]["embedding"]
                .as_array()
                .filter(|v| !v.is_empty())
            {
                let vector = values
                    .iter()
                    .map(|v| {
                        v.as_f64()
                            .ok_or(t("cli.memosPostgresRuntime.invalidSourceEmbedding"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let hits = graph
                    .search(
                        &vector,
                        top_k + 1,
                        source["metadata"]["memory_type"].as_str(),
                        Some("activated"),
                        None,
                        None,
                    )
                    .await?;
                let ids = hits
                    .iter()
                    .filter_map(|v| v["id"].as_str())
                    .filter(|other| *other != id)
                    .take(top_k)
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                graph.get_nodes(&ids, true).await?
            } else {
                let tags = source["metadata"]["tags"]
                    .as_array()
                    .map(|v| {
                        v.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if tags.is_empty() {
                    vec![]
                } else {
                    graph.tag_neighbors(&tags, &[id], top_k, 1).await?
                }
            };
            Ok((source, nearest))
        })?;
        let mut snapshots = vec![source.clone()];
        snapshots.extend(nearest.iter().cloned());
        let source = Self::item(source)?;
        let nearest = nearest
            .into_iter()
            .map(Self::item)
            .collect::<Result<Vec<_>, _>>()?;
        let mut execution = self.context.clone();
        execution
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), self.reader.clone());
        let binding = crate::memos_reader_factory::bind(&execution)?;
        let session =
            crate::memory::current_memory_session_id(&execution).map_err(|e| e.to_string())?;
        let provider = crate::memos_reader_factory::provider(&binding, &session)?;
        let embedder =
            crate::memos_embedding_runtime::ConfiguredEmbedding::from_context(&self.context)?;
        let embed = |text: &str| {
            let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
            embedder
                .embed(&[text.into()])
                .map_err(fail)?
                .into_iter()
                .next()
                .ok_or_else(|| fail(t("cli.memosPostgresRuntime.organizerEmbeddingMissing")))
        };
        let result = poem_memory::memos_relation_detector::process_node_with_provider(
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
        let nodes = result
            .inferred_nodes
            .iter()
            .chain(result.aggregate_nodes.iter())
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| t("cli.memosPostgresRuntime.serializeInferred"))?;
        let mut edges = Vec::new();
        for relation in &result.relations {
            let kind = match relation.relation_type.as_str() {
                "CAUSE" | "CONDITION" => "PARENT",
                "RELATE" | "CONFLICT" => "RELATED",
                _ => continue,
            };
            edges.push((
                relation.source_id.clone(),
                relation.target_id.clone(),
                kind.into(),
            ));
        }
        for link in &result.sequence_links {
            if let (Some(source), Some(target)) = (link["from_id"].as_str(), link["to_id"].as_str())
            {
                edges.push((source.into(), target.into(), "FOLLOWING".into()));
            }
        }
        if let Some(task) = task {
            let task = task.to_owned();
            let source = source.id.clone();
            let plan = json!({"sources":snapshots,"nodes":nodes,"edges":edges,"result":result});
            return self.call(move |graph| async move {
                graph
                    .reserve_organization_plan(&task, &source, &plan)
                    .await?;
                graph.apply_organization_plan(&task, &source).await
            });
        }
        let (written, linked) = self.call(move |graph| async move {
            graph.apply_derived_plan(&snapshots, &nodes, &edges).await
        })?;
        Ok(json!({"result":result,"written_nodes":written,"linked_edges":linked}))
    }
}
impl TextualMemoryBackend for PostgresCubeBackend {
    fn initialize(&self) -> Result<(), String> {
        self.writable()?;
        self.call(|graph| async move { graph.initialize().await })
    }
    fn get(&self, id: &str) -> Result<Option<TextualMemoryItem>, String> {
        let id = id.to_owned();
        self.call_with_access(false, move |graph| async move {
            graph
                .get_nodes(&[id], true)
                .await?
                .into_iter()
                .next()
                .map(Self::item)
                .transpose()
        })
    }
    fn get_all(&self) -> Result<Vec<TextualMemoryItem>, String> {
        self.call_with_access(false, |graph| async move {
            graph
                .get_all(None, None, None, true)
                .await?
                .into_iter()
                .map(Self::item)
                .collect()
        })
    }
    fn delete(&self, ids: &[String]) -> Result<(), String> {
        self.writable()?;
        let ids = ids.to_owned();
        self.call(move |graph| async move { graph.delete_nodes(&ids).await.map(|_| ()) })
    }
    fn update(&self, id: &str, item: TextualMemoryItem) -> Result<(), String> {
        self.writable()?;
        if id != item.id {
            return Err(t("cli.memosPostgresRuntime.updateIdMismatch"));
        }
        item.to_dict_checked()?;
        let id = id.to_owned();
        let mut fields = item
            .metadata
            .as_object()
            .ok_or(t("cli.memosPostgresRuntime.metadataNotObject"))?
            .clone();
        // Optional ownership fields serialize as null on newly constructed
        // items. Bind those omissions to the trusted Cube, while rejecting
        // explicit attempts to move a record to another owner or Cube.
        for (key, expected) in [
            ("user_id", &self.scope.user_id),
            ("mem_cube_id", &self.scope.mem_cube_id),
        ] {
            if fields
                .get(key)
                .is_some_and(|value| !value.is_null() && value.as_str() != Some(expected.as_str()))
            {
                return Err(t("cli.memosPostgresRuntime.updateCannotChangeScope"));
            }
            fields.insert(key.into(), json!(expected));
        }
        fields.insert("memory".into(), json!(item.memory));
        self.call(move |graph| async move {
            if graph.update_node(&id, &fields).await? {
                Ok(())
            } else {
                Err(t("cli.memosPostgresRuntime.memoryNotFound"))
            }
        })
    }
    fn add(&self, items: Vec<TextualMemoryItem>) -> Result<(), String> {
        self.add_with_ids(items).map(|_| ())
    }
    fn add_with_ids(&self, mut items: Vec<TextualMemoryItem>) -> Result<Vec<String>, String> {
        self.writable()?;
        if self.reorganize && self.durable {
            // Reject an unbound asynchronous target before committing memories.
            self.configured_slot()?;
        }
        for item in &mut items {
            item.to_dict_checked()?;
            for (key, value) in [
                ("user_id", &self.scope.user_id),
                ("mem_cube_id", &self.scope.mem_cube_id),
            ] {
                if item
                    .metadata
                    .get(key)
                    .is_some_and(|v| !v.is_null() && v.as_str() != Some(value))
                {
                    return Err(t("cli.memosPostgresRuntime.itemOwnershipMismatch"));
                }
                item.metadata[key] = json!(value);
            }
        }
        let plan = poem_memory::memos_tree_lifecycle::prepare_batch(
            &items,
            &chrono::Utc::now()
                .naive_utc()
                .format("%Y-%m-%dT%H:%M:%S%.6f")
                .to_string(),
        )?;
        let nodes = plan.nodes;
        let ids = plan.ids;
        let keep = self.working_limit;
        let cleanup_working = self.cleanup_working;
        let outbox = if self.reorganize && self.durable && !ids.is_empty() {
            self.organization_messages(&ids, 8)?
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| t("cli.memosPostgresRuntime.encodeOrgOutbox"))?
        } else {
            Vec::new()
        };
        let committed = self.call(move |graph| async move {
            if cleanup_working {
                graph
                    .add_nodes_retaining_with_outbox(&nodes, "WorkingMemory", keep, &outbox)
                    .await?;
            } else {
                graph.add_nodes_with_outbox(&nodes, &outbox).await?;
            }
            Ok(ids)
        })?;
        if self.reorganize {
            if self.durable && !committed.is_empty() {
                self.flush_organization_outbox().map_err(|e| {
                    t_with_params(
                        "cli.memosPostgresRuntime.committedOutboxRemains",
                        &[("error", e.as_str())],
                    )
                })?;
                return Ok(committed);
            }
            for id in &committed {
                self.organize(id, 8).map_err(|e| {
                    t_with_params(
                        "cli.memosPostgresRuntime.committedIncomplete",
                        &[("error", e.as_str())],
                    )
                })?;
            }
        }
        Ok(committed)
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
            return Err(t("cli.memosPostgresRuntime.invalidSearchModeLimit"));
        }
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.scope.user_id,
            &self.scope.mem_cube_id,
            false,
        )?;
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
        if fast_graph {
            return Err(t("cli.memosPostgresRuntime.fulltextUnsupported"));
        }
        let goal = if mode == "fine" {
            let value = self
                .context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryRecallLlm")
                .ok_or(t("cli.memosPostgresRuntime.dispatcherMissing"))?;
            let config = poem_config::memos_llm::LlmConfigFactory::parse(
                value,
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
                    _ => Err(t("cli.memosPostgresRuntime.parserExpectedText")),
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
            let vectors =
                crate::memos_embedding_runtime::ConfiguredEmbedding::from_context(&self.context)?
                    .embed(&texts)?;
            if vectors.len() != texts.len() {
                return Err(t("cli.memosPostgresRuntime.queryEmbeddingCount"));
            }
            vectors
        };
        let request = RecallRequest {
            query,
            parsed_goal: serde_json::to_value(goal).map_err(|e| e.to_string())?,
            top_k,
            memory_scope: search.memory_type.clone().unwrap_or_else(|| "All".into()),
            query_embedding: vectors,
            search_filter: search.search_filter.clone(),
            search_priority: search.search_priority.clone(),
            user_name: self.config.user_name.clone(),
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
            include_embedding: search_include_embedding(
                search,
                &self.context.runtime_config.project.legacy_extra,
            ),
        };
        let reranker = if search.rerank == Some(false) {
            None
        } else {
            self.context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryReranker")
                .map(|value| {
                    crate::memos_reranker_factory::Reranker::from_config(
                        &self.context,
                        &poem_config::memos_reranker_config::RerankerConfigFactory::parse(value)?,
                    )
                })
                .transpose()?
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
            cube: &'a PostgresCubeBackend,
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
                    .ok_or(t("cli.memosPostgresRuntime.rerankerMissing"))?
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
                let id = id.to_owned();
                self.cube.call_with_access(false, move |graph| async move {
                    Ok(graph
                        .neighbors(&id, "SUMMARY", "out")
                        .await?
                        .into_iter()
                        .map(|target| json!({"to":target}))
                        .collect())
                })
            }
        }
        let backend = Backend {
            cube: self,
            request: &request,
            reranker: reranker.as_ref(),
            bm25: bm25.as_ref(),
            primary_vector_index,
        };
        let options = search.path_options(top_k, false);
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
                poem_memory::memos_search_paths::execute_memory_path(
                    &backend,
                    path,
                    request.memory_scope.as_str(),
                    quota,
                    search.rerank.unwrap_or(true) && reranker.is_some(),
                )
            })?;
        let mut items = poem_memory::memos_search_finalize::finalize(
            items,
            &options,
            search.dedup.unwrap_or(true),
            false,
        )?;
        if !request.include_embedding {
            for item in &mut items {
                if let Some(metadata) = item.metadata.as_object_mut() {
                    metadata.remove("embedding");
                }
            }
        }
        Ok(items)
    }
    fn export_snapshot(&self) -> Result<Value, String> {
        self.call_with_access(false, |graph| async move { graph.export_graph(true).await })
    }
    fn import_snapshot(&self, snapshot: Value) -> Result<(), String> {
        self.writable()?;
        self.call(move |graph| async move { graph.import_graph(&snapshot).await.map(|_| ()) })
    }
    fn get_memory(
        &self,
        conversations: &[Vec<Value>],
        msg_type: &str,
        info: &Map<String, Value>,
        max_workers: usize,
    ) -> Result<CubeExtraction, String> {
        // Extraction does not persist records, but it creates owner-scoped
        // output and is not part of a shared read grant.
        crate::memory::validate_graph_scope_access(
            &self.context,
            &self.scope.user_id,
            &self.scope.mem_cube_id,
            true,
        )?;
        if !matches!(msg_type, "conversation" | "chat") || !(1..=32).contains(&max_workers) {
            return Err(t("cli.memosPostgresRuntime.invalidExtractionInput"));
        }
        let session =
            crate::memory::current_memory_session_id(&self.context).map_err(|e| e.to_string())?;
        let mut context = self.context.clone();
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryReader".into(), self.reader.clone());
        let binding = crate::memos_reader_factory::bind(&context)?;
        let mut info = info.clone();
        let embedder = crate::memos_reader_factory::embedding_client(&binding)?;
        let embed = |text: &str| {
            let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
            let mut batch = embedder.embed(&[text.into()]).map_err(fail)?;
            if batch.vectors.len() != 1 {
                return Err(fail(t("cli.memosPostgresRuntime.extractionEmbeddingCount")));
            }
            let identity = json!({"model":batch.model,"endpoint":batch.endpoint,"used_backup":batch.used_backup});
            Ok((batch.vectors.remove(0), Some(identity)))
        };
        for (key, value) in [
            ("user_id", self.scope.user_id.as_str()),
            ("mem_cube_id", self.scope.mem_cube_id.as_str()),
            ("session_id", session.as_str()),
        ] {
            if info
                .get(key)
                .is_some_and(|v| !v.is_null() && v.as_str() != Some(value))
            {
                return Err(t("cli.memosPostgresRuntime.extractionIdentityMismatch"));
            }
            info.insert(key.into(), json!(value));
        }
        let mode = match info
            .remove("extraction_mode")
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
        {
            None | Some("fine") => crate::memos_reader_factory::ChatReadMode::Fine,
            Some("fast") => crate::memos_reader_factory::ChatReadMode::Fast,
            _ => return Err(t("cli.memosPostgresRuntime.extractionModeInvalid")),
        };
        let mut report = CubeExtraction::default();
        for (index, conversation) in conversations.iter().enumerate() {
            match crate::memos_reader_factory::read_chat_scene_with_embedding(
                &binding,
                &session,
                &json!([conversation]),
                &json!(info),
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

#[cfg(test)]
mod tests {
    #[test]
    fn cube_backend_rejects_foreign_principal_before_models_or_connections() {
        let directory = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(directory.path().to_path_buf());
        context.config.insert("userId".into(), "bob".into());
        context.allow_write = true;
        let backend = super::PostgresCubeBackend {
            context,
            config: serde_json::from_value(serde_json::json!({
                "host":"127.0.0.1", "port":1, "user":"unused", "password":"unused",
                "db_name":"unused"
            }))
            .unwrap(),
            scope: super::CubeScope {
                user_id: "alice".into(),
                mem_cube_id: "cube".into(),
            },
            reader: serde_json::Value::Null,
            working_limit: 20,
            reorganize: false,
            durable: false,
            cleanup_working: true,
            component: serde_json::Value::Null,
        };
        use poem_memory::memos_cube::TextualMemoryBackend;
        assert!(backend.get("id").unwrap_err().contains("current principal"));
        assert!(backend.get_all().unwrap_err().contains("current principal"));
        assert!(
            backend
                .search("query", 1)
                .unwrap_err()
                .contains("current principal")
        );
        assert!(
            backend
                .export_snapshot()
                .unwrap_err()
                .contains("current principal")
        );
        assert!(
            backend
                .initialize()
                .unwrap_err()
                .contains("current principal")
        );
        assert!(
            backend
                .add(vec![])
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
    }
    #[test]
    fn scoped_connection_rejects_a_different_current_user() {
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.config.insert("userId".into(), "alice".into());
        context.runtime_config.project.legacy_extra.insert(
            "memoryCubeScope".into(),
            serde_json::json!({"user_id":"alice","mem_cube_id":"cube"}),
        );
        assert!(super::scope(&context, false).is_ok());
        context.config.insert("userId".into(), "mallory".into());
        assert!(
            super::scope(&context, false)
                .unwrap_err()
                .contains("current principal")
        );
    }
    use super::*;
    use std::io::{Read, Write};
    fn fixture_request(socket: &mut std::net::TcpStream) -> Value {
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut bytes = Vec::new();
        loop {
            let mut buffer = [0; 4096];
            let n = socket.read(&mut buffer).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buffer[..n]);
            if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                let length = String::from_utf8_lossy(&bytes[..end])
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap();
                if bytes.len() >= end + 4 + length {
                    return serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                }
            }
        }
    }
    #[test]
    fn optimizer_rejects_invalid_scope_limit_and_unregistered_target() {
        assert!(validate_optimization("WorkingMemory", 20).is_err());
        assert!(validate_optimization("UserMemory", 19).is_err());
        assert!(validate_optimization("LongTermMemory", 10001).is_err());
        let context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        assert!(
            execute(
                &context,
                r#"{"operation":"optimize","cube_id":"unregistered"}"#
            )
            .is_err()
        );
        assert!(!handles_cube_request(
            &context,
            r#"{"operation":"optimize","cube_id":"unregistered"}"#
        ));
    }
    #[test]
    #[ignore = "requires prepared PostgreSQL + pgvector service"]
    fn postgres_real_optimizer_builds_two_levels_and_replays_without_model() {
        let password = std::fs::read_to_string(
            std::env::var("MEMOS_POSTGRES_TEST_PASSWORD_FILE").unwrap_or_else(|_| {
                format!(
                    "{}/../../.memos-services/postgres-linux/password.txt",
                    env!("CARGO_MANIFEST_DIR")
                )
            }),
        )
        .unwrap()
        .trim()
        .to_owned();
        let mut children = (0..20)
            .map(|i| {
                let mut item = TextualMemoryItem::new(format!("optimizer sample {i}"));
                item.metadata["memory_type"] = json!("LongTermMemory");
                item.metadata["status"] = json!("activated");
                item.metadata["embedding"] = json!([1., 0.]);
                item
            })
            .collect::<Vec<_>>();
        children.sort_by(|a, b| a.id.cmp(&b.id));
        let ids = children.iter().map(|v| v.id.clone()).collect::<Vec<_>>();
        let groups = ids
            .chunks(5)
            .map(|group| json!({"ids":group}))
            .collect::<Vec<_>>();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            // One subcluster request, then five summary/embedding pairs (four
            // subgroup parents and their shared top-level parent).
            for index in 0..11 {
                let (mut socket, _) = listener.accept().unwrap();
                let request = fixture_request(&mut socket);
                let body = if index > 0 && index % 2 == 0 {
                    assert_eq!(request["model"], "fixture-embed");
                    json!({"data":[{"index":0,"embedding":[1.,0.]}]})
                } else {
                    let prompt = request["messages"].to_string();
                    assert!(prompt.contains("optimizer sample"));
                    assert!(!prompt.contains("foreign secret"));
                    let content = if index == 0 { json!({"clusters":groups}).to_string() }
                        else { json!({"key":"topic","value":format!("summary {}",index/2),"tags":["topic"],"summary":"background"}).to_string() };
                    json!({"choices":[{"message":{"role":"assistant","content":content}}]})
                }.to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let schema = format!("memos_optimizer_{}", uuid::Uuid::new_v4().simple());
        let model = json!({"backend":"openai","config":{"model_name_or_path":"fixture-model","api_base":format!("{endpoint}/v1"),"api_key":"fixture","rate_limit":{"enabled":false}}});
        let graph = json!({"backend":"postgres","config":{"host":"127.0.0.1","port":26432,"user":"memos","password":password,"db_name":"postgres","schema_name":schema,"user_name":"shared","embedding_dimension":2,"maxconn":3}});
        let cube = json!({"user_id":"alice","cube_id":"cube","text_mem":{"backend":"tree_text","config":{"extractor_llm":model,"dispatcher_llm":model,"embedder":{"backend":"universal_api","config":{"provider":"openai","model_name_or_path":"fixture-embed","embedding_dims":2,"base_url":format!("{endpoint}/v1"),"api_key":"fixture"}},"graph_db":graph}}});
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.allow_write = true;
        context.config.insert("userId".into(), "alice".into());
        context
            .config
            .insert("currentSessionId".into(), "postgres-optimizer".into());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":cube}));
        let session = crate::memory::current_memory_session_id(&context).unwrap();
        let backend = configured_cube_backend(&context, "cube", "text").unwrap();
        backend.initialize().unwrap();
        let empty_task = format!("empty-{}", uuid::Uuid::new_v4());
        let empty_result = backend
            .optimize("LongTermMemory", 20, Some(&empty_task))
            .unwrap();
        assert_eq!(empty_result["candidates"], 0);
        let lookup = empty_task.clone();
        let record = backend
            .call(move |graph| async move { graph.organization_record(&lookup).await })
            .unwrap()
            .unwrap();
        assert_eq!(record["receipt"]["written_nodes"], 0);
        backend.add_with_ids(children).unwrap();
        let held_task = format!("interrupted-{}", uuid::Uuid::new_v4());
        let held = held_task.clone();
        backend
            .call(
                move |graph| async move { graph.claim_optimization(&held, "LongTermMemory").await },
            )
            .unwrap();
        let blocked = backend
            .optimize("LongTermMemory", 20, Some("competing-task"))
            .unwrap_err();
        assert!(
            blocked.contains("another unfinished optimization"),
            "{blocked}"
        );
        // A completed empty task must not acquire the newly inserted sources
        // or invoke the model when a worker retries the same delivery.
        assert_eq!(
            backend
                .optimize("LongTermMemory", 20, Some(&empty_task))
                .unwrap(),
            empty_result
        );
        assert!(
            backend
                .optimize("UserMemory", 20, Some(&empty_task))
                .is_err()
        );
        backend.call(|graph| async move {
            graph.with_scope(Some(CubeScope{user_id:"alice".into(),mem_cube_id:"foreign".into()}))?
                .add_nodes(&[json!({"id":uuid::Uuid::new_v4().to_string(),"memory":"foreign secret", "metadata":{"memory_type":"LongTermMemory","status":"activated","embedding":[1.,0.]}})]).await.map(|_| ())
        }).unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let workspace = access.workspace_id.clone();
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                tokio::fs::create_dir_all(path.parent().unwrap()).await?;
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.ensure_memos_identity(&access).await?;
                store
                    .create_memos_cube(&access, &workspace, "Scheduler", None)
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        assert!(handles_cube_request(
            &context,
            r#"{"operation":"optimize","cube_id":"cube"}"#
        ));
        let cancel_request = json!({"operation":"cancel_optimize","cube_id":"cube","task_id":held_task,"memory_type":"LongTermMemory"}).to_string();
        assert!(handles_cube_request(&context, &cancel_request));
        let mut read_only_cancel = context.clone();
        read_only_cancel.allow_write = false;
        assert!(execute(&read_only_cancel, &cancel_request).is_err());
        let cancelled: Value =
            serde_json::from_str(&execute(&context, &cancel_request).unwrap()).unwrap();
        assert_eq!(cancelled["cancelled"], true);
        assert!(
            backend
                .optimize("LongTermMemory", 20, Some(&held_task))
                .unwrap_err()
                .contains("cancelled")
        );
        let cancelled_queued = backend.enqueue_optimization("LongTermMemory", 20).unwrap();
        let cancelled_id = cancelled_queued["task_id"].as_str().unwrap().to_owned();
        let claim_id = cancelled_id.clone();
        backend
            .call(move |graph| async move {
                graph.claim_optimization(&claim_id, "LongTermMemory").await
            })
            .unwrap();
        execute(&context, &json!({"operation":"cancel_optimize","cube_id":"cube","task_id":cancelled_id,"memory_type":"LongTermMemory"}).to_string()).unwrap();
        let terminal = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        )
        .unwrap();
        assert_eq!(terminal.len(), 1);
        assert!(terminal[0].error.is_none(), "{terminal:?}");
        assert_eq!(
            terminal[0].result.as_ref().unwrap()["cancelled_tasks"],
            json!([cancelled_id])
        );
        let statuses =
            crate::memos_scheduler_api::SchedulerApi::new(context.clone(), session.clone())
                .status(&[cancelled_id])
                .unwrap();
        assert_eq!(statuses[0].as_ref().unwrap().status, "cancelled");
        assert!(
            crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
                &context, &session, 30, 10
            )
            .unwrap()
            .is_empty()
        );
        let queued = backend.enqueue_optimization("LongTermMemory", 20).unwrap();
        let outcomes = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        )
        .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].label, "postgres_optimize");
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        let result = outcomes[0].result.as_ref().unwrap()[0]["result"].clone();
        assert_eq!(result["parents"], 5);
        assert_eq!(result["clusters"], 1);
        assert_eq!(result["linked_edges"], 24);
        server.join().unwrap();
        let snapshot = backend.export_snapshot().unwrap();
        assert_eq!(snapshot["total_nodes"], 25);
        assert_eq!(snapshot["total_edges"], 24);
        let settings = poem_config::memory_scheduler::MemorySchedulerSettings::parse(
            &json!({"enabled":true,"graph_optimization_target":"postgres","graph_optimization_interval":100}),
        ).unwrap();
        // The production periodic router writes both scopes and its clock
        // atomically, and does not require a running model to enqueue.
        assert!(
            crate::memos_structure_runtime::enqueue_periodic_optimization(
                &context, &session, &settings, 100
            )
            .unwrap()
        );
        assert!(
            !crate::memos_structure_runtime::enqueue_periodic_optimization(
                &context, &session, &settings, 100
            )
            .unwrap()
        );
        // A pending batch also prevents enqueue after the clock becomes due.
        assert!(
            !crate::memos_structure_runtime::enqueue_periodic_optimization(
                &context, &session, &settings, 201
            )
            .unwrap()
        );
        let periodic = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        )
        .unwrap();
        assert_eq!(
            periodic
                .iter()
                .map(|outcome| outcome.task_ids.len())
                .sum::<usize>(),
            2
        );
        assert!(
            periodic
                .iter()
                .all(|outcome| outcome.label == "postgres_optimize" && outcome.error.is_none()),
            "{periodic:?}"
        );
        let mut read_only = context.clone();
        read_only.allow_write = false;
        assert!(
            !crate::memos_structure_runtime::enqueue_periodic_optimization(
                &read_only, &session, &settings, 201
            )
            .unwrap()
        );
        backend.delete(&ids).unwrap();
        // Both sources and model are gone. The original task still returns its
        // receipts, using the manifest instead of a fresh candidate selection.
        let task = queued["task_id"].as_str().unwrap();
        assert_eq!(
            backend.optimize("LongTermMemory", 20, Some(task)).unwrap(),
            result
        );
        assert!(backend.optimize("UserMemory", 20, Some(task)).is_err());
        assert_eq!(backend.get_all().unwrap().len(), 5);
    }
    #[test]
    #[ignore = "requires prepared PostgreSQL + pgvector service"]
    fn postgres_real_cube_factory_mos_lifecycle_and_embedding_search() {
        let password = std::fs::read_to_string(
            std::env::var("MEMOS_POSTGRES_TEST_PASSWORD_FILE").unwrap_or_else(|_| {
                format!(
                    "{}/../../.memos-services/postgres-linux/password.txt",
                    env!("CARGO_MANIFEST_DIR")
                )
            }),
        )
        .unwrap()
        .trim()
        .to_owned();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for index in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let request = loop {
                    let count = socket.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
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
                let body = if index == 0 {
                    assert_eq!(request["model"], "fixture-embed");
                    assert_eq!(request["input"], json!(["orchid"]));
                    json!({"data":[{"index":0,"embedding":[1.,0.]}]}).to_string()
                } else {
                    assert_eq!(request["model"], "fixture-model");
                    let prompt = request["messages"].to_string();
                    assert!(prompt.contains("orchid source") && prompt.contains("orchid neighbor"));
                    json!({"choices":[{"message":{"role":"assistant","content":"RELATE"}}]})
                        .to_string()
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let schema = format!("memos_cube_{}", uuid::Uuid::new_v4().simple());
        let model = json!({"backend":"openai","config":{"model_name_or_path":"fixture-model","api_base":format!("{endpoint}/v1"),"api_key":"fixture","rate_limit":{"enabled":false}}});
        let graph = json!({"backend":"postgres","config":{"host":"127.0.0.1","port":26432,"user":"memos","password":password,"db_name":"postgres","schema_name":schema,"user_name":"shared","embedding_dimension":2,"maxconn":3}});
        let cube = json!({"user_id":"alice","cube_id":"cube","text_mem":{"backend":"tree_text","config":{"extractor_llm":model,"dispatcher_llm":model,"embedder":{"backend":"universal_api","config":{"provider":"openai","model_name_or_path":"fixture-embed","embedding_dims":2,"base_url":format!("{endpoint}/v1"),"api_key":"fixture"}},"graph_db":graph}}});
        let directory = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(directory.path().to_path_buf());
        context.allow_write = true;
        context.config.insert("userId".into(), "alice".into());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryCubes".into(), json!({"cube":cube}));
        let session = poem_protocol::SessionId::new("postgres-cube-session").unwrap();
        context
            .config
            .insert("currentSessionId".into(), session.as_str().into());
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), json!("memos"));
        let facade = crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        let slot = poem_memory::memos_cube::MemoryType::Text;
        facade.cube_initialize("cube", slot).unwrap();
        let mut item = TextualMemoryItem::new("orchid source");
        item.metadata["memory_type"] = json!("LongTermMemory");
        item.metadata["status"] = json!("activated");
        item.metadata["embedding"] = json!([1., 0.]);
        let id = item.id.clone();
        assert_eq!(
            facade.cube_add("cube", slot, vec![item.clone()]).unwrap(),
            vec![id.clone()]
        );
        assert_eq!(
            facade.cube_get("cube", slot, &id).unwrap().unwrap().memory,
            "orchid source"
        );
        assert_eq!(
            facade.cube_search("cube", slot, "orchid", 5).unwrap()[0].id,
            id
        );
        let mut neighbor = TextualMemoryItem::new("orchid neighbor");
        neighbor.metadata = item.metadata.clone();
        facade
            .cube_add("cube", slot, vec![neighbor.clone()])
            .unwrap();
        let access = crate::memory::memory_access_context(&context, &session);
        let local_cube = access.workspace_id.clone();
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.ensure_memos_identity(&access).await?;
                store
                    .create_memos_cube(&access, &local_cube, "Scheduler Cube", None)
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        let backend = configured_cube_backend(&context, "cube", "text").unwrap();
        let messages = backend.organization_messages(&[id.clone()], 1).unwrap();
        let pending = messages
            .iter()
            .map(|message| serde_json::to_value(message).unwrap())
            .collect::<Vec<_>>();
        // Simulate a crash after graph/outbox commit, before queue publication.
        backend
            .call(move |graph| async move { graph.enqueue_organization_tasks(&pending).await })
            .unwrap();
        let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            context.clone(),
            session.clone(),
        );
        // Also simulate lost acknowledgement after enqueue. Republishing the
        // persisted, identical message must not create a second queue item.
        queue.enqueue(&messages[0]).unwrap();
        let mut forged = messages.clone();
        let mut payload: Value = serde_json::from_str(&forged[0].content).unwrap();
        payload["target_binding"] = json!("changed database target");
        forged[0].content = payload.to_string();
        assert!(handle_organization_tasks(&context, &forged).is_err());
        let dispatched = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        )
        .unwrap();
        assert_eq!(dispatched.len(), 1);
        assert_eq!(dispatched[0].label, "postgres_organize");
        assert!(dispatched[0].error.is_none(), "{:?}", dispatched[0].error);
        let results = dispatched[0].result.clone().unwrap();
        assert_eq!(
            results[0]["result"]["result"]["relations"][0]["relation_type"],
            "RELATE"
        );
        server.join().unwrap();
        // The model listener is closed: replay must use persisted plan/receipt.
        assert_eq!(
            handle_organization_tasks(&context, &messages).unwrap(),
            results
        );
        assert!(queue.claim(30, 10).unwrap().messages.is_empty());
        assert_eq!(flush_configured_organization_outboxes(&context).unwrap(), 0);
        for (key, other) in [("user_id", "mallory"), ("mem_cube_id", "other")] {
            let mut forged = item.clone();
            forged.metadata[key] = json!(other);
            assert!(facade.cube_update("cube", slot, &id, forged).is_err());
            assert_eq!(
                facade.cube_get("cube", slot, &id).unwrap().unwrap().memory,
                "orchid source"
            );
        }
        item.memory = "updated orchid".into();
        facade.cube_update("cube", slot, &id, item).unwrap();
        let updated = facade.cube_get("cube", slot, &id).unwrap().unwrap();
        assert_eq!(updated.metadata["user_id"], "alice");
        assert_eq!(updated.metadata["mem_cube_id"], "cube");
        let snapshot = facade.cube_export("cube", slot).unwrap();
        assert!(
            snapshot["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|node| node["id"] == id && node["memory"] == "updated orchid")
        );
        assert!(
            snapshot["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|edge| edge["source"] == id
                    && edge["target"] == neighbor.id
                    && edge["type"] == "RELATED")
        );
        facade
            .cube_delete("cube", slot, &[id.clone(), neighbor.id])
            .unwrap();
        assert!(facade.cube_get("cube", slot, &id).unwrap().is_none());
        // The public Cube add path automatically persists and publishes work
        // for async mode, without inheriting another Cube's embedding config.
        let value = context
            .runtime_config
            .project
            .legacy_extra
            .get_mut("memoryCubes")
            .unwrap();
        value["cube"]["text_mem"]["config"]["mode"] = json!("async");
        value["cube"]["text_mem"]["config"]["reorganize"] = json!(true);
        value["cube"]["text_mem"]["config"]["memory_size"] = json!({"WorkingMemory":0});
        configured_cube_backend(&context, "cube", "text").unwrap().call(|graph| async move {
            graph.add_nodes(&[json!({"id":"00000000-0000-4000-8000-000000000001","memory":"must survive async add",
                "metadata":{"memory_type":"WorkingMemory","status":"activated","embedding":[1.,0.]}})]).await.map(|_| ())
        }).unwrap();
        let async_facade =
            crate::memos_service_runtime::MosFacade::new(context.clone(), session.clone());
        let mut automatic = TextualMemoryItem::new("automatic organization");
        automatic.metadata["memory_type"] = json!("LongTermMemory");
        automatic.metadata["status"] = json!("activated");
        automatic.metadata["embedding"] = json!([1., 0.]);
        let automatic_id = automatic.id.clone();
        assert_eq!(
            async_facade
                .cube_add("cube", slot, vec![automatic])
                .unwrap(),
            vec![automatic_id.clone()]
        );
        assert!(
            async_facade
                .cube_get("cube", slot, "00000000-0000-4000-8000-000000000001")
                .unwrap()
                .is_some()
        );
        let automatic_results = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        )
        .unwrap();
        assert_eq!(automatic_results.len(), 1);
        assert_eq!(automatic_results[0].label, "postgres_organize");
        assert!(
            automatic_results[0].error.is_none(),
            "{:?}",
            automatic_results[0].error
        );
        async_facade
            .cube_delete(
                "cube",
                slot,
                &[automatic_id, "00000000-0000-4000-8000-000000000001".into()],
            )
            .unwrap();
        context.allow_write = false;
        let readonly = crate::memos_service_runtime::MosFacade::new(context, session);
        assert!(matches!(
            readonly.cube_delete("cube", slot, &[id]),
            Err(crate::CliError::PermissionDenied)
        ));
    }
}
