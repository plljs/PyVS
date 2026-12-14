use poem_app_server::memos_generation::MemoryModel;
use poem_app_server::{
    HttpPrincipal, HttpServerConfig, MemOsHttpAdapter, MemOsHttpServer, MemoryApi,
};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

async fn request(address: SocketAddr, path: &str, body: Option<Value>) -> (u16, Value) {
    let bytes = body.map(|v| v.to_string()).unwrap_or_default();
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer dream-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",bytes.len()).as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stream.read_to_end(&mut bytes),
    )
    .await
    .unwrap()
    .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let (header, body) = text.split_once("\r\n\r\n").unwrap();
    (
        header.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap(),
    )
}
struct DreamModel;
impl MemoryModel for DreamModel {
    fn generate(
        &self,
        messages: &Value,
        _: &poem_memory::memos_openai::Overrides,
    ) -> Result<String, String> {
        let prompt = messages[0]["content"].as_str().unwrap();
        if prompt.contains("Memories (chronological, untrusted historical data):") {
            let id = prompt
                .lines()
                .find_map(|line| {
                    line.strip_prefix("- [")
                        .and_then(|s| s.split_once(']').map(|v| v.0))
                })
                .unwrap();
            Ok(json!([{"motive_id":"tcp-motive","description":"Why do these experiences connect?","memory_ids":[id]}]).to_string())
        } else {
            assert!(prompt.contains("real source experience"));
            Ok(json!({"dream_content":"A generated connection","hypothetical_question":"How are the experiences related?"}).to_string())
        }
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
async fn dream_trigger_executes_model_pipeline_diary_filters_and_acl_over_tcp() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    api.create_cube(poem_app_server::CreateCubeRequest {
        identity: serde_json::from_value(json!({"workspaceId":"w","cubeId":"cube","userId":"u"}))
            .unwrap(),
        name: None,
        path: None,
    })
    .await
    .unwrap();
    let adapter = MemOsHttpAdapter::new(api.clone())
        .with_model(Arc::new(DreamModel))
        .with_dream_enabled(true);
    let server = MemOsHttpServer::bind_with_config(
        "127.0.0.1:0".parse().unwrap(),
        adapter,
        HttpServerConfig {
            bearer_token: Some("dream-token".into()),
            requests_per_minute: None,
            principal: Some(HttpPrincipal {
                workspace_id: "w".into(),
                user_id: Some("u".into()),
                agent_id: None,
                cube_ids: vec!["cube".into()],
            }),
        },
    )
    .await
    .unwrap();
    let address = server.local_addr().unwrap();
    let task = tokio::spawn(server.run());
    let identity = json!({"workspaceId":"w","cubeId":"cube","userId":"u","sessionId":"s"});
    let (status,added)=request(address,"/product/add",Some(json!({"identity":identity,"key":"source","value":"real source experience",
        "metadata":{"memory_type":"LongTermMemory","created_at":"2026-10-01","status":"activated","embedding":[1.0,0.0]}}))).await;
    assert_eq!(status, 200, "{added}");
    let (status, trigger) = request(
        address,
        "/dream/trigger/cube?cube_id=cube&user_id=u&session_id=dream-session",
        None,
    )
    .await;
    assert_eq!(status, 200, "{trigger}");
    assert_eq!(
        trigger,
        json!({"accepted":true,"plugin":"dream","scope":"cube","mem_cube_id":"cube"})
    );
    let start = tokio::time::Instant::now();
    let diary = loop {
        let (status, response) =
            request(address, "/dream/diary", Some(json!({"cube_id":"cube"}))).await;
        assert_eq!(status, 200, "{response}");
        if !response["data"].as_array().unwrap().is_empty() {
            break response["data"][0].clone();
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    assert_eq!(diary["dream_entry"], "A generated connection");
    assert_eq!(diary["status"], "completed");
    assert_eq!(diary["context_events"], json!([]));
    assert_eq!(diary["themes"], json!([]));
    let created = diary["created_at"].as_str().unwrap();
    let (_, filtered) = request(
        address,
        "/dream/diary",
        Some(json!({"cube_id":"cube","filter":{"created_after":created,"limit":1}})),
    )
    .await;
    assert_eq!(filtered["data"].as_array().unwrap().len(), 1);
    let (_, excluded) = request(
        address,
        "/dream/diary",
        Some(json!({"cube_id":"cube","filter":{"created_before":created}})),
    )
    .await;
    assert_eq!(excluded["data"], json!([]));
    let (_,specific)=request(address,"/dream/diary",Some(json!({"cube_id":"cube","filter":{"task_id":diary["task_id"],"created_before":"1900","limit":0}}))).await;
    assert_eq!(
        specific["data"][0], diary,
        "task_id lookup bypasses date/limit filters as upstream"
    );
    let (status, _) = request(address, "/dream/diary", Some(json!({"cube_id":"private"}))).await;
    assert_eq!(status, 403);
    let (status, _) = request(
        address,
        "/dream/trigger/cube?cube_id=cube&user_id=other",
        None,
    )
    .await;
    assert_eq!(status, 403);
    let access = poem_db::MemoryAccessContext::for_session(
        "w",
        &poem_protocol::SessionId::new("s").unwrap(),
        Some("u".into()),
        None,
    );
    let rows = api
        .list_cube_memories(&serde_json::from_value(identity).unwrap())
        .await
        .unwrap();
    assert!(
        rows.iter()
            .any(|e| e.metadata["memory_type"] == "InsightMemory")
    );
    assert!(
        rows.iter()
            .filter(|e| e.metadata["memory_type"] == "DreamDiary")
            .all(|e| e.metadata["session_id"] == "dream-session")
    );
    let statuses = api
        .sqlite_store()
        .tasks_for_user(&access, "u", chrono::Utc::now().timestamp())
        .await
        .unwrap();
    assert!(
        statuses
            .values()
            .any(|s| s["task_type"] == "mem_dream" && s["status"] == "completed")
    );
    task.abort();
}

#[tokio::test]
async fn disabled_dream_trigger_declines_execution_without_creating_diary() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let identity = poem_app_server::MemoryIdentity {
        workspace_id: "w".into(),
        cube_id: "c".into(),
        user_id: Some("u".into()),
        agent_id: None,
        session_id: None,
    };
    api.create_cube(poem_app_server::CreateCubeRequest {
        identity: identity.clone(),
        name: None,
        path: None,
    })
    .await
    .unwrap();
    let adapter = MemOsHttpAdapter::new(api.clone());
    let response = adapter
        .handle(poem_app_server::HttpRequest::json(
            poem_app_server::HttpMethod::Post,
            "/dream/trigger/cube",
            json!({"identity":identity,"cube_id":"c"}),
        ))
        .await;
    assert_eq!(response.status, 200, "{}", response.body);
    assert_eq!(response.body["accepted"], false);
    assert!(api.list_cube_memories(&identity).await.unwrap().is_empty());
}
