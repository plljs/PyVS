use poem_app_server::{memory_agent_api::GenerationOptions, memos_generation::MemoryModel, *};
use poem_memory::memos_openai::Overrides;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Default)]
struct Model {
    requests: Mutex<Vec<Value>>,
    fail_stream: bool,
}

struct Extractor(bool);
impl poem_app_server::memos_generation::MemoryExtractor for Extractor {
    fn extract(
        &self,
        identity: &MemoryIdentity,
        messages: &Value,
    ) -> Result<Vec<poem_db::MemoryEntry>, String> {
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1]["role"], "assistant");
        if self.0 {
            return Err("fine-reading failed".into());
        }
        let mut entry = poem_db::MemoryEntry::new(
            poem_protocol::SessionId::new(identity.session_id.clone().unwrap()).unwrap(),
            poem_db::MemoryScope::Project,
            "extracted".into(),
            "orchid fact".into(),
        )
        .with_ownership(
            identity.workspace_id.clone(),
            identity.user_id.clone(),
            identity.agent_id.clone(),
        )
        .with_source("chat_fine");
        entry.metadata["mem_cube_id"] = identity.cube_id.clone().into();
        Ok(vec![entry])
    }
}

#[tokio::test]
async fn extraction_and_exchange_commit_together_and_fail_without_partial_records() {
    for fail in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        let adapter = MemOsAgentAdapter::new(api.sqlite_store())
            .with_model(Arc::new(Model::default()))
            .with_extractor(Arc::new(Extractor(fail)));
        let result = adapter.chat(chat()).await;
        let entries = api.list_cube_memories(&identity()).await.unwrap();
        if fail {
            assert!(result.is_err());
            assert!(entries.is_empty());
        } else {
            assert_eq!(result.unwrap().text, "orchid answer");
            assert_eq!(entries.len(), 3);
            assert!(entries.iter().any(|e| e.source == "chat_fine"));
        }
    }
}
impl MemoryModel for Model {
    fn generate(&self, messages: &Value, _: &Overrides) -> Result<String, String> {
        self.requests.lock().unwrap().push(messages.clone());
        let system = messages[0]["content"].as_str().unwrap_or("");
        if system.starts_with("Rewrite") {
            return Ok("orchid".into());
        }
        if system.starts_with("Assess") {
            return Ok(r#"{"status":"sufficient"}"#.into());
        }
        Ok("orchid answer".into())
    }
    fn generate_stream(
        &self,
        messages: &Value,
        _: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        self.requests.lock().unwrap().push(messages.clone());
        if !emit("orchid ") {
            return Err("cancelled".into());
        }
        if self.fail_stream {
            return Err("provider failed".into());
        }
        if !emit("answer") {
            return Err("cancelled".into());
        }
        Ok(())
    }
}
fn identity() -> MemoryIdentity {
    serde_json::from_value(json!({"workspaceId":"w","cubeId":"c","userId":"u","sessionId":"s"}))
        .unwrap()
}
fn chat() -> ChatRequest {
    ChatRequest {
        identity: Some(identity()),
        messages: Vec::new(),
        backend: "memos".into(),
        generation: GenerationOptions {
            query: Some("orchid".into()),
            ..Default::default()
        },
    }
}

#[tokio::test]
async fn generated_chat_and_agent_use_context_and_persist_only_the_new_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    api.add(AddMemoryRequest {
        identity: identity(),
        key: "fact".into(),
        value: "orchid flowers".into(),
        scope: Default::default(),
        metadata: None,
    })
    .await
    .unwrap();
    let model = Arc::new(Model::default());
    let adapter = MemOsAgentAdapter::new(api.sqlite_store()).with_model(model.clone());
    let mut request = chat();
    request.generation.history = vec![json!({"role":"user","content":"old history"})];
    let response = adapter.chat(request).await.unwrap();
    assert_eq!(response.text, "orchid answer");
    assert!(
        model.requests.lock().unwrap()[0][0]["content"]
            .as_str()
            .unwrap()
            .contains("orchid flowers")
    );
    let entries = api.list_cube_memories(&identity()).await.unwrap();
    assert_eq!(entries.len(), 3);
    assert!(!entries.iter().any(|e| e.value == "old history"));
    let response = adapter
        .agent(AgentRequest {
            identity: Some(identity()),
            query: "what flowers?".into(),
            thread_id: None,
            limit: 5,
            config: None,
            history: vec!["orchid".into()],
        })
        .await
        .unwrap();
    assert_eq!(response.answer.as_deref(), Some("orchid answer"));
    assert!(response.trace.iter().any(|s| s.kind == "reason"));
}

#[tokio::test]
async fn invalid_generation_is_rejected_before_model_or_database_writes() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let model = Arc::new(Model::default());
    let adapter = MemOsAgentAdapter::new(api.sqlite_store()).with_model(model.clone());
    let mut request = chat();
    request.generation.query = Some("long input ".repeat(1000));
    request.generation.max_context_tokens = 64;
    assert!(adapter.chat(request).await.is_err());
    assert!(model.requests.lock().unwrap().is_empty());
    assert!(
        api.list_cube_memories(&identity())
            .await
            .unwrap()
            .is_empty()
    );
}

async fn stream_case(fail: bool) {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let adapter = MemOsHttpAdapter::new(api.clone()).with_model(Arc::new(Model {
        fail_stream: fail,
        ..Default::default()
    }));
    let server = MemOsHttpServer::bind("127.0.0.1:0".parse().unwrap(), adapter)
        .await
        .unwrap();
    let address = server.local_addr().unwrap();
    let task = tokio::spawn(server.run());
    let body = json!({"identity":identity(),"query":"orchid"}).to_string();
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("POST /product/chat/stream HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stream.read_to_end(&mut bytes),
    )
    .await
    .unwrap()
    .unwrap();
    task.abort();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("Content-Type: text/event-stream"), "{text}");
    assert!(text.contains("\"type\":\"text\""));
    if fail {
        assert!(text.contains("provider failed"));
        assert!(!text.contains("\"type\":\"done\""));
        assert!(
            api.list_cube_memories(&identity())
                .await
                .unwrap()
                .is_empty()
        );
    } else {
        assert!(text.contains("\"type\":\"done\""));
        assert_eq!(api.list_cube_memories(&identity()).await.unwrap().len(), 2);
    }
}
#[tokio::test]
async fn sse_streams_deltas_and_commits_completed_exchange() {
    stream_case(false).await;
}
#[tokio::test]
async fn failed_sse_does_not_commit_partial_answer() {
    stream_case(true).await;
}

#[tokio::test]
async fn upstream_fields_and_paths_have_explicit_validation_and_model_errors() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let adapter = MemOsHttpAdapter::new(api);
    let search = adapter
        .handle(HttpRequest::json(
            HttpMethod::Post,
            "/product/search",
            json!({"user_id":"u","query":"orchid","top_k":1}),
        ))
        .await;
    assert_eq!(search.status, 200);
    assert!(search.body["memories"].as_array().unwrap().is_empty());
    let chat = adapter
        .handle(HttpRequest::json(
            HttpMethod::Post,
            "/product/chat/complete",
            json!({"user_id":"u","query":"orchid"}),
        ))
        .await;
    assert_eq!(chat.status, 503);
    let bad = adapter
        .handle(HttpRequest::json(
            HttpMethod::Post,
            "/product/search",
            json!({"user_id":"u","top_k":-1}),
        ))
        .await;
    assert_eq!(bad.status, 422);
    assert_eq!(bad.body["code"], 422);
    assert!(bad.body["detail"].is_array());
}

#[tokio::test]
async fn shared_openai_runtime_executes_real_http_generation_and_streaming() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let mut requests = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while requests.len() < 2 {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "provider fixture timed out"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            // Windows may inherit the listener's nonblocking socket mode.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let (end, length) = loop {
                let mut chunk = [0; 4096];
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|s| s.trim().parse::<usize>().ok())
                        })
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break (end + 4, length);
                    }
                }
            };
            let request: Value = serde_json::from_slice(&bytes[end..end + length]).unwrap();
            let streaming = request["stream"] == true;
            requests.push(request);
            let (content_type, body) = if streaming {
                ("text/event-stream", "data: {\"choices\":[{\"delta\":{\"content\":\"real \"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"answer\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned())
            } else {
                ("application/json", json!({"choices":[{"message":{"role":"assistant","content":"real answer"},"finish_reason":"stop"}]}).to_string())
            };
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).unwrap();
        }
        requests
    });
    let model = tokio::task::spawn_blocking(move || {
        let config = poem_config::memos_llm::LlmConfigFactory::parse(&json!({"backend":"openai","config":{
            "api_base":base,"api_key":"fixture-key","model_name_or_path":"fixture-model","rate_limit":{"enabled":false}}}),&Default::default()).unwrap();
        Arc::new(poem_app_server::memos_generation::RuntimeMemoryModel(Arc::new(
            poem_cli::memos_llm_factory::ModelLlm::new(config,
                poem_sandbox::NetworkGuard::new(poem_sandbox::NetworkPermission::AllowAll).with_loopback_for_tests(),
                std::time::Duration::from_secs(5)).unwrap())))
    }).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let adapter = MemOsAgentAdapter::new(api.sqlite_store()).with_model(model.clone());
    assert_eq!(adapter.chat(chat()).await.unwrap().text, "real answer");
    let mut request = chat();
    request.generation.add_message_on_answer = false;
    let prepared = adapter.prepare_chat(&request).await.unwrap();
    let output = tokio::task::spawn_blocking(move || {
        let mut text = String::new();
        prepared
            .model
            .generate_stream(&prepared.messages, &prepared.options, &mut |delta| {
                text.push_str(delta);
                true
            })
            .unwrap();
        text
    })
    .await
    .unwrap();
    assert_eq!(output, "real answer");
    let requests = thread.join().unwrap();
    assert_eq!(requests[0]["model"], "fixture-model");
    assert_eq!(
        requests[0]["messages"].as_array().unwrap().last().unwrap()["content"],
        "orchid"
    );
    assert!(requests[1]["stream"].as_bool().unwrap());
}

#[tokio::test]
async fn extraction_budget_exhaustion_preserves_the_original_exchange() {
    struct ExhaustedExtractor;
    impl poem_app_server::memos_generation::MemoryExtractor for ExhaustedExtractor {
        fn extract(
            &self,
            _: &MemoryIdentity,
            _: &Value,
        ) -> Result<Vec<poem_db::MemoryEntry>, String> {
            for _ in 0..9 {
                poem_memory::memos_operation_budget::reserve_current(1)?;
            }
            unreachable!("ninth call must be rejected")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("exhausted-add.sqlite"))
        .await
        .unwrap();
    let adapter = MemOsAgentAdapter::new(api.sqlite_store())
        .with_model(Arc::new(Model::default()))
        .with_extractor(Arc::new(ExhaustedExtractor));
    assert_eq!(adapter.chat(chat()).await.unwrap().text, "orchid answer");
    let entries = api.list_cube_memories(&identity()).await.unwrap();
    assert_eq!(entries.len(), 2);
    assert!(!entries.iter().any(|entry| entry.source == "chat_fine"));
    let value: f64 = sqlx::query_scalar(
        "SELECT value FROM metrics WHERE metric_type='memos.add.budget_exceeded'",
    )
    .fetch_one(api.sqlite_store().pool())
    .await
    .unwrap();
    assert_eq!(value, 1.0);
}
