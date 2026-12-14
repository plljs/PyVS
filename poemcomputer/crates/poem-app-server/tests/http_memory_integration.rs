use poem_app_server::{HttpServerConfig, MemOsHttpAdapter, MemOsHttpServer, MemoryApi};
use serde_json::{Value, json};
use std::net::SocketAddr;
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

async fn scheduler_sse(address: SocketAddr, path: &str) -> BufReader<TcpStream> {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer scheduler-sse\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert!(line.contains("200 OK"), "{line}");
    let mut content_type = false;
    loop {
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
        if line
            .to_ascii_lowercase()
            .contains("content-type: text/event-stream")
        {
            content_type = true;
        }
    }
    assert!(content_type);
    reader
}

async fn sse_event(reader: &mut BufReader<TcpStream>) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let mut line = String::new();
            assert!(
                reader.read_line(&mut line).await.unwrap() > 0,
                "SSE ended without expected event"
            );
            if let Some(data) = line.strip_prefix("data: ") {
                return serde_json::from_str(data.trim()).unwrap();
            }
        }
    })
    .await
    .expect("SSE event deadline")
}

#[tokio::test]
async fn scheduler_sse_reports_live_completion_timeout_revocation_and_disconnect() {
    let directory = tempdir().unwrap();
    let context =
        poem_app_server::memos_generation::context_for_workspace(directory.path()).unwrap();
    let workspace = poem_cli::memory::memory_workspace_id(directory.path());
    let api = MemoryApi::open(directory.path().join("memory.sqlite"))
        .await
        .unwrap();
    let root = poem_db::MemoryAccessContext::for_session(
        workspace.clone(),
        &poem_protocol::SessionId::new("sse").unwrap(),
        Some("root".into()),
        None,
    );
    let store = api.sqlite_store();
    store.ensure_memos_identity(&root).await.unwrap();
    store
        .create_memos_cube(&root, "cube", "Cube", None)
        .await
        .unwrap();
    store
        .create_memos_user(
            &root,
            "alice",
            "Alice",
            poem_db::memos_users::UserRole::User,
        )
        .await
        .unwrap();
    store
        .grant_memos_cube(&root, "cube", "alice")
        .await
        .unwrap();
    let mut alice = root.clone();
    alice.user_id = Some("alice".into());
    let enqueue = |id: &str| {
        let store = store.clone();
        let access = alice.clone();
        let id = id.to_owned();
        async move {
            store
                .enqueue_scheduler_task(
                    &access,
                    &json!({"user_id":"alice","mem_cube_id":"cube",
            "item_id":id,"label":"add","content":"work"}),
                )
                .await
                .unwrap();
        }
    };
    enqueue("complete-me").await;
    let server = MemOsHttpServer::bind_with_config(
        "127.0.0.1:0".parse().unwrap(),
        MemOsHttpAdapter::new(api.clone()).with_cube_context(context),
        HttpServerConfig {
            bearer_token: Some("scheduler-sse".into()),
            requests_per_minute: None,
            principal: Some(poem_app_server::HttpPrincipal {
                workspace_id: workspace,
                user_id: Some("alice".into()),
                agent_id: None,
                cube_ids: vec!["cube".into()],
            }),
        },
    )
    .await
    .unwrap();
    let address = server.local_addr().unwrap();
    let task = tokio::spawn(server.run());
    let (status, _) = request(
        address,
        "GET",
        "/product/scheduler/wait/stream?user_name=root",
        None,
        Some("scheduler-sse"),
    )
    .await;
    assert_eq!(status, 403);
    let (status, _) = request(
        address,
        "GET",
        "/product/scheduler/wait/stream?user_name=alice&poll_interval=0",
        None,
        Some("scheduler-sse"),
    )
    .await;
    assert_eq!(status, 422);
    let mut reader = scheduler_sse(
        address,
        "/product/scheduler/wait/stream?user_name=alice&poll_interval=0.01&timeout_seconds=2",
    )
    .await;
    let running = sse_event(&mut reader).await;
    assert_eq!(running["status"], "running");
    assert_eq!(running["active_tasks"], 1);
    assert_eq!(running["user_name"], "alice");
    assert!(
        running["instance_id"]
            .as_str()
            .unwrap()
            .starts_with("sqlite:")
    );
    assert!(running.get("timed_out").is_none());
    let now = chrono::Utc::now().timestamp();
    store
        .claim_scheduler_tasks(&alice, "alice", "cube", "worker", now, 60, 1)
        .await
        .unwrap();
    store
        .acknowledge_scheduler_task(&alice, "alice", "cube", "complete-me", "worker", now)
        .await
        .unwrap();
    loop {
        let event = sse_event(&mut reader).await;
        if event["status"] == "idle" {
            assert_eq!(event["active_tasks"], 0);
            break;
        }
    }
    let mut remainder = String::new();
    reader.read_to_string(&mut remainder).await.unwrap();
    assert!(remainder.trim().is_empty());
    enqueue("still-running").await;
    let mut reader = scheduler_sse(
        address,
        "/product/scheduler/wait/stream?user_name=alice&poll_interval=0.01&timeout_seconds=0.03",
    )
    .await;
    let first = sse_event(&mut reader).await;
    assert_eq!(first["status"], "running");
    loop {
        let event = sse_event(&mut reader).await;
        if event["status"] == "timeout" {
            assert_eq!(event["active_tasks"], 1);
            assert_eq!(event["timed_out"], true);
            break;
        }
    }
    let mut disconnected = scheduler_sse(
        address,
        "/product/scheduler/wait/stream?user_name=alice&poll_interval=0.01&timeout_seconds=3600",
    )
    .await;
    assert_eq!(sse_event(&mut disconnected).await["status"], "running");
    drop(disconnected);
    let (status, queue) = request(
        address,
        "GET",
        "/product/scheduler/task_queue_status?user_id=alice",
        None,
        Some("scheduler-sse"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(queue["data"]["remaining_tasks_count"], 1);
    assert_eq!(
        queue["data"]["pending_tasks_count"], 0,
        "SSE must not claim tasks"
    );
    let mut reader = scheduler_sse(
        address,
        "/product/scheduler/wait/stream?user_name=alice&poll_interval=0.01&timeout_seconds=2",
    )
    .await;
    assert_eq!(sse_event(&mut reader).await["status"], "running");
    store
        .revoke_memos_cube(&root, "cube", "alice")
        .await
        .unwrap();
    loop {
        let event = sse_event(&mut reader).await;
        if event["status"] == "error" {
            assert_eq!(event["detail"], "stream_failed");
            assert_eq!(event["user_name"], "alice");
            assert!(
                event["exception"]
                    .as_str()
                    .unwrap()
                    .contains("access denied")
            );
            break;
        }
    }
    let mut end = Vec::new();
    reader.read_to_end(&mut end).await.unwrap();
    assert!(String::from_utf8(end).unwrap().trim().is_empty());
    task.abort();
}

struct TestServer {
    api: MemoryApi,
    address: SocketAddr,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    _directory: tempfile::TempDir,
}

impl TestServer {
    async fn start(config: HttpServerConfig) -> Self {
        let directory = tempdir().expect("temporary database directory");
        let api = MemoryApi::open(directory.path().join("memory.sqlite"))
            .await
            .expect("open memory database");
        let server = MemOsHttpServer::bind_with_config(
            "127.0.0.1:0".parse().unwrap(),
            MemOsHttpAdapter::new(api.clone()),
            config,
        )
        .await
        .expect("bind HTTP server");
        let address = server.local_addr().expect("server address");
        let task = tokio::spawn(server.run());
        Self {
            api,
            address,
            task,
            _directory: directory,
        }
    }
}

#[tokio::test]
async fn original_id_lookup_requests_use_authenticated_cube_scope() {
    let server = TestServer::start(HttpServerConfig {
        bearer_token: Some("lookup-token".into()),
        requests_per_minute: None,
        principal: Some(poem_app_server::HttpPrincipal {
            workspace_id: "w".into(),
            user_id: Some("u".into()),
            agent_id: None,
            cube_ids: vec!["a".into()],
        }),
    })
    .await;
    let mut ids = Vec::new();
    for cube in ["a", "b"] {
        let added = server
            .api
            .add(poem_app_server::AddMemoryRequest {
                identity: serde_json::from_value(
                    json!({"workspaceId":"w","cubeId":cube,"userId":"u","sessionId":"s"}),
                )
                .unwrap(),
                key: cube.into(),
                value: format!("private {cube}"),
                scope: Default::default(),
                metadata: None,
            })
            .await
            .unwrap();
        ids.push(added.memory.id);
    }
    let (status, body) = request(
        server.address,
        "GET",
        &format!("/product/get_memory/{}", ids[0]),
        None,
        Some("lookup-token"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["data"]["memory"], "private a");
    let encoded = format!("%{:02X}{}", ids[0].as_bytes()[0], &ids[0][1..]);
    let (status, body) = request(
        server.address,
        "GET",
        &format!("/product/get_memory/{encoded}"),
        None,
        Some("lookup-token"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["data"]["id"], ids[0]);
    let (status, _) = request(
        server.address,
        "GET",
        "/product/get_memory/%GG",
        None,
        Some("lookup-token"),
    )
    .await;
    assert_eq!(status, 422);
    let (status, body) = request(
        server.address,
        "GET",
        &format!("/product/get_memory/{}", ids[1]),
        None,
        Some("lookup-token"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(body["data"].is_null());
    let (status, body) = request(
        server.address,
        "POST",
        "/product/get_memory_by_ids",
        Some(json!([ids[1], ids[0], ids[0], "missing"])),
        Some("lookup-token"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["data"]["memories"].as_array().unwrap().len(), 1);
    assert_eq!(body["data"]["memories"][0]["id"], ids[0]);
    let (status, _) = request(
        server.address,
        "POST",
        "/product/get_memory_by_ids",
        Some(
            json!({"identity":{"workspaceId":"w","cubeId":"b","userId":"u"},"memory_ids":[ids[1]]}),
        ),
        Some("lookup-token"),
    )
    .await;
    assert_eq!(status, 403);
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn dashboard_statistics_respect_authenticated_scope() {
    let server = TestServer::start(HttpServerConfig {
        bearer_token: Some("dashboard-token".into()),
        requests_per_minute: None,
        principal: Some(poem_app_server::HttpPrincipal {
            workspace_id: "w".into(),
            user_id: Some("u".into()),
            agent_id: None,
            cube_ids: vec!["a".into()],
        }),
    })
    .await;
    for cube in ["a", "b"] {
        server
            .api
            .add(poem_app_server::AddMemoryRequest {
                identity: serde_json::from_value(
                    json!({"workspaceId":"w","cubeId":cube,"userId":"u","sessionId":"s"}),
                )
                .unwrap(),
                key: "private".into(),
                value: cube.into(),
                scope: Default::default(),
                metadata: Some(json!({"memory_type":"PreferenceMemory"})),
            })
            .await
            .unwrap();
    }
    let (status, body) = request(
        server.address,
        "POST",
        "/product/get_memory_dashboard",
        Some(json!({"user_id":"u","workspace_id":"w","mem_cube_id":"a"})),
        Some("dashboard-token"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["statistics"]["total_preference_nodes"], 1);
    assert_eq!(body["data"]["pref_mem"][0]["memories"][0]["memory"], "a");
    let (status, _) = request(
        server.address,
        "POST",
        "/product/get_memory_dashboard",
        Some(json!({"user_id":"u","workspace_id":"w","mem_cube_id":"b"})),
        Some("dashboard-token"),
    )
    .await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn scheduler_query_routes_use_principal_scope_over_real_tcp() {
    let directory = tempdir().unwrap();
    let context =
        poem_app_server::memos_generation::context_for_workspace(directory.path()).unwrap();
    let workspace = poem_cli::memory::memory_workspace_id(directory.path());
    let api = MemoryApi::open(directory.path().join("memory.sqlite"))
        .await
        .unwrap();
    let identity: poem_app_server::MemoryIdentity = serde_json::from_value(json!({
        "workspaceId":workspace,"cubeId":"a","userId":"root"}))
    .unwrap();
    for cube in ["a", "b"] {
        let mut cube_identity = identity.clone();
        cube_identity.cube_id = cube.into();
        api.create_cube(poem_app_server::CreateCubeRequest {
            identity: cube_identity,
            name: None,
            path: None,
        })
        .await
        .unwrap();
    }
    let access = poem_db::MemoryAccessContext::for_session(
        workspace.clone(),
        &poem_protocol::SessionId::new("scheduler-http").unwrap(),
        Some("root".into()),
        None,
    );
    for (id, cube) in [("visible-task", "a"), ("hidden-task", "b")] {
        api.sqlite_store()
            .enqueue_scheduler_task(
                &access,
                &json!({"user_id":"root",
            "mem_cube_id":cube,"item_id":id,"label":"add","content":"work"}),
            )
            .await
            .unwrap();
    }
    let server = MemOsHttpServer::bind_with_config(
        "127.0.0.1:0".parse().unwrap(),
        MemOsHttpAdapter::new(api.clone()).with_cube_context(context),
        HttpServerConfig {
            bearer_token: Some("scheduler-token".into()),
            requests_per_minute: None,
            principal: Some(poem_app_server::HttpPrincipal {
                workspace_id: workspace,
                user_id: Some("root".into()),
                agent_id: None,
                cube_ids: vec!["a".into()],
            }),
        },
    )
    .await
    .unwrap();
    let address = server.local_addr().unwrap();
    let task = tokio::spawn(server.run());
    let (status, body) = request(
        address,
        "GET",
        "/product/scheduler/status?user_id=root",
        None,
        Some("scheduler-token"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    assert_eq!(body["data"][0]["task_id"], "visible-task");
    let (status, _) = request(
        address,
        "GET",
        "/product/scheduler/status?user_id=other",
        None,
        Some("scheduler-token"),
    )
    .await;
    assert_eq!(status, 403);
    let (status, body) = request(
        address,
        "GET",
        "/product/scheduler/allstatus",
        None,
        Some("scheduler-token"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["all_tasks_summary"]["waiting"], 1);
    let (status, body) = request(
        address,
        "POST",
        "/product/scheduler/wait?user_name=root&timeout_seconds=0",
        None,
        Some("scheduler-token"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["message"], "timeout");
    assert_eq!(body["data"]["running_tasks"], 1);
    let (status, _) = request(
        address,
        "GET",
        "/product/scheduler/status?user_id=root",
        None,
        None,
    )
    .await;
    assert_eq!(status, 401);
    task.abort();
}

async fn request(
    address: SocketAddr,
    method: &str,
    path: &str,
    body: Option<Value>,
    bearer_token: Option<&str>,
) -> (u16, Value) {
    let body_bytes = body
        .map(|value| serde_json::to_vec(&value).expect("serialize JSON body"))
        .unwrap_or_default();
    let authorization = bearer_token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body_bytes.len()
    );

    let mut stream = TcpStream::connect(address)
        .await
        .expect("connect to server");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request headers");
    if !body_bytes.is_empty() {
        stream
            .write_all(&body_bytes)
            .await
            .expect("write request body");
    }
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read HTTP response");

    let response = String::from_utf8(response).expect("HTTP response is UTF-8");
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .expect("HTTP response has headers");
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
        .expect("HTTP status");
    let body = serde_json::from_str(body).expect("JSON response body");
    (status, body)
}

fn identity() -> Value {
    json!({
        "workspaceId": "workspace",
        "cubeId": "cube",
        "userId": "user",
        "sessionId": "session"
    })
}

#[tokio::test]
async fn bearer_auth_rejects_missing_token_over_real_tcp() {
    let server = TestServer::start(HttpServerConfig {
        bearer_token: Some("secret".into()),
        requests_per_minute: None,
        principal: None,
    })
    .await;

    let (status, body) = request(server.address, "GET", "/health", None, None).await;
    assert_eq!(status, 401);
    assert_eq!(body["error"], "unauthorized");
}

#[tokio::test]
async fn rate_limit_returns_429_over_real_tcp() {
    let server = TestServer::start(HttpServerConfig {
        bearer_token: None,
        requests_per_minute: Some(1),
        principal: None,
    })
    .await;

    let (first, _) = request(server.address, "GET", "/health", None, None).await;
    assert_eq!(first, 200);
    let (status, body) = request(server.address, "GET", "/health", None, None).await;
    assert_eq!(status, 429);
    assert_eq!(body["error"], "rate limit exceeded");
}

#[tokio::test]
async fn authenticated_principal_cannot_select_another_user_or_cube() {
    let server = TestServer::start(HttpServerConfig {
        bearer_token: Some("fixture-token".into()),
        requests_per_minute: None,
        principal: Some(poem_app_server::HttpPrincipal {
            workspace_id: "workspace".into(),
            user_id: Some("user".into()),
            agent_id: None,
            cube_ids: vec!["cube".into()],
        }),
    })
    .await;
    for wrong in [
        json!({"workspaceId":"workspace","userId":"other","sessionId":"session","cubeId":"cube"}),
        json!({"workspaceId":"workspace","userId":"user","sessionId":"session","cubeId":"other"}),
    ] {
        let (status, _) = request(
            server.address,
            "POST",
            "/product/search",
            Some(json!({"identity":wrong})),
            Some("fixture-token"),
        )
        .await;
        assert_eq!(status, 403);
    }
    let (status, _) = request(
        server.address,
        "POST",
        "/product/search",
        Some(json!({"identity":identity()})),
        Some("fixture-token"),
    )
    .await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn malformed_json_receives_a_validation_envelope() {
    let server = TestServer::start(Default::default()).await;
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    stream
        .write_all(
            b"POST /product/search HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\n\r\n{",
        )
        .await
        .unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.starts_with("HTTP/1.1 422"));
    assert!(text.contains("\"detail\":["));
}

#[tokio::test]
async fn oversized_payload_returns_413_over_real_tcp() {
    let server = TestServer::start(HttpServerConfig::default()).await;
    let mut stream = TcpStream::connect(server.address)
        .await
        .expect("connect to server");
    stream
        .write_all(
            b"POST /product/add HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1048577\r\nConnection: close\r\n\r\n",
        )
        .await
        .expect("write oversized request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read HTTP response");
    assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 413 Payload Too Large"));
}

#[tokio::test]
async fn product_memory_routes_complete_full_lifecycle_over_real_tcp() {
    let server = TestServer::start(HttpServerConfig::default()).await;
    let identity = identity();

    let (status, body) = request(
        server.address,
        "POST",
        "/product/create_cube",
        Some(json!({"identity": identity, "name": "Personal"})),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["cubeId"], "cube");

    let (status, body) = request(
        server.address,
        "POST",
        "/product/add",
        Some(json!({
            "identity": identity,
            "key": "favorite-drink",
            "value": "I prefer tea",
            "scope": "user",
            "metadata": {"source": "integration-test"}
        })),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let memory = body["memory"].clone();
    let memory_id = memory["id"].as_str().expect("memory id").to_owned();
    assert_eq!(memory["value"], "I prefer tea");

    let (status, body) = request(
        server.address,
        "POST",
        "/product/search",
        Some(json!({"identity": identity, "query": "tea", "limit": 10})),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["memories"].as_array().unwrap().len(), 1);
    assert_eq!(body["memories"][0]["id"], memory_id);

    let (status, body) = request(
        server.address,
        "POST",
        "/product/get_memory",
        Some(json!({"identity":identity,"page":1,"page_size":1})),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["data"]["text_mem"][0]["total_nodes"], 1);
    assert_eq!(body["data"]["text_mem"][0]["memories"][0]["id"], memory_id);

    let (status, bundle) = request(
        server.address,
        "POST",
        "/product/export",
        Some(json!({"identity": identity})),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(bundle["schemaVersion"], 1);
    assert_eq!(bundle["entries"].as_array().unwrap().len(), 1);

    let (status, imported) = request(
        server.address,
        "POST",
        "/import",
        Some(json!({
            "identity": identity,
            "bundle": bundle,
            "policy": "same_workspace_only"
        })),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(imported["imported"], 1);

    let mut updated_memory = memory;
    updated_memory["value"] = json!("I prefer coffee");
    let (status, body) = request(
        server.address,
        "PUT",
        "/product/update",
        Some(json!({"identity": identity, "memory": updated_memory})),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["memory"]["value"], "I prefer coffee");

    let (status, body) = request(
        server.address,
        "POST",
        "/product/feedback",
        Some(json!({
            "identity": identity,
            "memoryId": memory_id,
            "rating": 5,
            "comment": "confirmed"
        })),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["memory"]["metadata"]["feedback"]["rating"], 5);

    let (status, body) = request(
        server.address,
        "POST",
        "/product/delete",
        Some(json!({
            "identity": identity,
            "threadId": "session",
            "key": "favorite-drink",
            "reason": "integration-test"
        })),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["deleted"], true);

    let (status, body) = request(
        server.address,
        "POST",
        "/product/search",
        Some(json!({"identity": identity, "query": "coffee", "limit": 10})),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert!(body["memories"].as_array().unwrap().is_empty());
}
