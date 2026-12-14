//! Durable graph optimization execution shared by CLI and GUI.
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_memory::{memos_dispatcher::MessageHandler, memos_scheduler::ScheduleMessageItem};

fn persist_relation_edges(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    result: &poem_memory::memos_relation_detector::ReasoningResult,
) -> Result<usize, CliError> {
    let mut edges = Vec::new();
    for relation in &result.relations {
        let relation_type = match relation.relation_type.as_str() {
            "CAUSE" | "CONDITION" => "PARENT",
            "RELATE" | "CONFLICT" => "RELATED",
            _ => continue,
        };
        edges.push((
            relation.source_id.clone(),
            relation.target_id.clone(),
            relation_type.to_string(),
        ));
    }
    for link in &result.sequence_links {
        let Some(source) = link.get("from_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(target) = link.get("to_id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        edges.push((source.to_string(), target.to_string(), "FOLLOWING".into()));
    }
    if edges.is_empty() {
        return Ok(0);
    }
    let access = crate::memory::memory_access_context(context, session);
    let path = crate::memory::persistent_memory_database_path(context);
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.add_memory_edges(&access, &edges).await
        },
        context.timeout,
    )
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.memosStructure.relationPersistFailed",
            &[("error", &error.to_string())],
        ),
    })
}

fn relation_resolution_enabled(context: &CliContext) -> Result<bool, CliError> {
    let Some(value) = context
        .runtime_config
        .project
        .legacy_extra
        .get("memoryScheduler")
        .filter(|value| !value.is_null())
    else {
        return Ok(false);
    };
    Ok(
        poem_config::memory_scheduler::MemorySchedulerSettings::parse(value)
            .map_err(|reason| CliError::Config { reason })?
            .graph_resolution,
    )
}

pub fn enqueue_periodic_optimization(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    settings: &poem_config::memory_scheduler::MemorySchedulerSettings,
    now: i64,
) -> Result<bool, CliError> {
    if !context.allow_write
        || !settings.enabled
        || !settings.graph_optimization
        || crate::memory::memory_mode(context)? != "memos"
    {
        return Ok(false);
    }
    if settings.graph_optimization_target == "postgres" {
        return crate::memos_postgres_runtime::enqueue_periodic_optimization(
            context, session, settings, now,
        );
    }
    if settings.graph_optimization_target == "polardb" {
        return crate::memos_polardb_cube::enqueue_periodic_optimization(
            context, session, settings, now,
        );
    }
    if settings.graph_optimization_target == "neo4j" {
        return crate::memos_tree_runtime::enqueue_periodic_optimization(
            context, session, settings, now,
        );
    }
    let path = crate::memory::persistent_memory_database_path(context);
    if !path.exists() {
        return Ok(false);
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let interval = i64::try_from(settings.graph_optimization_interval).map_err(|_| {
        CliError::InvalidInput {
            reason: t("cli.memosStructure.invalidInterval"),
        }
    })?;
    let tasks=["LongTermMemory","UserMemory"].iter().map(|scope|{
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":access.user_id,"mem_cube_id":cube,"session_id":session.as_str(),"label":"graph_optimize","content":serde_json::to_string(scope).unwrap(),"info":{"trigger_source":"Periodic"}})).map_err(|error|CliError::Config{reason:error.to_string()})?;
        serde_json::to_value(task).map_err(|error|CliError::Config{reason:error.to_string()})
    }).collect::<Result<Vec<_>,_>>()?;
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            let long = store
                .structure_optimization_candidates(&access, &cube, "LongTermMemory")
                .await?;
            let user = store
                .structure_optimization_candidates(&access, &cube, "UserMemory")
                .await?;
            if long.len() < 20 && user.len() < 20 {
                return Ok(false);
            }
            store
                .enqueue_due_structure_optimization(&access, &cube, now, interval, &tasks)
                .await
        },
        context.timeout,
    )
}

pub fn optimize_structure(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    scope: &str,
    log_context: Option<&poem_db::sqlite_async::MutationLogContext>,
) -> Result<serde_json::Value, CliError> {
    let invalid = |reason: &str| CliError::Config {
        reason: reason.into(),
    };
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if crate::memory::memory_mode(context)? != "memos" {
        return Err(invalid(&t("cli.memosStructure.requiresMemosMode")));
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    let kind = scope.to_string();
    let snapshots = crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store
                .structure_optimization_candidates(&access, &cube, &kind)
                .await
        },
        context.timeout,
    )?;
    let candidates = snapshots.len();
    if candidates < 20 {
        return Ok(serde_json::json!({"candidates":candidates,"parents":0,"clusters":0}));
    }
    // Never cluster vector coordinates from incompatible embedding spaces.
    let mut spaces = std::collections::BTreeMap::new();
    for source in snapshots {
        let dimension = source.metadata["embedding"].as_array().map_or(0, Vec::len);
        let model = source.embedding_model.clone().or_else(|| {
            source.metadata["embedding_model"]
                .as_str()
                .map(str::to_string)
        });
        let version = source.embedding_version.clone().or_else(|| {
            source.metadata["embedding_version"]
                .as_str()
                .map(str::to_string)
        });
        spaces
            .entry((model, version, dimension))
            .or_insert_with(Vec::new)
            .push(source);
    }
    let started = std::time::Instant::now();
    let mut parents = 0;
    let mut clusters = 0;
    let mut relation_edges = 0;
    let relation_resolution = relation_resolution_enabled(context)?;
    for sources in spaces.into_values() {
        if sources.len() < 20 {
            continue;
        }
        let nodes: Vec<_> = sources
            .iter()
            .map(|entry| {
                let mut node = poem_memory::memos::TextualMemoryItem::new(&entry.value);
                node.id = entry.id.clone();
                node.metadata = entry.metadata.clone();
                node.metadata["user_id"] = serde_json::json!(entry.owner_user_id);
                if node
                    .metadata
                    .get("updated_at")
                    .is_none_or(serde_json::Value::is_null)
                {
                    node.metadata["updated_at"] = serde_json::json!(
                        chrono::DateTime::<chrono::Utc>::from_timestamp(entry.updated_at, 0)
                            .map(|value| value.to_rfc3339())
                            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339())
                    );
                }
                node
            })
            .collect();
        for group in poem_memory::memos_partition::partition_default(&nodes)
            .map_err(|reason| invalid(&reason))?
        {
            if started.elapsed() >= context.timeout {
                return Err(invalid(&t(
                    "cli.memosStructureRuntime.deadlineCommittedPersisted",
                )));
            }
            let provider = crate::memory::monitor_provider(context, session)?;
            let embed = |text: &str| -> Result<Vec<f64>, poem_memory::SideQueryError> {
                let error = |e: CliError| poem_memory::SideQueryError::RequestFailed {
                    reason: e.to_string(),
                };
                let config = crate::memory::embedding_config(context)
                    .map_err(error)?
                    .ok_or_else(|| poem_memory::SideQueryError::RequestFailed {
                        reason: t("cli.memosStructure.embeddingNotConfigured"),
                    })?;
                let (client, _) =
                    crate::memory::embedding_client(context, &config).map_err(error)?;
                client
                    .embed(&[text.into()])
                    .map_err(|e| poem_memory::SideQueryError::RequestFailed {
                        reason: e.to_string(),
                    })?
                    .into_iter()
                    .next()
                    .ok_or_else(|| poem_memory::SideQueryError::ParseFailed {
                        reason: t("cli.memosStructure.embeddingResponseEmpty"),
                    })
            };
            let plan =
                poem_memory::memos_structure::plan_cluster(&group, scope, 4, &provider, &embed)
                    .map_err(|e| invalid(&e.to_string()))?;
            if relation_resolution {
                if let Some(source) = group.first() {
                    let result = poem_memory::memos_relation_detector::process_node_with_provider(
                        source,
                        &group[1..],
                        &[],
                        poem_memory::memos_relation_detector::RelationProcessingOptions {
                            top_k: 8,
                            aggregate: false,
                            ..Default::default()
                        },
                        &provider,
                        &embed,
                    )
                    .map_err(|error| invalid(&error.to_string()))?;
                    relation_edges += persist_relation_edges(context, session, &result)?;
                }
            }
            let guards: Vec<_> = sources
                .iter()
                .filter(|source| group.iter().any(|node| node.id == source.id))
                .cloned()
                .collect();
            if started.elapsed() >= context.timeout {
                return Err(invalid(&t(
                    "cli.memosStructureRuntime.deadlineAfterModelNotCommitted",
                )));
            }
            crate::memos_structure_storage::commit_structure_plan(
                context,
                session,
                &plan,
                &guards,
                log_context,
            )?;
            parents += plan.parents.len();
            clusters += 1;
        }
    }
    Ok(
        serde_json::json!({"candidates":candidates,"parents":parents,"clusters":clusters,"relation_edges":relation_edges}),
    )
}

pub struct StructureOptimizeHandler {
    context: CliContext,
}
impl StructureOptimizeHandler {
    pub fn new(context: CliContext) -> Self {
        Self { context }
    }
}
impl MessageHandler for StructureOptimizeHandler {
    fn handle(&self, tasks: &[ScheduleMessageItem]) -> Result<serde_json::Value, String> {
        let mut inputs = Vec::new();
        for task in tasks {
            task.validate()?;
            if task.label != "graph_optimize" {
                return Err(t("cli.memosStructure.labelMismatch"));
            }
            let session = poem_protocol::SessionId::new(task.session_id.clone())
                .map_err(|e| e.to_string())?;
            let access = crate::memory::memory_access_context(&self.context, &session);
            if access.user_id.as_deref() != Some(task.user_id.as_str())
                || access.workspace_id != task.mem_cube_id
            {
                return Err(t("cli.memosStructure.ownershipMismatch"));
            }
            let scope: String = serde_json::from_str(&task.content)
                .map_err(|_| t("cli.memosStructure.contentNotScope"))?;
            if !matches!(scope.as_str(), "LongTermMemory" | "UserMemory") {
                return Err(t("cli.memosStructure.invalidScope"));
            }
            let trigger = match task
                .info
                .as_ref()
                .and_then(|info| info.get("trigger_source"))
            {
                None => "Messages",
                Some(serde_json::Value::String(value)) => value.as_str(),
                _ => return Err(t("cli.memosStructure.triggerSourceNotText")),
            };
            inputs.push((
                session,
                scope,
                poem_db::sqlite_async::MutationLogContext {
                    task_id: task.task_id.clone(),
                    trigger_source: trigger.into(),
                },
            ));
        }
        let mut results = Vec::new();
        let mut failures = Vec::new();
        for (task, (session, scope, log)) in tasks.iter().zip(inputs) {
            match optimize_structure(&self.context, &session, &scope, Some(&log)) {
                Ok(result) => {
                    results.push(serde_json::json!({"item_id":task.item_id,"result":result}))
                }
                Err(error) => failures.push(format!("{}: {error}", task.item_id)),
            }
        }
        if !failures.is_empty() {
            return Err(failures.join("; "));
        }
        Ok(serde_json::json!(results))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn periodic_optimizer_http_creates_two_level_tree_and_replay_is_noop() {
        use std::io::{Read, Write};
        use std::time::{Duration, Instant};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(40);
            let mut models = 0;
            let mut embeddings = 0;
            while !stopped.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < deadline {
                let (mut socket, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 8192];
                let end = loop {
                    let read = socket.read(&mut buffer).unwrap();
                    assert!(read > 0);
                    bytes.extend_from_slice(&buffer[..read]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let size = header
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + size {
                            break end;
                        }
                    }
                };
                let header = String::from_utf8_lossy(&bytes[..end]);
                let path = header
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap();
                let body: serde_json::Value = serde_json::from_slice(&bytes[end + 4..]).unwrap();
                let (content_type, response) = if path == "/v1/embeddings" {
                    embeddings += 1;
                    assert_eq!(body["model"], "optimizer-embed");
                    (
                        "application/json",
                        serde_json::json!({"data":[{"index":0,"embedding":[1.,0.]}]}).to_string(),
                    )
                } else {
                    assert_eq!(path, "/v1/chat/completions");
                    assert_eq!(body["model"], "optimizer-model");
                    assert_eq!(body["max_tokens"], 1234);
                    assert_eq!(body["temperature"], 0.25);
                    assert_eq!(body["top_p"], 0.8);
                    models += 1;
                    let text = body["messages"].as_array().unwrap().last().unwrap()["content"]
                        .as_str()
                        .unwrap();
                    let content = if models == 1 {
                        let ids: Vec<_> = text
                            .lines()
                            .filter_map(|line| {
                                line.strip_prefix("- ID: ")
                                    .and_then(|line| line.split(" | Key: ").next())
                            })
                            .collect();
                        assert_eq!(ids.len(), 40);
                        serde_json::json!({"clusters":ids.chunks(10).map(|ids|serde_json::json!({"ids":ids})).collect::<Vec<_>>()}).to_string()
                    } else {
                        assert!((2..=6).contains(&models));
                        assert!(text.contains("source-memory"));
                        serde_json::json!({"key":"topic","value":format!("summary json {models}"),"tags":["topic"],"summary":"source-memory organization"}).to_string()
                    };
                    // Non-streaming request: the client parses `choices[0].message` as JSON.
                    let completion = serde_json::json!({"id":"optimizer","choices":[{"index":0,"message":{"role":"assistant","content":content},"finish_reason":"stop"}]});
                    ("application/json", completion.to_string())
                };
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
            }
            (models, embeddings)
        });
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context.timeout = Duration::from_secs(20);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
        context.runtime_config.project.api.api_key = Some("test-key".into());
        context.runtime_config.project.api.model = Some("optimizer-model".into());
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.retry_count = Some(0);
        context.runtime_config.project.api.max_tokens = Some(1234);
        context.runtime_config.project.api.temperature = Some(0.25);
        context.runtime_config.project.api.top_p = Some(0.8);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),serde_json::json!({"model":"optimizer-embed","dimensions":2,"baseUrl":format!("{endpoint}/v1"),"apiKey":"test-key"}));
        let session = poem_protocol::SessionId::new("optimizer-http").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let mut sources = Vec::new();
        for i in 0..40 {
            sources.push(crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,&format!("source-{i}"),&format!("source-memory {i}"),"test",None,serde_json::json!({"version":1,"status":"activated","memory_type":"LongTermMemory","mem_cube_id":cube})).unwrap());
        }
        let mut settings = poem_config::memory_scheduler::MemorySchedulerSettings::default();
        assert!(!enqueue_periodic_optimization(&context, &session, &settings, 100).unwrap());
        settings.enabled = true;
        settings.graph_optimization = false;
        assert!(!enqueue_periodic_optimization(&context, &session, &settings, 100).unwrap());
        settings.graph_optimization = true;
        let mut read_only = context.clone();
        read_only.allow_write = false;
        assert!(!enqueue_periodic_optimization(&read_only, &session, &settings, 100).unwrap());
        assert!(enqueue_periodic_optimization(&context, &session, &settings, 100).unwrap());
        assert!(!enqueue_periodic_optimization(&context, &session, &settings, 100).unwrap());
        let result = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        );
        if result
            .as_ref()
            .is_ok_and(|outcomes| outcomes.iter().all(|outcome| outcome.error.is_none()))
        {
            let repeat = optimize_structure(&context, &session, "LongTermMemory", None).unwrap();
            assert_eq!(repeat["candidates"], 0);
            assert_eq!(repeat["parents"], 0);
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let counts = server.join().unwrap();
        let outcomes = result.unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        assert_eq!(
            outcomes[0].result.as_ref().unwrap()[0]["result"]["parents"],
            5
        );
        assert_eq!(
            outcomes[0].result.as_ref().unwrap()[1]["result"]["parents"],
            0
        );
        assert_eq!(counts, (6, 45));
        let periodic_ids = outcomes[0].task_ids.clone();
        assert_eq!(periodic_ids.len(), 2);
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 45);
        for source in &sources {
            let actual = records.iter().find(|r| r.id == source.id).unwrap();
            assert_eq!(actual.metadata, source.metadata);
        }
        let parents: Vec<_> = records
            .iter()
            .filter(|r| r.source == "mem_organize")
            .cloned()
            .collect();
        assert_eq!(parents.len(), 5);
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let mut edge_count = 0;
                for parent in parents {
                    assert_eq!(parent.embedding_model.as_deref(), Some("optimizer-embed"));
                    edge_count += store
                        .memory_neighbors(
                            &access,
                            &parent.id,
                            "PARENT",
                            poem_db::memory_graph::Direction::Outgoing,
                        )
                        .await?
                        .len();
                }
                assert_eq!(edge_count, 44);
                let events = store.memory_events(&access, "root", &cube, 0, 100).await?;
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].1["memory_len"], 5);
                assert!(events[0].1["task_id"].is_null());
                for change in events[0].1["memcube_log_content"].as_array().unwrap() {
                    assert_eq!(change["trigger_source"], "Periodic");
                }
                for id in periodic_ids {
                    assert_eq!(
                        store
                            .task_status(&access, "root", &id, chrono::Utc::now().timestamp())
                            .await?
                            .unwrap()["status"],
                        "completed"
                    );
                }
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn small_candidate_set_needs_no_model_and_batch_validation_precedes_writes() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("optimizer-test").unwrap();
        crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,"candidate","text","test",None,serde_json::json!({"version":1,"status":"activated","memory_type":"LongTermMemory","embedding":[1.,0.],"mem_cube_id":crate::memory::memory_workspace_id(dir.path())})).unwrap();
        let result = optimize_structure(&context, &session, "LongTermMemory", None).unwrap();
        assert_eq!(result["candidates"], 1);
        assert_eq!(result["parents"], 0);
        let task:ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":crate::memory::memory_workspace_id(dir.path()),"session_id":session.as_str(),"label":"graph_optimize","content":"\"LongTermMemory\""})).unwrap();
        let mut malformed = task.clone();
        malformed.content = "\"WorkingMemory\"".into();
        assert!(
            StructureOptimizeHandler::new(context.clone())
                .handle(&[task, malformed])
                .unwrap_err()
                .contains("scope")
        );
        context.allow_write = false;
        assert!(optimize_structure(&context, &session, "LongTermMemory", None).is_err());
    }
}
