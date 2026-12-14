use poem_app_server::*;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
async fn get(
    address: std::net::SocketAddr,
    path: &str,
    token: Option<&str>,
) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Connection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        stream.read_to_end(&mut bytes),
    )
    .await
    .unwrap()
    .unwrap();
    let end = bytes.windows(4).position(|s| s == b"\r\n\r\n").unwrap();
    let header = String::from_utf8(bytes[..end].to_vec()).unwrap();
    let status = header.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, header, bytes[end + 4..].to_vec())
}
#[tokio::test]
async fn binary_skill_download_is_scoped_authenticated_and_checks_revoked_cube() {
    let directory = tempfile::tempdir().unwrap();
    let mut context = memos_generation::context_for_workspace(directory.path()).unwrap();
    context.runtime_config.project.sandbox = None;
    context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"multimodal_struct","config":{"llm":{"backend":"openai","config":{"api_key":"unused","api_base":"http://127.0.0.1:9","model_name_or_path":"unused"}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"unused","base_url":"http://127.0.0.1:9","model_name_or_path":"unused"}},"chunker":{"backend":"sentence","config":{}},"skills_dir_config":{"skills_local_tmp_dir":directory.path().join("tmp"),"skills_local_dir":directory.path().join("published")}}}));
    let workspace = poem_cli::memory::memory_workspace_id(directory.path());
    let api = MemoryApi::open(directory.path().join("memory.sqlite"))
        .await
        .unwrap();
    let identity = |cube: &str| MemoryIdentity {
        workspace_id: workspace.clone(),
        cube_id: cube.into(),
        user_id: Some("alice".into()),
        agent_id: None,
        session_id: Some("skills".into()),
    };
    for cube in ["a", "b"] {
        api.create_cube(CreateCubeRequest {
            identity: identity(cube),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        api.add(AddMemoryRequest {
            identity: identity(cube),
            key: "seed".into(),
            value: "seed".into(),
            scope: Default::default(),
            metadata: None,
        })
        .await
        .unwrap();
    }
    let binding = poem_cli::memos_reader_factory::bind_fast_multimodal(&context).unwrap();
    let repo =
        poem_cli::memos_skill_files::LocalRepository::scoped(&binding, &workspace, "a", "alice")
            .unwrap();
    let published = repo
        .write_upload(
            &json!({"name":"Shared Name","description":"cube a"}),
            &json!({"user_id":"alice"}),
        )
        .unwrap();
    let expected = repo.read_download("shared_name.zip").unwrap();
    let other =
        poem_cli::memos_skill_files::LocalRepository::scoped(&binding, &workspace, "b", "alice")
            .unwrap();
    other
        .write_upload(
            &json!({"name":"Shared Name","description":"cube b"}),
            &json!({"user_id":"alice"}),
        )
        .unwrap();
    assert_ne!(
        repo.read_download("shared_name.zip").unwrap(),
        other.read_download("shared_name.zip").unwrap()
    );
    let adapter = MemOsHttpAdapter::new(api.clone()).with_cube_context(context);
    let server = MemOsHttpServer::bind("127.0.0.1:0".parse().unwrap(), adapter.clone())
        .await
        .unwrap();
    let address = server.local_addr().unwrap();
    let task = tokio::spawn(server.run());
    let query = format!("workspaceId={workspace}&cubeId=a&userId=alice");
    let url = format!("{}?{query}", published.download_path);
    let (status, header, body) = get(address, &url, None).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert!(header.contains("Content-Type: application/zip"));
    assert!(header.contains("Cache-Control: no-store"));
    assert_eq!(body, expected);
    assert_eq!(get(address, &published.download_path, None).await.0, 403);
    assert_eq!(
        get(address, &url.replace("userId=alice", "userId=bob"), None)
            .await
            .0,
        403
    );
    assert_eq!(
        get(address, &url.replace("cubeId=a", "cubeId=b"), None)
            .await
            .0,
        403
    );
    assert_eq!(
        get(
            address,
            &url.replace("shared_name.zip", "%2fescape.zip"),
            None
        )
        .await
        .0,
        400
    );
    assert_eq!(
        get(address, &format!("{url}&user_id=alice"), None).await.0,
        400
    );
    let principal = HttpPrincipal {
        workspace_id: workspace.clone(),
        user_id: Some("alice".into()),
        agent_id: None,
        cube_ids: vec!["a".into()],
    };
    let secured = MemOsHttpServer::bind_with_config(
        "127.0.0.1:0".parse().unwrap(),
        adapter,
        HttpServerConfig {
            bearer_token: Some("skill-token".into()),
            principal: Some(principal),
            requests_per_minute: None,
        },
    )
    .await
    .unwrap();
    let secured_address = secured.local_addr().unwrap();
    let secured_task = tokio::spawn(secured.run());
    assert_eq!(
        get(secured_address, &published.download_path, None).await.0,
        401
    );
    assert_eq!(
        get(
            secured_address,
            &published.download_path,
            Some("skill-token")
        )
        .await
        .0,
        200
    );
    assert_eq!(
        get(
            secured_address,
            &format!("{url}&agentId=spoof"),
            Some("skill-token")
        )
        .await
        .0,
        403
    );
    let access = poem_db::MemoryAccessContext::for_session(
        workspace,
        &poem_protocol::SessionId::new("skills").unwrap(),
        Some("alice".into()),
        None,
    );
    assert!(
        api.sqlite_store()
            .delete_memos_cube(&access, "a")
            .await
            .unwrap()
    );
    assert_eq!(
        get(
            secured_address,
            &published.download_path,
            Some("skill-token")
        )
        .await
        .0,
        403
    );
    assert!(published.zip_path.exists());
    task.abort();
    secured_task.abort();
}
