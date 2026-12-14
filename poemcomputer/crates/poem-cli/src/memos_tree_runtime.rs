//! Explicit Neo4j tree-memory lifecycle, sharing the configured search pipeline.
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation: String,
    #[serde(default)]
    user_name: Option<String>,
    #[serde(default)]
    items: Vec<poem_memory::memos::TextualMemoryItem>,
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    memory: Option<String>,
    #[serde(default)]
    metadata: Map<String, Value>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    working_limit: Option<usize>,
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    file: Option<std::path::PathBuf>,
    #[serde(default)]
    page: Option<usize>,
    #[serde(default)]
    page_size: Option<usize>,
    #[serde(default)]
    memory_type: Vec<String>,
    #[serde(default)]
    status: Option<Vec<String>>,
    #[serde(default)]
    filter: Option<Value>,
    #[serde(default)]
    include_embedding: bool,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    exclude_ids: Vec<String>,
    #[serde(default)]
    top_k: Option<usize>,
    #[serde(default)]
    min_overlap: Option<usize>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    depth: Option<usize>,
    #[serde(default)]
    center_status: Option<String>,
    #[serde(default)]
    relation: Option<String>,
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    reorganize: bool,
    #[serde(default)]
    organization_mode: Option<String>,
    #[serde(default)]
    graph_binding: Option<String>,
}
pub fn execute(context: &CliContext, input: &str) -> Result<String, CliError> {
    execute_with_task(context, input, None)
}
fn execute_with_task(
    context: &CliContext,
    input: &str,
    task: Option<&str>,
) -> Result<String, CliError> {
    let failure = |reason: String| CliError::InvalidInput { reason };
    let _budget =
        poem_memory::memos_operation_budget::BudgetScope::enter(8, 131072).map_err(failure)?;
    if input.len() > 8 * 1024 * 1024 {
        return Err(failure(t("cli.memosTreeRuntime.requestTooLarge")));
    }
    let mut request: Request = serde_json::from_str(input)
        .map_err(|_| failure(t("cli.memosTreeRuntime.invalidRequest")))?;
    let record_scope = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (key, value) in &record_scope {
        if request.metadata.get(key).is_some_and(|v| v != value) {
            return Err(failure(t("cli.memosTreeRuntime.metadataOverridesScope")));
        }
        request.metadata.insert(key.clone(), value.clone());
        for item in &mut request.items {
            let metadata = item
                .metadata
                .as_object_mut()
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.itemMetadataNotObject")))?;
            if metadata.get(key).is_some_and(|v| v != value) {
                return Err(failure(t("cli.memosTreeRuntime.itemOverridesScope")));
            }
            metadata.insert(key.clone(), value.clone());
        }
    }
    if !record_scope.is_empty() {
        let fixed = Value::Object(record_scope.clone());
        request.filter = Some(match request.filter.take() {
            Some(filter) => json!({"and":[fixed,filter]}),
            None => fixed,
        });
    }
    let write = match request.operation.as_str() {
        "get" | "get_by_ids" | "working" | "size" | "get_all" | "export" => false,
        "neighbors" | "children" | "subgraph" | "candidates" | "edges" => false,
        "add" | "replace_working" | "update" | "delete" | "clear" | "create_index" => true,
        "dump" | "load" | "import" => true,
        "link" | "unlink" | "organize" | "reorganize" | "enqueue_organize" | "optimize" => true,
        _ => return Err(failure(t("cli.memosTreeRuntime.unknownOperation"))),
    };
    if write && !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if !record_scope.is_empty() {
        let owner = record_scope
            .get("user_id")
            .and_then(Value::as_str)
            .ok_or_else(|| failure(t("cli.memosTreeRuntime.graphScopeRequiresUserId")))?;
        let cube = record_scope
            .get("mem_cube_id")
            .and_then(Value::as_str)
            .ok_or_else(|| failure(t("cli.memosTreeRuntime.graphScopeRequiresCubeId")))?;
        let principal = context
            .config
            .get("userId")
            .or_else(|| context.config.get("accountId"))
            .map(String::as_str);
        if principal != Some(owner) {
            return Err(failure(t("cli.memosTreeRuntime.graphScopeMismatch")));
        }
        crate::memory::validate_graph_scope_access(context, owner, cube, write).map_err(failure)?;
    }
    let config = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryGraph")
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.memoryGraphRequired")))?;
    let graph_factory = poem_config::memos_graph_config::GraphDBConfigFactory::parse(
        config,
        &context.workspace_root,
    )
    .map_err(failure)?;
    let community_vectors = match &graph_factory {
        poem_config::memos_graph_config::GraphDBConfigFactory::Neo4jCommunity(_, vec) => {
            Some(vec.clone())
        }
        _ => None,
    };
    let config = graph_factory
        .neo4j_config()
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.lifecycleRequiresNeo4j")))?;
    if config.use_multi_db || config.auto_create {
        return Err(failure(t("cli.memosTreeRuntime.physicalLifecycleNotBound")));
    }
    let poem_config::memos_graph_config::GraphUri::Single(endpoint) = &config.uri else {
        return Err(failure(t("cli.memosTreeRuntime.singleEndpointRequired")));
    };
    let tenant = config
        .user_name
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.tenantRequired")))?;
    if request
        .user_name
        .as_ref()
        .is_some_and(|user| user != &tenant)
    {
        return Err(failure(t("cli.memosTreeRuntime.tenantMismatch")));
    }
    use sha2::{Digest, Sha256};
    let graph_binding = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([endpoint, config.db_name, tenant]))
                .map_err(|e| failure(e.to_string()))?
        )
    );
    if request
        .graph_binding
        .as_ref()
        .is_some_and(|expected| expected != &graph_binding)
    {
        return Err(failure(t("cli.memosTreeRuntime.queuedTargetChanged")));
    }
    let organization_mode = request.organization_mode.as_deref().unwrap_or("sync");
    if !matches!(organization_mode, "sync" | "durable") {
        return Err(failure(t("cli.memosTreeRuntime.organizationModeInvalid")));
    }
    let client = poem_api::memos_neo4j::Neo4jHttp::new(
        endpoint,
        &config.db_name,
        config.user.clone(),
        config.password.clone(),
        crate::runtime::model_api_network_guard(context),
        context.timeout,
    )
    .map_err(failure)?;
    let community_backend = matches!(
        &context.runtime_config.project.legacy_extra["memoryGraph"]["backend"],
        Value::String(backend) if backend == "neo4j-community"
    );
    if request.operation == "create_index" {
        if community_backend {
            // Neo4j Community has no vector indexes. The configured external
            // VecDB collection is initialized below by its native adapter.
            let vector_config = config
                .vec_config
                .as_ref()
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.neo4jRequiresVecConfig")))?;
            let (store, _) = crate::memos_general_vectors::Store::new(
                context,
                vector_config,
                Some(config.embedding_dimension),
            )
            .map_err(failure)?;
            store.initialize().map_err(failure)?;
            return Ok(json!({"created":true,"backend":"neo4j-community"}).to_string());
        }
        let dimensions = usize::try_from(config.embedding_dimension)
            .map_err(|_| failure(t("cli.memosTreeRuntime.invalidDimension")))?;
        client
            .create_index(&poem_api::memos_neo4j::VectorIndexConfig {
                dimensions,
                ..Default::default()
            })
            .map_err(failure)?;
        return Ok(json!({"created":true}).to_string());
    }
    let graph = poem_api::memos_neo4j::TenantGraph::new(client, tenant.clone()).map_err(failure)?;
    let community_store = if let Some(vec_config) = community_vectors.as_ref() {
        Some(
            crate::memos_general_vectors::Store::new(
                context,
                vec_config,
                Some(config.embedding_dimension),
            )
            .map_err(failure)?
            .0,
        )
    } else {
        None
    };
    if let Some(store) = community_store.as_ref() {
        store.initialize().map_err(failure)?;
    }
    let limit = request.working_limit.unwrap_or(20);
    if limit > 10000 {
        return Err(failure(t("cli.memosTreeRuntime.workingLimitExceeded")));
    }
    let output = match request.operation.as_str() {
        "optimize" => optimize_tree(
            context,
            &graph,
            request.scope.as_deref().unwrap_or("LongTermMemory"),
            request.page_size.unwrap_or(10000),
            request.reorganize,
        )?,
        "enqueue_organize" => enqueue_organization(
            context,
            &tenant,
            &graph_binding,
            &request.ids,
            request.top_k.unwrap_or(8),
            &request.exclude_ids,
        )?,
        "organize" => {
            let id = request
                .id
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.organizeRequiresId")))?;
            organize_node(
                context,
                &graph,
                id,
                request.top_k.unwrap_or(8),
                &request.exclude_ids,
                task,
                community_store.as_ref(),
            )?
        }
        "reorganize" => {
            let top_k = request.top_k.unwrap_or(8);
            if !(1..=100).contains(&top_k) {
                return Err(failure(t("cli.memosTreeRuntime.topKRange")));
            }
            let batch_limit = request.page_size.unwrap_or(100);
            if !(1..=1000).contains(&batch_limit) {
                return Err(failure(t("cli.memosTreeRuntime.reorganizePageSizeRange")));
            }
            let candidates = graph
                .get_structure_optimization_candidates_scoped(
                    request.scope.as_deref().unwrap_or("LongTermMemory"),
                    &record_scope,
                )
                .map_err(failure)?;
            let excluded: std::collections::HashSet<_> = request.exclude_ids.iter().collect();
            let mut seen = std::collections::HashSet::new();
            let ids = candidates
                .iter()
                .filter_map(|node| node["id"].as_str())
                .filter(|id| !excluded.contains(&id.to_string()))
                .filter(|id| seen.insert((*id).to_owned()))
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let mut results = Vec::new();
            let mut errors = Vec::new();
            for id in ids.iter().take(batch_limit) {
                match organize_node(
                    context,
                    &graph,
                    id,
                    top_k,
                    &request.exclude_ids,
                    None,
                    community_store.as_ref(),
                ) {
                    Ok(result) => results.push(json!({"id":id,"result":result})),
                    Err(error) => errors.push(json!({"id":id,"error":error.to_string()})),
                }
            }
            json!({"candidate_count":ids.len(),"processed":results.len(),
                "failed":errors.len(),"remaining":ids.len().saturating_sub(batch_limit),
                "results":results,"errors":errors})
        }
        "neighbors" => {
            let top_k = request.top_k.unwrap_or(5);
            let min_overlap = request.min_overlap.unwrap_or(1);
            if !(1..=100).contains(&top_k) {
                return Err(failure(t("cli.memosTreeRuntime.neighborsTopKRange")));
            }
            if !(1..=100).contains(&min_overlap) {
                return Err(failure(t("cli.memosTreeRuntime.neighborsMinOverlapRange")));
            }
            let neighbors = graph
                .get_neighbors_by_tag_scoped(
                    &request.tags,
                    &request.exclude_ids,
                    top_k,
                    min_overlap,
                    &record_scope,
                )
                .map_err(failure)?;
            json!(neighbors)
        }
        "children" => json!(
            graph
                .get_children_scoped(
                    request
                        .id
                        .as_deref()
                        .ok_or_else(|| failure(t("cli.memosTreeRuntime.childrenRequiresId")))?,
                    &record_scope
                )
                .map_err(failure)?
        ),
        "candidates" => json!(
            graph
                .get_structure_optimization_candidates_scoped(
                    request.scope.as_deref().unwrap_or("LongTermMemory"),
                    &record_scope
                )
                .map_err(failure)?
                .into_iter()
                .map(|mut node| {
                    node.as_object_mut().unwrap().remove("_source_snapshot");
                    node
                })
                .collect::<Vec<_>>()
        ),
        "subgraph" => graph
            .get_subgraph_scoped(
                request
                    .id
                    .as_deref()
                    .ok_or_else(|| failure(t("cli.memosTreeRuntime.subgraphRequiresId")))?,
                request.depth.unwrap_or(2),
                Some(request.center_status.as_deref().unwrap_or("activated")),
                &record_scope,
            )
            .map_err(failure)?,
        "edges" => json!(
            graph
                .get_edges_scoped(
                    request
                        .id
                        .as_deref()
                        .ok_or_else(|| failure(t("cli.memosTreeRuntime.edgesRequiresId")))?,
                    request.relation.as_deref().unwrap_or("ANY"),
                    request.direction.as_deref().unwrap_or("ANY"),
                    &record_scope
                )
                .map_err(failure)?
        ),
        "link" | "unlink" => {
            let source = request
                .id
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.linkRequiresId")))?;
            let target = request
                .target
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.linkRequiresTarget")))?;
            let kind = request
                .relation
                .as_deref()
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.linkRequiresRelation")))?;
            let changed = if request.operation == "link" {
                graph.mutate_edge_scoped(source, target, kind, false, &record_scope)
            } else {
                graph.mutate_edge_scoped(source, target, kind, true, &record_scope)
            }
            .map_err(failure)?;
            json!({"changed":changed})
        }
        "get_all" | "export" | "dump" => {
            let options = poem_api::memos_neo4j::GraphExportOptions {
                page: request.page,
                page_size: request.page_size,
                memory_type: request.memory_type,
                status: request.status,
                filter: request.filter,
                include_embedding: request.include_embedding,
            };
            let data = graph.export_graph(&options).map_err(failure)?;
            if request.operation == "dump" {
                let file = request
                    .file
                    .ok_or_else(|| failure(t("cli.memosTreeRuntime.dumpRequiresFile")))?;
                let file = if file.is_absolute() {
                    file
                } else {
                    context.workspace_root.join(file)
                };
                let guard = poem_permission::PathGuard::new([context.workspace_root.clone()])
                    .map_err(|e| failure(e.to_string()))?;
                let path = guard
                    .guard_resolve_for_write(&file)
                    .map_err(|e| failure(e.to_string()))?;
                let text =
                    serde_json::to_string_pretty(&data).map_err(|e| failure(e.to_string()))?;
                poem_session::atomic_write_text(&path.normalized, &text)
                    .map_err(|e| failure(e.to_string()))?;
                json!({"file":path.normalized,"total_nodes":data["total_nodes"],"total_edges":data["total_edges"]})
            } else {
                data
            }
        }
        "load" | "import" => {
            let data = if request.operation == "load" {
                let file = request
                    .file
                    .ok_or_else(|| failure(t("cli.memosTreeRuntime.loadRequiresFile")))?;
                let file = if file.is_absolute() {
                    file
                } else {
                    context.workspace_root.join(file)
                };
                let guard = poem_permission::PathGuard::new([context.workspace_root.clone()])
                    .map_err(|e| failure(e.to_string()))?;
                let path = guard
                    .guard_resolve(&file)
                    .map_err(|e| failure(e.to_string()))?;
                let bytes = path
                    .read_bytes_limited(64 * 1024 * 1024)
                    .map_err(|e| failure(e.to_string()))?;
                serde_json::from_slice(&bytes)
                    .map_err(|_| failure(t("cli.memosTreeRuntime.invalidGraphFile")))?
            } else {
                request
                    .data
                    .ok_or_else(|| failure(t("cli.memosTreeRuntime.importRequiresData")))?
            };
            let imported = graph
                .import_graph_scoped(&data, &record_scope)
                .map_err(failure)?;
            if let Some(store) = community_store.as_ref() {
                let mut nodes = Vec::new();
                for kind in [
                    "WorkingMemory",
                    "LongTermMemory",
                    "UserMemory",
                    "OuterMemory",
                ] {
                    nodes.extend(
                        graph
                            .get_all_memory_items(
                                kind,
                                None,
                                Some(&Value::Object(record_scope.clone())),
                                true,
                            )
                            .map_err(failure)?,
                    );
                }
                let points = vector_points_from_nodes(&nodes)?;
                if !points.is_empty() {
                    store.add(&points).map_err(failure)?;
                }
            }
            imported
        }
        "get" => {
            let id = request
                .id
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.getRequiresId")))?;
            let mut nodes = graph
                .get_nodes_scoped(&[id], true, &record_scope)
                .map_err(failure)?;
            nodes
                .pop()
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.memoryNotFound")))?
        }
        "get_by_ids" => json!(
            graph
                .get_nodes_scoped(&request.ids, true, &record_scope)
                .map_err(failure)?
        ),
        "working" => {
            let mut nodes = graph
                .get_all_memory_items(
                    "WorkingMemory",
                    None,
                    Some(&Value::Object(record_scope.clone())),
                    true,
                )
                .map_err(failure)?;
            nodes.sort_by(|a, b| {
                b["metadata"]["updated_at"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(a["metadata"]["updated_at"].as_str().unwrap_or(""))
            });
            json!(nodes)
        }
        "size" => {
            let mut counts = Map::new();
            for kind in [
                "WorkingMemory",
                "LongTermMemory",
                "RawFileMemory",
                "UserMemory",
            ] {
                counts.insert(
                    kind.into(),
                    json!(
                        graph
                            .get_memory_count_scoped(kind, &record_scope)
                            .map_err(failure)?
                    ),
                );
            }
            Value::Object(counts)
        }
        "delete" => {
            let deleted = graph
                .delete_nodes_scoped(&request.ids, &record_scope)
                .map_err(failure)?;
            if let Some(store) = community_store.as_ref() {
                store
                    .delete_scoped(&request.ids, &record_scope)
                    .map_err(failure)?;
            }
            json!({"deleted":deleted})
        }
        "clear" => {
            let vector_scope = vector_scope_from_graph_scope(&record_scope);
            let vector_ids = if let Some(store) = community_store.as_ref() {
                store
                    .get_by_filter(&vector_scope, 1_000_000)
                    .map_err(failure)?
                    .into_iter()
                    .map(|point| point.id)
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let deleted = graph.clear_scoped(&record_scope).map_err(failure)?;
            if let Some(store) = community_store.as_ref() {
                store
                    .delete_scoped(&vector_ids, &vector_scope)
                    .map_err(failure)?;
            }
            json!({"deleted":deleted})
        }
        "update" => {
            let id = request
                .id
                .ok_or_else(|| failure(t("cli.memosTreeRuntime.updateRequiresId")))?;
            let mut fields = request.metadata;
            if let Some(memory) = request.memory {
                fields.insert("memory".into(), json!(memory));
            }
            let updated = graph
                .update_node_scoped(&id, &fields, &record_scope)
                .map_err(failure)?;
            if updated {
                if let Some(store) = community_store.as_ref() {
                    let node = graph
                        .get_nodes_scoped(&[id.clone()], true, &record_scope)
                        .map_err(failure)?;
                    let points = vector_points_from_nodes(&node)?;
                    store.add(&points).map_err(failure)?;
                }
            }
            json!({"updated":updated})
        }
        "add" => {
            if request.reorganize {
                if !(1..=100).contains(&request.top_k.unwrap_or(8)) {
                    return Err(failure(t("cli.memosTreeRuntime.topKRange")));
                }
                let extra = &context.runtime_config.project.legacy_extra;
                let model = extra
                    .get("memoryStructureLlm")
                    .or_else(|| extra.get("memoryRecallLlm"))
                    .ok_or_else(|| failure(t("cli.memosTreeRuntime.reorganizeRequiresLlm")))?;
                poem_config::memos_llm::LlmConfigFactory::parse(model, &std::env::vars().collect())
                    .map_err(failure)?;
                if crate::memory::embedding_config(context)?.is_none() {
                    return Err(failure(t(
                        "cli.memosTreeRuntime.reorganizeRequiresEmbedding",
                    )));
                }
            }
            let mode = request.mode.as_deref().unwrap_or("sync");
            if !matches!(mode, "sync" | "async") {
                return Err(failure(t("cli.memosTreeRuntime.modeInvalid")));
            }
            let now = chrono::Local::now()
                .naive_local()
                .format("%Y-%m-%dT%H:%M:%S%.6f")
                .to_string();
            let plan = poem_memory::memos_tree_lifecycle::prepare_batch(&request.items, &now)
                .map_err(failure)?;
            for item in &plan.nodes {
                if item["metadata"]["user_name"]
                    .as_str()
                    .is_some_and(|value| value != tenant)
                {
                    return Err(failure(t("cli.memosTreeRuntime.itemTenantMismatch")));
                }
            }
            let mut written = 0;
            for chunk in plan.nodes.chunks(5) {
                written += graph
                    .add_nodes_batch_scoped(chunk, &record_scope)
                    .map_err(failure)?;
            }
            if let Some(store) = community_store.as_ref() {
                let points = vector_points_from_nodes(&plan.nodes)?;
                if !points.is_empty() {
                    store.add(&points).map_err(failure)?;
                }
            }
            let cleanup_error = if mode == "sync" {
                let scope = context
                    .runtime_config
                    .project
                    .legacy_extra
                    .get("memoryCubeScope")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let before = community_store
                    .as_ref()
                    .and_then(|_| graph.get_memory_ids_scoped("WorkingMemory", &scope).ok());
                match graph.remove_oldest_memory_scoped("WorkingMemory", limit, &scope) {
                    Err(error) => Some(error),
                    Ok(_) => {
                        if let (Some(store), Some(before)) = (community_store.as_ref(), before) {
                            match graph.get_memory_ids_scoped("WorkingMemory", &scope) {
                                Ok(after) => {
                                    let retained =
                                        after.into_iter().collect::<std::collections::HashSet<_>>();
                                    let removed = before
                                        .into_iter()
                                        .filter(|id| !retained.contains(id))
                                        .collect::<Vec<_>>();
                                    if !removed.is_empty() {
                                        store.delete_scoped(&removed, &scope).err()
                                    } else {
                                        None
                                    }
                                }
                                Err(error) => Some(error),
                            }
                        } else {
                            None
                        }
                    }
                }
            } else {
                None
            };
            let mut organization = Vec::new();
            if request.reorganize && organization_mode == "sync" {
                for node in &plan.nodes {
                    if let Some(id) = node["id"].as_str() {
                        let result = match organize_node(
                            context,
                            &graph,
                            id,
                            request.top_k.unwrap_or(8),
                            &request.exclude_ids,
                            None,
                            community_store.as_ref(),
                        ) {
                            Ok(value) => json!({"id":id,"result":value}),
                            Err(error) => json!({"id":id,"error":error.to_string()}),
                        };
                        organization.push(result);
                    }
                }
            }
            let queued = if request.reorganize && organization_mode == "durable" {
                let ids = plan
                    .nodes
                    .iter()
                    .filter_map(|node| node["id"].as_str())
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                // The graph commit has happened. Report queue errors in the response so
                // callers can retry submission without replaying the memory insertion.
                match enqueue_organization(
                    context,
                    &tenant,
                    &graph_binding,
                    &ids,
                    request.top_k.unwrap_or(8),
                    &request.exclude_ids,
                ) {
                    Ok(result) => result,
                    Err(error) => json!({"error":error.to_string()}),
                }
            } else {
                Value::Null
            };
            json!({"ids":plan.ids,"written":written,"cleanup_error":cleanup_error,
                "organization":organization,"queued_organization":queued})
        }
        "replace_working" => {
            let now = chrono::Local::now()
                .naive_local()
                .format("%Y-%m-%dT%H:%M:%S%.6f")
                .to_string();
            let nodes = request
                .items
                .into_iter()
                .take(limit)
                .map(|item| {
                    let mut metadata = item.metadata;
                    metadata["memory_type"] = json!("WorkingMemory");
                    metadata["updated_at"] = json!(now);
                    json!({"id":item.id,"memory":item.memory,"metadata":metadata})
                })
                .collect::<Vec<_>>();
            let written = graph
                .add_nodes_batch_scoped(&nodes, &record_scope)
                .map_err(failure)?;
            if let Some(store) = community_store.as_ref() {
                let points = vector_points_from_nodes(&nodes)?;
                if !points.is_empty() {
                    store.add(&points).map_err(failure)?;
                }
            }
            let before = community_store
                .as_ref()
                .map(|_| graph.get_memory_ids_scoped("WorkingMemory", &record_scope))
                .transpose()
                .map_err(failure)?;
            let removed = graph
                .remove_oldest_memory_scoped("WorkingMemory", limit, &record_scope)
                .map_err(failure)?;
            if let (Some(store), Some(before)) = (community_store.as_ref(), before) {
                let after = graph
                    .get_memory_ids_scoped("WorkingMemory", &record_scope)
                    .map_err(failure)?;
                let retained = after.into_iter().collect::<std::collections::HashSet<_>>();
                let removed_ids = before
                    .into_iter()
                    .filter(|id| !retained.contains(id))
                    .collect::<Vec<_>>();
                if !removed_ids.is_empty() {
                    store
                        .delete_scoped(&removed_ids, &record_scope)
                        .map_err(failure)?;
                }
            }
            json!({"written":written,"removed":removed})
        }
        _ => unreachable!(),
    };
    serde_json::to_string_pretty(&output).map_err(|e| failure(e.to_string()))
}

fn enqueue_organization(
    context: &CliContext,
    tenant: &str,
    binding: &str,
    ids: &[String],
    top_k: usize,
    exclude_ids: &[String],
) -> Result<Value, CliError> {
    let failure = |reason: &str| CliError::InvalidInput {
        reason: reason.into(),
    };
    if ids.len() > 1000
        || ids.iter().any(|id| id.trim().is_empty())
        || !(1..=100).contains(&top_k)
        || exclude_ids.len() > 10000
    {
        return Err(failure(&t("cli.memosTreeRuntime.invalidQueueBatch")));
    }
    let session = crate::memory::current_memory_session_id(context)?;
    let access = crate::memory::memory_access_context(context, &session);
    let user = access.user_id.ok_or(CliError::PermissionDenied)?;
    let queue = crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
        context.clone(),
        session.clone(),
    );
    let mut seen = std::collections::HashSet::new();
    let mut tasks = Vec::new();
    let mut errors = Vec::new();
    for id in ids.iter().filter(|id| seen.insert((*id).clone())) {
        let content = json!({"operation":"organize","id":id,"top_k":top_k,
            "exclude_ids":exclude_ids,"user_name":tenant,"graph_binding":binding})
        .to_string();
        let message: poem_memory::memos_scheduler::ScheduleMessageItem =
            serde_json::from_value(json!({"user_id":user,"mem_cube_id":access.workspace_id,
                "session_id":session.as_str(),"label":"tree_organize","content":content}))
            .map_err(|_| failure(&t("cli.memosTreeRuntime.cannotBuildOrganizationTask")))?;
        match queue.enqueue(&message) {
            Ok(()) => tasks.push(json!({"id":id,"task_id":message.item_id})),
            Err(error) => errors.push(json!({"id":id,"error":error.to_string()})),
        }
    }
    Ok(json!({"tasks":tasks,"errors":errors}))
}

fn vector_points_from_nodes(
    nodes: &[Value],
) -> Result<Vec<poem_api::memos_qdrant::VectorItem>, CliError> {
    let mut points = Vec::with_capacity(nodes.len());
    for node in nodes {
        let id = node["id"].as_str().ok_or_else(|| CliError::InvalidInput {
            reason: t("cli.memosTreeRuntime.vectorNodeIdMissing"),
        })?;
        let memory = node["memory"]
            .as_str()
            .ok_or_else(|| CliError::InvalidInput {
                reason: t("cli.memosTreeRuntime.vectorMemoryMissing"),
            })?;
        let metadata = node["metadata"]
            .as_object()
            .ok_or_else(|| CliError::InvalidInput {
                reason: t("cli.memosTreeRuntime.vectorMetadataMissing"),
            })?;
        let vector = metadata
            .get("embedding")
            .and_then(Value::as_array)
            .ok_or_else(|| CliError::InvalidInput {
                reason: t_with_params("cli.memosTreeRuntime.nodeNoEmbedding", &[("id", id)]),
            })?
            .iter()
            .map(|value| {
                value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| CliError::InvalidInput {
                        reason: t_with_params(
                            "cli.memosTreeRuntime.nodeInvalidEmbedding",
                            &[("id", id)],
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if vector.is_empty() {
            return Err(CliError::InvalidInput {
                reason: t_with_params("cli.memosTreeRuntime.nodeEmptyEmbedding", &[("id", id)]),
            });
        }
        let mut payload = node
            .as_object()
            .cloned()
            .ok_or_else(|| CliError::InvalidInput {
                reason: t("cli.memosTreeRuntime.vectorNodeNotObject"),
            })?;
        let mut metadata_payload = metadata.clone();
        for field in [
            "embedding",
            "embedding_1024",
            "embedding_3072",
            "embedding_768",
        ] {
            metadata_payload.remove(field);
        }
        payload.insert("metadata".into(), Value::Object(metadata_payload));
        if memory.is_empty() {
            return Err(CliError::InvalidInput {
                reason: t("cli.memosTreeRuntime.vectorMemoryEmpty"),
            });
        }
        points.push(poem_api::memos_qdrant::VectorItem {
            id: id.into(),
            vector: Some(vector),
            score: None,
            payload: Some(payload),
        });
    }
    Ok(points)
}

fn vector_scope_from_graph_scope(scope: &Map<String, Value>) -> Map<String, Value> {
    scope
        .iter()
        .map(|(key, value)| (format!("metadata.{key}"), value.clone()))
        .collect()
}

/// Durable dispatch accepts only bound single-node organization, never arbitrary
/// tree commands supplied through queue content.
pub fn handle_organization_tasks(
    context: &CliContext,
    messages: &[poem_memory::memos_scheduler::ScheduleMessageItem],
) -> Result<Value, String> {
    // Validate the complete group before executing any remote write.
    for message in messages {
        if !matches!(message.label.as_str(), "tree_organize" | "tree_optimize")
            || message.content.len() > 8 * 1024 * 1024
        {
            return Err(t("cli.memosTreeRuntime.invalidOrganizationTask"));
        }
        let request: Request = serde_json::from_str(&message.content)
            .map_err(|_| t("cli.memosTreeRuntime.invalidOrganizationPayload"))?;
        let operation_valid = if message.label == "tree_optimize" {
            request.operation == "optimize"
                && matches!(
                    request.scope.as_deref(),
                    Some("LongTermMemory" | "UserMemory")
                )
        } else {
            request.operation == "organize" && request.id.as_ref().is_some_and(|id| !id.is_empty())
        };
        if !operation_valid || request.graph_binding.is_none() || request.user_name.is_none() {
            return Err(t("cli.memosTreeRuntime.taskRequiresBinding"));
        }
    }
    let mut results = Vec::new();
    for message in messages {
        let output = execute_with_task(context, &message.content, Some(&message.item_id))
            .map_err(|error| error.to_string())?;
        let result: Value = serde_json::from_str(&output).map_err(|error| error.to_string())?;
        if message.label == "tree_optimize"
            && (result["deadline_reached"] == true
                || result["errors"]
                    .as_array()
                    .is_some_and(|errors| !errors.is_empty()))
        {
            return Err(t_with_params(
                "cli.memosTreeRuntime.remoteOptimizationIncomplete",
                &[
                    ("taskId", message.item_id.as_str()),
                    ("result", result.to_string().as_str()),
                ],
            ));
        }
        results.push(json!({"task_id":message.item_id,"result":result}));
    }
    Ok(json!(results))
}

fn organize_node(
    context: &CliContext,
    graph: &poem_api::memos_neo4j::TenantGraph,
    id: &str,
    top_k: usize,
    exclude_ids: &[String],
    task: Option<&str>,
    community_store: Option<&crate::memos_general_vectors::Store>,
) -> Result<Value, CliError> {
    let failure = |reason: String| CliError::InvalidInput { reason };
    let mut cube_scope = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut source = graph
        .get_nodes_with_snapshots(&[id.into()], &cube_scope)
        .map_err(failure)?
        .into_iter()
        .next()
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.organizeSourceNotFound")))?;
    let mut snapshots = vec![
        source
            .as_object_mut()
            .and_then(|node| node.remove("_source_snapshot"))
            .ok_or_else(|| failure(t("cli.memosTreeRuntime.sourceSnapshotMissing")))?,
    ];
    let source: poem_memory::memos::TextualMemoryItem =
        serde_json::from_value(source).map_err(|e| failure(e.to_string()))?;
    // Scheduled organization can reconstruct its Cube from the persisted source.
    // Apply the same boundary even when the caller is a tenant-wide runtime.
    for key in ["user_id", "mem_cube_id"] {
        if let Some(value) = source.metadata.get(key).filter(|value| !value.is_null()) {
            cube_scope.insert(key.into(), value.clone());
        }
    }
    let cube_filter = (!cube_scope.is_empty()).then(|| Value::Object(cube_scope.clone()));
    if let Some(task) = task {
        if let Some(plan) = graph.organization_plan(task, id).map_err(failure)? {
            return apply_organization_plan(graph, &plan);
        }
    }
    let top_k = top_k;
    if top_k == 0 || top_k > 100 {
        return Err(failure(t("cli.memosTreeRuntime.topKRange")));
    }
    let nearest = if let Some(embedding) = source.metadata["embedding"]
        .as_array()
        .filter(|v| !v.is_empty())
    {
        let vector = embedding
            .iter()
            .map(|v| {
                v.as_f64()
                    .ok_or_else(|| failure(t("cli.memosTreeRuntime.invalidSourceEmbedding")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let hits = if let Some(store) = community_store {
            let mut scope = Map::new();
            for key in ["user_id", "mem_cube_id", "memory_type", "status"] {
                if let Some(value) = source.metadata.get(key).filter(|v| !v.is_null()) {
                    scope.insert(format!("metadata.{key}"), value.clone());
                }
            }
            let scope = if scope.is_empty() {
                cube_scope
                    .iter()
                    .map(|(k, v)| (format!("metadata.{k}"), v.clone()))
                    .collect()
            } else {
                scope
            };
            let mut hits = store
                .search(&vector, top_k.saturating_add(1), &scope)
                .map_err(failure)?;
            let ids = hits.iter().map(|hit| hit.id.clone()).collect::<Vec<_>>();
            let nodes = graph
                .get_nodes_scoped(&ids, true, &cube_scope)
                .map_err(failure)?;
            let scores: std::collections::HashMap<_, _> = hits
                .drain(..)
                .filter_map(|hit| hit.score.map(|s| (hit.id, s)))
                .collect();
            nodes
                .into_iter()
                .map(|mut node| {
                    if let Some(id) = node["id"].as_str() {
                        node["score"] = json!(scores.get(id).copied().unwrap_or_default());
                    }
                    node
                })
                .collect()
        } else {
            graph
                .search_by_embedding(
                    &vector,
                    top_k + 1,
                    source.metadata["memory_type"].as_str(),
                    Some("activated"),
                    None,
                    cube_filter.as_ref(),
                )
                .map_err(failure)?
        };
        let ids = hits
            .iter()
            .filter_map(|hit| hit["id"].as_str())
            .filter(|other| *other != id)
            .take(top_k)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        graph
            .get_nodes_with_snapshots(&ids, &cube_scope)
            .map_err(failure)?
    } else {
        let tags = source.metadata["tags"]
            .as_array()
            .map(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if tags.is_empty() {
            vec![]
        } else {
            graph
                .get_neighbors_by_tag_scoped(&tags, &[id.into()], top_k, 1, &cube_scope)
                .map_err(failure)?
        }
    };
    // Tag selection returns parsed nodes; refresh its exact content and raw
    // snapshot together before supplying any neighbor to the model.
    let nearest_ids = nearest
        .iter()
        .filter_map(|n| n["id"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let nearest = graph
        .get_nodes_with_snapshots(&nearest_ids, &cube_scope)
        .map_err(failure)?;
    snapshots.extend(nearest.iter().map(|node| node["_source_snapshot"].clone()));
    let nearest = nearest
        .into_iter()
        .map(|mut node| {
            node.as_object_mut().unwrap().remove("_source_snapshot");
            serde_json::from_value(node)
        })
        .collect::<Result<Vec<poem_memory::memos::TextualMemoryItem>, _>>()
        .map_err(|e| failure(e.to_string()))?;
    let provider = structure_provider(context)?;
    let embedder = crate::memos_embedding_runtime::ConfiguredEmbedding::from_context(context)
        .map_err(failure)?;
    let embed = |text: &str| {
        let vectors = embedder
            .embed(&[text.into()])
            .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })?;
        vectors
            .into_iter()
            .next()
            .ok_or_else(|| poem_memory::SideQueryError::RequestFailed {
                reason: t("cli.memosTreeRuntime.organizerEmbeddingMissing"),
            })
    };
    let result = poem_memory::memos_relation_detector::process_node_with_provider(
        &source,
        &nearest,
        exclude_ids,
        poem_memory::memos_relation_detector::RelationProcessingOptions {
            top_k,
            ..Default::default()
        },
        &provider,
        &embed,
    )
    .map_err(|e| failure(e.to_string()))?;
    let nodes = result
        .inferred_nodes
        .iter()
        .chain(result.aggregate_nodes.iter())
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| failure(e.to_string()))?;
    let mut allowed = std::collections::HashSet::new();
    allowed.insert(source.id.clone());
    allowed.extend(nearest.iter().map(|item| item.id.clone()));
    allowed.extend(
        result
            .inferred_nodes
            .iter()
            .chain(result.aggregate_nodes.iter())
            .map(|item| item.id.clone()),
    );
    let mut edges = Vec::new();
    for relation in &result.relations {
        let kind = match relation.relation_type.as_str() {
            "CAUSE" | "CONDITION" => "PARENT",
            "RELATE" | "CONFLICT" => "RELATED",
            _ => continue,
        };
        if !allowed.contains(&relation.source_id) || !allowed.contains(&relation.target_id) {
            return Err(failure(t(
                "cli.memosTreeRuntime.organizerRelationUnknownNode",
            )));
        }
        edges.push((relation.source_id.clone(), relation.target_id.clone(), kind));
    }
    for link in &result.sequence_links {
        if let (Some(source), Some(target)) = (link["from_id"].as_str(), link["to_id"].as_str()) {
            if !allowed.contains(source) || !allowed.contains(target) {
                return Err(failure(t(
                    "cli.memosTreeRuntime.organizerSequenceUnknownNode",
                )));
            }
            edges.push((source.into(), target.into(), "FOLLOWING"));
        }
    }
    let plan = json!({"nodes":nodes,"edges":edges,"sources":snapshots,"result":result});
    let plan = if let Some(task) = task {
        graph
            .reserve_organization_plan(task, id, &plan)
            .map_err(failure)?
    } else {
        plan
    };
    apply_organization_plan(graph, &plan)
}

fn apply_organization_plan(
    graph: &poem_api::memos_neo4j::TenantGraph,
    plan: &Value,
) -> Result<Value, CliError> {
    let failure = |reason: String| CliError::InvalidInput { reason };
    let nodes = plan["nodes"]
        .as_array()
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.planNodesInvalid")))?;
    let edges: Vec<(String, String, String)> = serde_json::from_value(plan["edges"].clone())
        .map_err(|_| failure(t("cli.memosTreeRuntime.planEdgesInvalid")))?;
    // Check the complete persisted edge shape before any write.
    if edges.len() > 100000
        || edges
            .iter()
            .any(|(_, _, kind)| !matches!(kind.as_str(), "PARENT" | "RELATED" | "FOLLOWING"))
    {
        return Err(failure(t("cli.memosTreeRuntime.planRelationInvalid")));
    }
    let snapshots = plan["sources"]
        .as_array()
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.planNoSnapshots")))?;
    let (written, linked) = graph
        .apply_derived_plan(nodes, &edges, snapshots)
        .map_err(failure)?;
    Ok(json!({"result":plan["result"],"written_nodes":written,"linked_edges":linked}))
}

fn structure_provider(
    context: &CliContext,
) -> Result<impl poem_memory::SideQueryProvider, CliError> {
    let failure = |reason: String| CliError::InvalidInput { reason };
    let model = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryStructureLlm")
        .or_else(|| {
            context
                .runtime_config
                .project
                .legacy_extra
                .get("memoryRecallLlm")
        })
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.organizeRequiresLlm")))?;
    let model = poem_config::memos_llm::LlmConfigFactory::parse(model, &std::env::vars().collect())
        .map_err(failure)?
        .resolve_with_preferences(
            "organize",
            context
                .runtime_config
                .project
                .legacy_extra
                .get("runtimePreferences")
                .unwrap_or(&serde_json::Value::Null),
        )
        .map_err(failure)?;
    struct Provider(crate::memos_llm_factory::ModelLlm);
    impl poem_memory::SideQueryProvider for Provider {
        fn query_batch(
            &self,
            system: &str,
            users: &[String],
        ) -> Result<Vec<String>, poem_memory::SideQueryError> {
            self.0
                .generate_text_batch_for_operation("memory_consolidate", system, users)
                .map_err(|reason| poem_memory::SideQueryError::RequestFailed { reason })
        }

        fn query(&self, system: &str, user: &str) -> Result<String, poem_memory::SideQueryError> {
            let fail = |reason| poem_memory::SideQueryError::RequestFailed { reason };
            match self
                .0
                .generate_for_operation(
                    "memory_consolidate",
                    &json!([{"role":"system","content":system},{"role":"user","content":user}]),
                    &Default::default(),
                )
                .map_err(fail)?
            {
                poem_memory::memos_openai::Completion::Text(text) => Ok(text),
                _ => Err(fail(t("cli.memosTreeRuntime.organizerExpectedText"))),
            }
        }
    }
    let provider = Provider(
        crate::memos_llm_factory::ModelLlm::from_context(context, model).map_err(failure)?,
    );
    Ok(provider)
}

/// Remote summary-tree construction using the same partition and summary cores
/// as canonical storage. Each completed group remains committed on later error.
fn optimize_tree(
    context: &CliContext,
    graph: &poem_api::memos_neo4j::TenantGraph,
    scope: &str,
    candidate_limit: usize,
    resolve_relations: bool,
) -> Result<Value, CliError> {
    let failure = |reason: String| CliError::InvalidInput { reason };
    if !matches!(scope, "LongTermMemory" | "UserMemory") || !(20..=10000).contains(&candidate_limit)
    {
        return Err(failure(t("cli.memosTreeRuntime.optimizeRequirements")));
    }
    let started = std::time::Instant::now();
    let cube_scope = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryCubeScope")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let raw = graph
        .get_structure_optimization_candidates_scoped(scope, &cube_scope)
        .map_err(failure)?;
    let total = raw.len();
    if total < 20 {
        return Ok(json!({"candidates":total,"parents":0,"clusters":0,"errors":[]}));
    }
    // Refuse truncation: partial arbitrary selection would change the partition.
    if total > candidate_limit {
        return Err(failure(t("cli.memosTreeRuntime.candidatesExceedPageSize")));
    }
    let snapshots = raw
        .iter()
        .map(|node| {
            (
                node["id"].as_str().unwrap_or_default().to_owned(),
                node["_source_snapshot"].clone(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let nodes = raw
        .into_iter()
        .map(|mut node| {
            node.as_object_mut().unwrap().remove("_source_snapshot");
            serde_json::from_value(node)
        })
        .collect::<Result<Vec<poem_memory::memos::TextualMemoryItem>, _>>()
        .map_err(|e| failure(e.to_string()))?;
    let mut spaces = std::collections::BTreeMap::new();
    for node in nodes {
        let dimension = node.metadata["embedding"].as_array().map_or(0, Vec::len);
        let model = node.metadata["embedding_model"].as_str().map(str::to_owned);
        let version = node.metadata["embedding_version"]
            .as_str()
            .map(str::to_owned);
        spaces
            .entry((
                model,
                version,
                dimension,
                node.metadata.get("user_id").map(Value::to_string),
                node.metadata.get("mem_cube_id").map(Value::to_string),
            ))
            .or_insert_with(Vec::new)
            .push(node);
    }
    let provider = structure_provider(context)?;
    let client = crate::memos_embedding_runtime::ConfiguredEmbedding::from_context(context)
        .map_err(failure)?;
    let embed = |text: &str| {
        let error = |reason| poem_memory::SideQueryError::RequestFailed { reason };
        client
            .embed(&[text.into()])
            .map_err(error)?
            .into_iter()
            .next()
            .ok_or_else(|| error(t("cli.memosTreeRuntime.summaryEmbeddingMissing")))
    };
    let mut parents = 0;
    let mut linked = 0;
    let mut clusters = 0;
    let mut errors = Vec::new();
    let mut deadline_reached = false;
    'spaces: for nodes in spaces.into_values().filter(|nodes| nodes.len() >= 20) {
        for group in poem_memory::memos_partition::partition_default(&nodes).map_err(failure)? {
            if started.elapsed() >= context.timeout {
                deadline_reached = true;
                break 'spaces;
            }
            let ids = group.iter().map(|node| node.id.clone()).collect::<Vec<_>>();
            let plan = match poem_memory::memos_structure::plan_cluster(
                &group, scope, 4, &provider, &embed,
            ) {
                Ok(plan) => plan,
                Err(error) => {
                    errors.push(json!({"ids":ids,"error":error.to_string()}));
                    continue;
                }
            };
            if started.elapsed() >= context.timeout {
                deadline_reached = true;
                break 'spaces;
            }
            let nodes = plan
                .parents
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| failure(e.to_string()))?;
            let edges = plan
                .parent_edges
                .iter()
                .map(|(parent, child)| json!([parent, child, "PARENT"]))
                .collect::<Vec<_>>();
            let result = apply_organization_plan(
                graph,
                &json!({"nodes":nodes,"edges":edges,"sources":ids.iter().map(|id|snapshots.get(id).cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(),"result":null}),
            );
            match result {
                Ok(value) => {
                    parents += value["written_nodes"].as_u64().unwrap_or(0);
                    linked += value["linked_edges"].as_u64().unwrap_or(0);
                    clusters += 1;
                }
                Err(error) => {
                    errors.push(
                        json!({"ids":ids,"error":error.to_string(),"partial_write_possible":false}),
                    );
                    continue;
                }
            }
            if resolve_relations {
                for id in &ids {
                    if started.elapsed() >= context.timeout {
                        deadline_reached = true;
                        break 'spaces;
                    }
                    if let Err(error) = organize_node(context, graph, id, 10, &ids, None, None) {
                        errors.push(json!({"id":id,"stage":"relations","error":error.to_string()}));
                    }
                }
            }
        }
    }
    Ok(
        json!({"candidates":total,"parents":parents,"clusters":clusters,
        "linked_edges":linked,"deadline_reached":deadline_reached,"errors":errors}),
    )
}

/// Persist both remote optimization scopes and their shared clock atomically.
/// Scheduling itself does not contact Neo4j or start another worker thread.
pub fn enqueue_periodic_optimization(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    settings: &poem_config::memory_scheduler::MemorySchedulerSettings,
    now: i64,
) -> Result<bool, CliError> {
    let failure = |reason: String| CliError::Config { reason };
    if !context.allow_write
        || !settings.enabled
        || !settings.graph_optimization
        || settings.graph_optimization_target != "neo4j"
        || crate::memory::memory_mode(context)? != "memos"
    {
        return Ok(false);
    }
    let value = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryGraph")
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.remoteRequiresMemoryGraph")))?;
    let config = poem_config::memos_graph_config::GraphDBConfigFactory::parse(
        value,
        &context.workspace_root,
    )
    .map_err(failure)?;
    let config = config
        .neo4j_config()
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.remoteRequiresNeo4j")))?;
    if config.use_multi_db || config.auto_create {
        return Err(failure(t("cli.memosTreeRuntime.physicalLifecycleNotBound")));
    }
    let poem_config::memos_graph_config::GraphUri::Single(endpoint) = &config.uri else {
        return Err(failure(t("cli.memosTreeRuntime.singleEndpointRequired")));
    };
    let tenant = config
        .user_name
        .as_deref()
        .filter(|tenant| !tenant.is_empty())
        .ok_or_else(|| failure(t("cli.memosTreeRuntime.remoteTenantRequired")))?;
    // Constructing the transport validates the configured target without I/O.
    let _client = poem_api::memos_neo4j::Neo4jHttp::new(
        endpoint,
        &config.db_name,
        config.user.clone(),
        config.password.clone(),
        crate::runtime::model_api_network_guard(context),
        context.timeout,
    )
    .map_err(failure)?;
    use sha2::{Digest, Sha256};
    let binding = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([endpoint, config.db_name, tenant]))
                .map_err(|e| failure(e.to_string()))?
        )
    );
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let tasks = ["LongTermMemory", "UserMemory"]
        .iter()
        .map(|scope| {
            let content = json!({"operation":"optimize","scope":scope,"user_name":tenant,
            "graph_binding":binding,"reorganize":settings.graph_resolution,"page_size":10000})
            .to_string();
            let task: poem_memory::memos_scheduler::ScheduleMessageItem = serde_json::from_value(
                json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":session.as_str(),
                "label":"tree_optimize","content":content,"info":{"trigger_source":"Periodic"}}),
            )
            .map_err(|e| failure(e.to_string()))?;
            serde_json::to_value(task).map_err(|e| failure(e.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let interval = i64::try_from(settings.graph_optimization_interval)
        .map_err(|_| failure(t("cli.memosTreeRuntime.invalidRemoteInterval")))?;
    let path = crate::memory::persistent_memory_database_path(context);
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

#[cfg(test)]
mod source_consistency_tests {
    #[test]
    fn shared_graph_read_grants_are_rechecked_and_do_not_authorize_writes() {
        let dir = tempfile::tempdir().unwrap();
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
                .with_workspace_root(dir.path().to_path_buf());
        context.config.insert("userId".into(), "alice".into());
        let session = poem_protocol::SessionId::new("shared-graph-acl").unwrap();
        let owner_access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        let setup_path = path.clone();
        let setup_access = owner_access.clone();
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = setup_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_access).await?;
                store
                    .create_memos_user(
                        &setup_access,
                        "bob",
                        "Bob",
                        poem_db::memos_users::UserRole::User,
                    )
                    .await?;
                store
                    .create_memos_cube(&setup_access, "cube", "Shared graph", None)
                    .await?;
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        context.config.insert("userId".into(), "bob".into());
        assert!(
            crate::memory::validate_graph_scope_access(&context, "alice", "cube", false).is_err()
        );
        let grant_path = path.clone();
        let grant_access = owner_access.clone();
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(grant_path).await?;
                store.grant_memos_cube(&grant_access, "cube", "bob").await
            },
            context.timeout,
        )
        .unwrap();
        assert!(
            crate::memory::validate_graph_scope_access(&context, "alice", "cube", false).is_ok()
        );
        assert!(
            crate::memory::validate_graph_scope_access(&context, "alice", "cube", true).is_err()
        );
        assert!(
            crate::memory::validate_graph_scope_access(&context, "mallory", "cube", false).is_err()
        );
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store.revoke_memos_cube(&owner_access, "cube", "bob").await
            },
            context.timeout,
        )
        .unwrap();
        assert!(
            crate::memory::validate_graph_scope_access(&context, "alice", "cube", false).is_err()
        );
    }
    #[test]
    fn direct_tree_scope_rejects_foreign_current_user_before_connecting() {
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.config.insert("userId".into(), "mallory".into());
        context.runtime_config.project.legacy_extra.insert(
            "memoryCubeScope".into(),
            serde_json::json!({"user_id":"alice","mem_cube_id":"cube"}),
        );
        for write in [false, true] {
            context.allow_write = write;
            let operation = if write { "clear" } else { "get_all" };
            assert!(
                super::execute(
                    &context,
                    &serde_json::json!({"operation":operation}).to_string()
                )
                .unwrap_err()
                .to_string()
                .contains("current principal")
            );
        }
    }
    use super::*;
    #[test]
    #[ignore = "requires MEMOS_NEO4J_ACCEPTANCE_ENDPOINT pointing at dedicated real Neo4j"]
    fn real_neo4j_organizer_models_scoped_neighbors_and_replays_committed_plan() {
        let endpoint =
            std::env::var("MEMOS_NEO4J_ACCEPTANCE_ENDPOINT").expect("real endpoint required");
        let user = std::env::var("MEMOS_NEO4J_ACCEPTANCE_USER").unwrap_or_else(|_| "neo4j".into());
        let password =
            std::env::var("MEMOS_NEO4J_ACCEPTANCE_PASSWORD").expect("test password required");
        let database =
            std::env::var("MEMOS_NEO4J_ACCEPTANCE_DATABASE").unwrap_or_else(|_| "neo4j".into());
        let graph = poem_api::memos_neo4j::TenantGraph::new(
            poem_api::memos_neo4j::Neo4jHttp::new(
                &endpoint,
                &database,
                user,
                password,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                std::time::Duration::from_secs(30),
            )
            .unwrap(),
            format!("cli_real_{}", uuid::Uuid::new_v4()),
        )
        .unwrap();
        struct Cleanup<'a>(&'a poem_api::memos_neo4j::TenantGraph);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.clear();
            }
        }
        let _cleanup = Cleanup(&graph);
        let source = "11111111-1111-4111-8111-111111111111";
        let neighbor = "22222222-2222-4222-8222-222222222222";
        let foreign = "33333333-3333-4333-8333-333333333333";
        let metadata = json!({"user_id":"u","mem_cube_id":"a","memory_type":"LongTermMemory","status":"activated","tags":["report"],"embedding":[1.0,0.1]});
        graph
            .add_node(source, "source before model", metadata.as_object().unwrap())
            .unwrap();
        graph
            .add_node(
                neighbor,
                "authorized neighbor",
                metadata.as_object().unwrap(),
            )
            .unwrap();
        let mut foreign_metadata = metadata.clone();
        foreign_metadata["mem_cube_id"] = json!("b");
        graph
            .add_node(
                foreign,
                "FORBIDDEN FOREIGN CUBE",
                foreign_metadata.as_object().unwrap(),
            )
            .unwrap();
        let (model, server) = crate::memos_openai_runtime::tests::server(
            200,
            json!({"choices":[{"message":{"content":"RELATE"}}]}),
        );
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.timeout = std::time::Duration::from_secs(30);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.legacy_extra.insert(
            "memoryCubeScope".into(),
            json!({"user_id":"u","mem_cube_id":"a"}),
        );
        context.config.insert("userId".into(), "u".into());
        context.runtime_config.project.legacy_extra.insert("memoryStructureLlm".into(),json!({"backend":"openai","config":{"api_base":model,"api_key":"fixture","model_name_or_path":"relation","rate_limit":{"enabled":false}}}));
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"model":"unused-for-relate","dimensions":2,"baseUrl":"http://127.0.0.1:9/v1","apiKey":"unused"}));
        let result =
            organize_node(&context, &graph, source, 2, &[], Some("real-task"), None).unwrap();
        let request = server.join().unwrap();
        assert!(request.contains("source before model"));
        assert!(request.contains("authorized neighbor"));
        assert!(!request.contains("FORBIDDEN FOREIGN CUBE"));
        // RELATE creates one RELATED edge; the two chronological nodes also
        // produce the upstream FOLLOWING sequence link.
        assert_eq!(result["linked_edges"], 2);
        assert_eq!(result["written_nodes"], 0);
        assert!(
            !graph
                .get_edges_scoped(
                    source,
                    "RELATED",
                    "ANY",
                    json!({"user_id":"u","mem_cube_id":"a"})
                        .as_object()
                        .unwrap()
                )
                .unwrap()
                .is_empty()
        );
        // The model listener has closed. Replaying the receipt must not call it.
        assert_eq!(
            organize_node(&context, &graph, source, 2, &[], Some("real-task"), None).unwrap(),
            result
        );
    }
    #[test]
    fn explicit_tree_read_and_reorganization_entrypoints_keep_cube_scope() {
        for operation in ["candidates", "neighbors", "children", "reorganize"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = vec![];
                let request = loop {
                    let mut chunk = [0; 4096];
                    let count = socket.read(&mut chunk).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let len = headers
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + len {
                            break serde_json::from_slice::<Value>(&bytes[end + 4..end + 4 + len])
                                .unwrap();
                        }
                    }
                };
                let body = json!({"data":{"fields":[],"values":[]}}).to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                request
            });
            let mut context =
                CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
            context.allow_write = true;
            context.timeout = Duration::from_secs(5);
            context.runtime_config.project.sandbox = None;
            context.runtime_config.project.legacy_extra.insert("memoryGraph".into(),json!({"backend":"neo4j","config":{"uri":endpoint,"user":"u","password":"p","db_name":"neo4j","use_multi_db":false,"auto_create":false,"user_name":"shared","embedding_dimension":2}}));
            context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"provider":"openai","model":"tree-test","dimensions":2,"baseUrl":endpoint,"apiKey":"test"}));
            context.runtime_config.project.legacy_extra.insert(
                "memoryCubeScope".into(),
                json!({"user_id":"alice","mem_cube_id":"cube-a"}),
            );
            context.config.insert("userId".into(), "alice".into());
            let response = execute(
                &context,
                &json!({"operation":operation,"id":"id","tags":["topic"]}).to_string(),
            )
            .unwrap();
            assert!(!response.contains("_source_snapshot"));
            let request = server.join().unwrap();
            assert_eq!(request["accessMode"], "Read");
            let parameters = request["parameters"].to_string();
            assert!(parameters.contains("alice"), "{operation}");
            assert!(parameters.contains("cube-a"), "{operation}");
            let statement = request["statement"].as_str().unwrap();
            if operation == "children" {
                assert!(statement.contains("p[k]=$cube_scope[k] AND c[k]=$cube_scope[k]"));
            } else {
                assert!(
                    statement.contains("user_id") && statement.contains("mem_cube_id"),
                    "{operation}: {statement}"
                );
            }
        }
    }

    use std::{
        io::{Read, Write},
        time::Duration,
    };
    #[test]
    fn remote_organizer_preserves_pre_model_snapshots_and_rejects_source_changes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let source_id = "11111111-1111-4111-8111-111111111111";
        let neighbor_id = "22222222-2222-4222-8222-222222222222";
        let source = json!({"id":source_id,"memory":"source before model","user_name":"tenant","user_id":"u","mem_cube_id":"c","memory_type":"LongTermMemory","status":"activated","tags":["t"],"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"});
        let mut neighbor = source.clone();
        neighbor["id"] = json!(neighbor_id);
        neighbor["memory"] = json!("neighbor");
        let server = std::thread::spawn(move || {
            let mut model_seen = false;
            let mut requests = vec![];
            for index in 0..6 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = vec![];
                let (headers, request) = loop {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]).into_owned();
                        let size = headers
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + size {
                            break (
                                headers,
                                serde_json::from_slice::<Value>(&bytes[end + 4..end + 4 + size])
                                    .unwrap(),
                            );
                        }
                    }
                };
                let body=if headers.contains("/chat/completions ") {
                    assert_eq!(index,3);assert!(request.to_string().contains("source before model"));model_seen=true;
                    json!({"id":"relation","choices":[{"index":0,"message":{"role":"assistant","content":"RELATE"},"finish_reason":"stop"}]})
                }else if index==0 {json!({"data":{"fields":["node"],"values":[[source]]}})}
                else if index<3 {json!({"data":{"fields":["node"],"values":[[neighbor]]}})}
                else {
                    assert!(model_seen);
                    if index==4 {assert_eq!(request["accessMode"],"Write");assert_eq!(request["parameters"]["sources"][0]["memory"],"source before model");assert_eq!(request["parameters"]["edges"].as_array().unwrap().len(),1);}
                    // Changed/deleted source: the conditional Neo4j write returns
                    // no matched row; no committed-plan receipt exists either.
                    json!({"data":{"fields":[],"values":[]}})
                }.to_string();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                requests.push(request);
            }
            requests
        });
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.timeout = Duration::from_secs(5);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.legacy_extra.insert("memoryStructureLlm".into(),json!({"backend":"openai","config":{"model_name_or_path":"relation-model","api_key":"key","api_base":format!("{endpoint}/v1"),"rate_limit":{"enabled":false}}}));
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),json!({"model":"embedding","dimensions":2,"baseUrl":format!("{endpoint}/v1"),"apiKey":"key"}));
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryInternal".into(), json!(false));
        context.runtime_config.project.legacy_extra.insert("api".into(),json!({"provider":"openai","base_url":format!("{endpoint}/v1"),"api_key":"key","model":"embedding"}));
        let graph = poem_api::memos_neo4j::TenantGraph::new(
            poem_api::memos_neo4j::Neo4jHttp::new(
                &endpoint,
                "neo4j",
                "u".into(),
                "p".into(),
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll)
                    .with_loopback_for_tests(),
                Duration::from_secs(5),
            )
            .unwrap(),
            "tenant".into(),
        )
        .unwrap();
        let error = organize_node(&context, &graph, source_id, 2, &[], None, None).unwrap_err();
        assert!(
            error.to_string().contains("source changed or disappeared"),
            "{error}"
        );
        assert_eq!(server.join().unwrap().len(), 6);
    }
}
