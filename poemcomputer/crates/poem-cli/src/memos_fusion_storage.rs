//! Canonical NodeHandler fusion storage shared by GUI and CLI.
use crate::{CliContext, CliError};
use poem_i18n::t;
use poem_memory::memos_node_handler::ResolutionPlan;
#[derive(Debug)]
pub struct ResolutionRound {
    pub current_id: String,
    pub changed: bool,
}
/// One canonical detection/resolution round. A reorganizer advances current_id
/// after every successful write and reloads snapshots before the next round.
pub fn resolve_graph_node_once(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    id: &str,
) -> Result<Option<ResolutionRound>, CliError> {
    resolve_graph_node_once_with_log_context(context, session, id, None)
}
pub fn resolve_graph_node_once_with_log_context(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    id: &str,
    log_context: Option<&poem_db::sqlite_async::MutationLogContext>,
) -> Result<Option<ResolutionRound>, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if crate::memory::memory_mode(context)? != "memos" {
        return Err(CliError::Config {
            reason: t("cli.memosFusionStorage.graphRequiresMemos"),
        });
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    let path = crate::memory::persistent_memory_database_path(context);
    let id = id.to_string();
    let Some(inputs) = crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store.graph_resolution_inputs(&access, &cube, &id).await
        },
        context.timeout,
    )?
    else {
        return Ok(None);
    };
    let source_vector: Vec<f64> =
        serde_json::from_value(inputs.source.metadata["embedding"].clone()).map_err(|_| {
            CliError::Config {
                reason: t("cli.memosFusionStorage.sourceEmbeddingInvalid"),
            }
        })?;
    let mut has_neighbor = false;
    for candidate in &inputs.candidates {
        if candidate.id == inputs.source.id {
            continue;
        }
        let vector: Vec<f64> = serde_json::from_value(candidate.metadata["embedding"].clone())
            .map_err(|_| CliError::Config {
                reason: t("cli.memosFusionStorage.candidateEmbeddingInvalid"),
            })?;
        if poem_memory::memos_reranker::cosine(&source_vector, &vector)
            .map_err(|reason| CliError::Config { reason })?
            >= 0.8
        {
            has_neighbor = true;
            break;
        }
    }
    if !has_neighbor {
        return Ok(Some(ResolutionRound {
            current_id: inputs.source.id,
            changed: false,
        }));
    }
    let convert = |entry: &poem_db::MemoryEntry| {
        let mut item = poem_memory::memos::TextualMemoryItem::new(&entry.value);
        item.id = entry.id.clone();
        item.metadata = entry.metadata.clone();
        item.metadata["user_id"] = serde_json::json!(entry.owner_user_id);
        item.metadata["session_id"] = serde_json::json!(entry.thread_id.as_str());
        item
    };
    let source = convert(&inputs.source);
    let candidates = inputs.candidates.iter().map(convert).collect::<Vec<_>>();
    let provider = crate::memory::monitor_provider(context, session)?;
    let detected = poem_memory::memos_node_handler::detect(&source, &candidates, 5, &provider)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let Some((candidate_id, relation)) = detected.first() else {
        return Ok(Some(ResolutionRound {
            current_id: source.id,
            changed: false,
        }));
    };
    let candidate = inputs
        .candidates
        .iter()
        .find(|entry| entry.id == *candidate_id)
        .ok_or_else(|| CliError::Config {
            reason: t("cli.memosFusionStorage.detectedSnapshotMissing"),
        })?;
    let embed = |text: &str| -> Result<Vec<f64>, poem_memory::SideQueryError> {
        let request_error = |error: CliError| poem_memory::SideQueryError::RequestFailed {
            reason: error.to_string(),
        };
        let config = crate::memory::embedding_config(context)
            .map_err(request_error)?
            .ok_or_else(|| poem_memory::SideQueryError::RequestFailed {
                reason: t("cli.memosFusionStorage.embeddingModelNotConfigured"),
            })?;
        let (client, _) =
            crate::memory::embedding_client(context, &config).map_err(request_error)?;
        client
            .embed(&[text.into()])
            .map_err(|error| poem_memory::SideQueryError::RequestFailed {
                reason: error.to_string(),
            })?
            .into_iter()
            .next()
            .ok_or_else(|| poem_memory::SideQueryError::ParseFailed {
                reason: t("cli.memosFusionStorage.embeddingResponseEmpty"),
            })
    };
    let plan = poem_memory::memos_node_handler::resolve(
        &source,
        &convert(candidate),
        relation,
        &provider,
        &embed,
    )
    .map_err(|error| CliError::Config {
        reason: error.to_string(),
    })?;
    let current_id = match &plan {
        ResolutionPlan::Merge { merged, .. } => merged.id.clone(),
        ResolutionPlan::KeepNewer { keep_id, .. } => keep_id.clone(),
    };
    commit_fusion_plan_with_log_context(
        context,
        session,
        &plan,
        &[inputs.source, candidate.clone()],
        log_context,
    )?;
    Ok(Some(ResolutionRound {
        current_id,
        changed: true,
    }))
}
pub fn commit_fusion_plan(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    plan: &ResolutionPlan,
    snapshots: &[poem_db::MemoryEntry],
) -> Result<(), CliError> {
    commit_fusion_plan_with_log_context(context, session, plan, snapshots, None)
}
pub fn commit_fusion_plan_with_log_context(
    context: &CliContext,
    session: &poem_protocol::SessionId,
    plan: &ResolutionPlan,
    snapshots: &[poem_db::MemoryEntry],
    log_context: Option<&poem_db::sqlite_async::MutationLogContext>,
) -> Result<(), CliError> {
    let log_context = log_context.map(|value| poem_db::sqlite_async::MutationLogContext {
        task_id: value.task_id.clone(),
        trigger_source: value.trigger_source.clone(),
    });
    let invalid = |reason: String| CliError::Config { reason };
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if crate::memory::memory_mode(context)? != "memos" {
        return Err(invalid(t("cli.memosFusionStorage.fusionRequiresMemos")));
    }
    let access = crate::memory::memory_access_context(context, session);
    let cube = access.workspace_id.clone();
    if snapshots.len() != 2 {
        return Err(invalid(t(
            "cli.memosFusionStorage.resolutionNeedsTwoSnapshots",
        )));
    }
    for source in snapshots {
        if !source.is_authorized_for(&access)
            || source.metadata["mem_cube_id"].as_str() != Some(&cube)
        {
            return Err(CliError::PermissionDenied);
        }
    }
    if let ResolutionPlan::KeepNewer { keep_id, delete_id } = plan {
        if keep_id == delete_id {
            return Err(invalid(t("cli.memosFusionStorage.hardUpdateDuplicateIds")));
        }
        let keep = snapshots
            .iter()
            .find(|entry| entry.id == *keep_id)
            .ok_or_else(|| invalid(t("cli.memosFusionStorage.retainedSnapshotMissing")))?
            .clone();
        let delete = snapshots
            .iter()
            .find(|entry| entry.id == *delete_id)
            .ok_or_else(|| invalid(t("cli.memosFusionStorage.deletedSnapshotMissing")))?
            .clone();
        let path = crate::memory::persistent_memory_database_path(context);
        return crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                store
                    .keep_newer_memory_node(&access, &keep, &delete, &cube, log_context.as_ref())
                    .await
            },
            context.timeout,
        );
    }
    let ResolutionPlan::Merge { source_ids, merged } = plan else {
        unreachable!()
    };
    if snapshots
        .iter()
        .map(|source| &source.id)
        .ne(source_ids.iter())
    {
        return Err(invalid(t("cli.memosFusionStorage.snapshotsDifferFromPlan")));
    }
    for field in ["user_id", "mem_cube_id"] {
        let expected = if field == "user_id" {
            access.user_id.as_deref()
        } else {
            Some(cube.as_str())
        };
        if merged.metadata[field].as_str() != expected {
            return Err(CliError::PermissionDenied);
        }
    }
    let vector: Vec<f64> = serde_json::from_value(merged.metadata["embedding"].clone())
        .map_err(|_| invalid(t("cli.memosFusionStorage.embeddingMissing")))?;
    if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
        return Err(invalid(t("cli.memosFusionStorage.embeddingInvalid")));
    }
    let mut entry = poem_db::MemoryEntry::new(
        session.clone(),
        snapshots[0].scope,
        format!("fusion:{}", merged.id),
        merged.memory.clone(),
    )
    .with_ownership(
        cube.clone(),
        access.user_id.clone(),
        access.agent_id.clone(),
    )
    .with_source("mem_organize");
    entry.id = merged.id.clone();
    entry.metadata = merged.metadata.clone();
    entry.metadata["version"] = 1.into();
    entry.metadata["history"] = serde_json::json!([]);
    entry.metadata["session_id"] = serde_json::json!(session.as_str());
    if let Some(config) = crate::memory::embedding_config(context)? {
        let (_, version) = crate::memory::embedding_client(context, &config)?;
        let dimension = u32::try_from(vector.len())
            .map_err(|_| invalid(t("cli.memosFusionStorage.dimensionOverflow")))?;
        entry.metadata["embedding_model"] = serde_json::json!(config.model);
        entry.metadata["embedding_version"] = serde_json::json!(version);
        entry = entry.with_embedding(&config.model, version, dimension, false);
    }
    let path = crate::memory::persistent_memory_database_path(context);
    let snapshots = snapshots.to_vec();
    crate::memory::run_memory_async(
        async move {
            let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
            store
                .merge_memory_nodes(&access, &entry, &snapshots, &cube, log_context.as_ref())
                .await
        },
        context.timeout,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_graph_add_uses_http_models_embedding_and_real_fusion_storage() {
        use std::io::{Read, Write};
        use std::time::{Duration, Instant};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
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
                let mut buffer = [0; 4096];
                let end = loop {
                    let read = socket.read(&mut buffer).unwrap();
                    assert!(read > 0);
                    bytes.extend_from_slice(&buffer[..read]);
                    if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let size = header
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|size| size.trim().parse::<usize>().unwrap())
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
                    assert_eq!(body["model"], "round-embed");
                    (
                        "application/json",
                        serde_json::json!({"data":[{"index":0,"embedding":[1.,0.]}]}).to_string(),
                    )
                } else {
                    assert_eq!(path, "/v1/chat/completions");
                    assert_eq!(body["model"], "round-model");
                    models += 1;
                    let text = body["messages"].as_array().unwrap().last().unwrap()["content"]
                        .as_str()
                        .unwrap();
                    assert!(text.contains("tea"));
                    let content = match models {
                        1 | 2 | 4 => "redundant",
                        3 | 5 => "<answer>The user consistently prefers tea.</answer>",
                        _ => panic!("unexpected model request"),
                    };
                    // The memos OpenAI client sends a non-streaming request (no `stream`
                    // field) and parses `choices[0].message` from a JSON body.
                    let completion = serde_json::json!({"id":"round","model":"round-model","choices":[{"index":0,"message":{"role":"assistant","content":content},"finish_reason":"stop"}]});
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
        context.timeout = Duration::from_secs(10);
        context.runtime_config.project.sandbox = None;
        context.runtime_config.project.api.base_url = Some(format!("{endpoint}/v1"));
        context.runtime_config.project.api.api_key = Some("test-key".into());
        context.runtime_config.project.api.model = Some("round-model".into());
        context.runtime_config.project.api.provider = Some("openai".into());
        context.runtime_config.project.api.format = "openai".into();
        context.runtime_config.project.api.retry_count = Some(0);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        context.runtime_config.project.legacy_extra.insert("memoryEmbedding".into(),serde_json::json!({"model":"round-embed","dimensions":2,"baseUrl":format!("{endpoint}/v1"),"apiKey":"test-key"}));
        let session = poem_protocol::SessionId::new("round-http").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let mut sources = Vec::new();
        for key in ["first", "second", "third"] {
            sources.push(crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,key,"The user likes tea","test",None,serde_json::json!({"version":1,"memory_type":"LongTermMemory","mem_cube_id":cube,"sources":[],"updated_at":"2026-10-13T00:00:00Z"})).unwrap());
        }
        let task:poem_memory::memos_scheduler::ScheduleMessageItem=serde_json::from_value(serde_json::json!({"user_id":"root","mem_cube_id":cube,"session_id":session.as_str(),"label":"graph_add","task_id":"graph-business","info":{"trigger_source":"Document"},"content":serde_json::to_string(&vec![sources[0].id.clone()]).unwrap()})).unwrap();
        crate::memos_scheduler_runtime::DurableSchedulerQueue::new(
            context.clone(),
            session.clone(),
        )
        .enqueue(&task)
        .unwrap();
        let result = crate::memos_scheduler_runtime::dispatch_durable_record_tasks(
            &context, &session, 30, 10,
        );
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let counts = server.join().unwrap();
        let outcomes = result.unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].error.is_none(), "{:?}", outcomes[0].error);
        assert_eq!(counts, (5, 5));
        let row = &outcomes[0].result.as_ref().unwrap()[0];
        assert_eq!(row["committed_rounds"], 2);
        let current_id = row["resolved_ids"][0].as_str().unwrap();
        let records = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, current_id);
        assert_eq!(records[0].value, "The user consistently prefers tea.");
        assert_eq!(records[0].embedding_model.as_deref(), Some("round-embed"));
        let path = crate::memory::persistent_memory_database_path(&context);
        let access = crate::memory::memory_access_context(&context, &session);
        crate::memory::run_memory_async(
            async move {
                use poem_db::MemoryStore;
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let all = store.export_memories(&access).await?;
                for source in sources {
                    assert_eq!(
                        all.entries
                            .iter()
                            .find(|entry| entry.id == source.id)
                            .unwrap()
                            .metadata["status"],
                        "archived"
                    );
                }
                let events = store.memory_events(&access, "root", &cube, 0, 100).await?;
                assert_eq!(events.len(), 2);
                for (_, event) in &events {
                    assert_eq!(event["task_id"], "graph-business");
                    for change in event["memcube_log_content"].as_array().unwrap() {
                        assert_eq!(change["trigger_source"], "Document");
                    }
                }
                assert_eq!(events.last().unwrap().1["memory_len"], 3);
                assert_eq!(
                    store
                        .task_status(
                            &access,
                            "root",
                            &task.item_id,
                            chrono::Utc::now().timestamp()
                        )
                        .await?
                        .unwrap()["status"],
                    "completed"
                );
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
    }
    #[test]
    fn graph_round_reads_canonical_inputs_and_preserves_records_without_model_config() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("round").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let metadata = serde_json::json!({"version":1,"memory_type":"LongTermMemory","user_id":"root","mem_cube_id":cube,"embedding":[1.,0.]});
        let source = crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "source",
            "tea",
            "test",
            None,
            metadata.clone(),
        )
        .unwrap();
        let unchanged = resolve_graph_node_once(&context, &session, &source.id)
            .unwrap()
            .unwrap();
        assert!(!unchanged.changed);
        assert_eq!(unchanged.current_id, source.id);
        let mut orthogonal = metadata.clone();
        orthogonal["embedding"] = serde_json::json!([0., 1.]);
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "candidate",
            "tea preference",
            "test",
            None,
            orthogonal,
        )
        .unwrap();
        assert!(
            !resolve_graph_node_once(&context, &session, &source.id)
                .unwrap()
                .unwrap()
                .changed,
            "dissimilar neighbors require no model API"
        );
        crate::memory::save_persistent_memory_with_metadata(
            &context,
            &session,
            poem_db::MemoryScope::Project,
            "candidate",
            "tea preference",
            "test",
            None,
            metadata,
        )
        .unwrap();
        let error = resolve_graph_node_once(&context, &session, &source.id).unwrap_err();
        assert!(error.to_string().contains("not configured"), "{error}");
        assert_eq!(
            crate::memory::list_persistent_memories(&context, &session)
                .unwrap()
                .len(),
            2
        );
        context.allow_write = false;
        assert!(resolve_graph_node_once(&context, &session, &source.id).is_err());
    }
    #[test]
    fn native_resolution_plan_commits_to_canonical_storage() {
        struct Model;
        impl poem_memory::SideQueryProvider for Model {
            fn query(&self, _: &str, _: &str) -> Result<String, poem_memory::SideQueryError> {
                Ok("<answer>The user consistently prefers tea.</answer>".into())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("fusion-storage").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let mut sources = Vec::new();
        for key in ["tea-first", "tea-second"] {
            sources.push(crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,key,"The user likes tea","test",None,serde_json::json!({"version":1,"memory_type":"UserMemory","user_id":"root","session_id":session.as_str(),"mem_cube_id":cube,"sources":[],"updated_at":"2026-10-13T00:00:00Z"})).unwrap());
        }
        let convert = |source: &poem_db::MemoryEntry| {
            let mut item = poem_memory::memos::TextualMemoryItem::new(&source.value);
            item.id = source.id.clone();
            item.metadata = source.metadata.clone();
            item
        };
        let plan = poem_memory::memos_node_handler::resolve(
            &convert(&sources[0]),
            &convert(&sources[1]),
            "redundant",
            &Model,
            &|_| Ok(vec![1., 0.]),
        )
        .unwrap();
        commit_fusion_plan(&context, &session, &plan, &sources).unwrap();
        let live = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].value, "The user consistently prefers tea.");
        assert!(commit_fusion_plan(&context, &session, &plan, &sources).is_err());
    }
    #[test]
    fn native_negative_resolution_deletes_older_and_preserves_newer() {
        struct Model;
        impl poem_memory::SideQueryProvider for Model {
            fn query(&self, _: &str, _: &str) -> Result<String, poem_memory::SideQueryError> {
                Ok("<answer>No</answer>".into())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(dir.path().to_path_buf());
        context.allow_write = true;
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("memoryMode".into(), serde_json::json!("memos"));
        let session = poem_protocol::SessionId::new("hard-storage").unwrap();
        let cube = crate::memory::memory_workspace_id(dir.path());
        let mut sources = Vec::new();
        for (key, time) in [
            ("old", "2026-10-01T00:00:00Z"),
            ("new", "2026-10-02T00:00:00Z"),
        ] {
            sources.push(crate::memory::save_persistent_memory_with_metadata(&context,&session,poem_db::MemoryScope::Project,key,"tea","test",None,serde_json::json!({"version":1,"memory_type":"UserMemory","user_id":"root","session_id":session.as_str(),"mem_cube_id":cube,"updated_at":time})).unwrap());
        }
        let convert = |source: &poem_db::MemoryEntry| {
            let mut item = poem_memory::memos::TextualMemoryItem::new(&source.value);
            item.id = source.id.clone();
            item.metadata = source.metadata.clone();
            item
        };
        let plan = poem_memory::memos_node_handler::resolve(
            &convert(&sources[0]),
            &convert(&sources[1]),
            "contradictory",
            &Model,
            &|_| panic!("hard update must not embed"),
        )
        .unwrap();
        let log_context = poem_db::sqlite_async::MutationLogContext {
            task_id: Some("hard-business".into()),
            trigger_source: "Document".into(),
        };
        commit_fusion_plan_with_log_context(
            &context,
            &session,
            &plan,
            &sources,
            Some(&log_context),
        )
        .unwrap();
        let live = crate::memory::list_persistent_memories(&context, &session).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, sources[1].id);
        assert_eq!(live[0].metadata, sources[1].metadata);
        let access = crate::memory::memory_access_context(&context, &session);
        let path = crate::memory::persistent_memory_database_path(&context);
        crate::memory::run_memory_async(
            async move {
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(path).await?;
                let events = store.memory_events(&access, "root", &cube, 0, 100).await?;
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].1["task_id"], "hard-business");
                assert_eq!(
                    events[0].1["memcube_log_content"][0]["trigger_source"],
                    "Document"
                );
                Ok(())
            },
            context.timeout,
        )
        .unwrap();
        assert!(commit_fusion_plan(&context, &session, &plan, &sources).is_err());
    }
}
