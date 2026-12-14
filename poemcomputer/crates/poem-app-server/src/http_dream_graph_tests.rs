//! Combined HTTP Dream planner, real TCP Query API and SQLite coordinator test.
use super::*;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

struct GraphModel {
    calls: AtomicUsize,
    prompts: std::sync::Mutex<Vec<Value>>,
}
impl MemoryModel for GraphModel {
    fn generate(
        &self,
        messages: &Value,
        _: &poem_memory::memos_openai::Overrides,
    ) -> Result<String, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if messages[0]["content"]
            .as_str()
            .is_some_and(|s| s.starts_with("You are grouping memories into Contexts"))
        {
            return Ok(json!({"contexts":[]}).to_string());
        }
        let mut prompts = self.prompts.lock().unwrap();
        prompts.push(messages.clone());
        Ok(if prompts.len() == 1 {
            json!([{"motive_id":"graph-motive","description":"Connect remote facts.","memory_ids":["remote-source"]}])
        } else {
            json!({"dream_content":"Insight derived from graph source","hypothetical_question":"What connects these facts?"})
        }.to_string())
    }
    fn generate_stream(
        &self,
        _: &Value,
        _: &poem_memory::memos_openai::Overrides,
        _: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        unreachable!()
    }
}

#[tokio::test]
async fn configured_graph_dream_stages_recovers_commits_and_acks_without_sqlite_pollution() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut requests = Vec::new();
        let mut reserved = String::new();
        for index in 0..6 {
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "missing graph request {index}"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("graph fixture accept: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let request: Value = loop {
                let mut buffer = [0; 4096];
                let count = socket.read(&mut buffer).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&buffer[..count]);
                if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|value| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        assert!(headers.starts_with("POST /db/neo4j/query/v2 "));
                        break serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                    }
                }
            };
            let statement = request["statement"].as_str().unwrap();
            let response = match index {
                0 => {
                    assert!(statement.contains("RETURN properties(n) AS node"));
                    assert_eq!(request["parameters"]["cube_scope"], json!({"user_id":"u","mem_cube_id":"c"}));
                    json!({"data":{"fields":["node"],"values":[[{
                        "id":"remote-source","user_name":"tenant","user_id":"u","mem_cube_id":"c",
                        "memory":"Graph-only source fact","memory_type":"LongTermMemory","status":"activated",
                        "created_at":"2026-10-01T00:00:00","updated_at":"2026-10-01T00:00:00"
                    }]]}})
                }
                1 | 2 => {
                    assert!(statement.starts_with("CREATE CONSTRAINT"));
                    json!({"data":{"fields":[],"values":[]}})
                }
                3 => {
                    assert!(statement.contains("ON CREATE SET r.plan=$plan"));
                    reserved = request["parameters"]["plan"].as_str().unwrap().to_owned();
                    let plan: Value = serde_json::from_str(&reserved).unwrap();
                    assert_eq!(plan["sources"][0]["id"], "remote-source");
                    assert!(plan["nodes"].as_array().unwrap().iter().any(|node| node["memory"] == "Insight derived from graph source"));
                    json!({"data":{"fields":["plan"],"values":[[reserved]]}})
                }
                4 => {
                    // A rejected remote commit leaves the durable local plan
                    // recoverable; transport succeeds so HTTP retries are irrelevant.
                    assert_eq!(request["parameters"]["plan"], reserved);
                    json!({"data":{"fields":["receipt"],"values":[]}})
                }
                5 => {
                    assert!(statement.contains("r.state='committed'"));
                    assert_eq!(request["parameters"]["plan"], reserved);
                    json!({"data":{"fields":["receipt"],"values":[[request["parameters"]["receipt"]]]}})
                }
                _ => unreachable!(),
            }.to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).unwrap();
            requests.push(request);
        }
        requests
    });
    let directory = tempfile::tempdir().unwrap();
    let mut context =
        poem_cli::CliContext::snapshot().with_workspace_root(directory.path().to_path_buf());
    context.allow_write = true;
    context.timeout = Duration::from_secs(5);
    context.runtime_config.project.sandbox = Some(json!({"enabled":false}));
    context.runtime_config.project.legacy_extra.insert("memoryCubes".into(), json!({"c":{
        "user_id":"u","cube_id":"c","text_mem":{"backend":"tree_text","config":{
            "dispatcher_llm":{"backend":"ollama","config":{"model_name_or_path":"fixture","api_base":"http://localhost:11434"}},
            "extractor_llm":{"backend":"ollama","config":{"model_name_or_path":"fixture","api_base":"http://localhost:11434"}},
            "embedder":{"backend":"ollama","config":{"model_name_or_path":"fixture","api_base":"http://localhost:11434"}},
            "graph_db":{"backend":"neo4j","config":{"uri":endpoint,"user":"fixture","password":"fixture","db_name":"neo4j","auto_create":false,"use_multi_db":false,"user_name":"tenant"}}
        }}
    }}));
    let api = MemoryApi::open(directory.path().join("dream.sqlite"))
        .await
        .unwrap();
    let identity = MemoryIdentity {
        workspace_id: poem_cli::memory::memory_workspace_id(directory.path()),
        cube_id: "c".into(),
        user_id: Some("u".into()),
        agent_id: None,
        session_id: Some("graph-session".into()),
    };
    api.create_cube(crate::CreateCubeRequest {
        identity: identity.clone(),
        name: None,
        path: None,
    })
    .await
    .unwrap();
    let store = api.sqlite_store();
    store
        .record_dream_signal(&identity.access(), "u", "c", "remote-source")
        .await
        .unwrap();
    let through = store
        .dream_signal_snapshot(&identity.access(), "u", "c")
        .await
        .unwrap()[0]
        .0;
    store
        .claim_dream_run(&identity.access(), "u", "c", "graph-task")
        .await
        .unwrap()
        .unwrap();
    let model = Arc::new(GraphModel {
        calls: AtomicUsize::new(0),
        prompts: Default::default(),
    });
    let error = run_pipeline_with_context(
        &api,
        &identity,
        &["remote-source".into()],
        Some(model.clone()),
        Some(&context),
        &[],
        Some(("graph-task", through)),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("Dream commit rejected"));
    let plan = store
        .remote_dream_plan(&identity.access(), "c", "graph-task")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plan["through_sequence"], through);
    assert_eq!(plan["remote_dream"]["task_id"], "graph-task");
    assert!(api.list_cube_memories(&identity).await.unwrap().is_empty());
    assert!(
        !store
            .dream_signal_snapshot(&identity.access(), "u", "c")
            .await
            .unwrap()
            .is_empty()
    );
    let calls = model.calls.load(Ordering::SeqCst);
    assert!(calls >= 2);
    assert!(
        model.prompts.lock().unwrap()[0][0]["content"]
            .as_str()
            .unwrap()
            .contains("Graph-only source fact")
    );
    let graph = bind_graph(Some(&context), &identity)
        .await
        .unwrap()
        .unwrap();
    settle_remote_plan(&api, &identity, graph, "graph-task", &plan)
        .await
        .unwrap();
    assert_eq!(
        model.calls.load(Ordering::SeqCst),
        calls,
        "recovery must reuse the persisted plan"
    );
    assert!(
        store
            .dream_signal_snapshot(&identity.access(), "u", "c")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .current_dream_run(&identity.access(), "u", "c")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .task_status(
                &identity.access(),
                "u",
                "graph-task",
                chrono::Utc::now().timestamp()
            )
            .await
            .unwrap()
            .unwrap()["status"],
        "completed"
    );
    assert!(api.list_cube_memories(&identity).await.unwrap().is_empty());
    assert_eq!(server.join().unwrap().len(), 6);
    // The fixture proves combined HTTP/coordinator wiring, not Cypher execution.
}
