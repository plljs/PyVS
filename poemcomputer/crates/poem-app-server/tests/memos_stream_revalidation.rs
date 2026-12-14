use poem_app_server::memos_generation::MemoryModel;
use poem_app_server::*;
use poem_memory::memos_openai::Overrides;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
struct PausedModel(Mutex<mpsc::Receiver<()>>);
impl MemoryModel for PausedModel {
    fn generate(&self, _: &Value, _: &Overrides) -> Result<String, String> {
        unreachable!()
    }
    fn generate_stream(
        &self,
        messages: &Value,
        _: &Overrides,
        emit: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        assert!(messages.to_string().contains("orchid secret"));
        if !emit("first authorized chunk") {
            return Ok(());
        }
        self.0
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| e.to_string())?;
        emit("FORBIDDEN_LATER_CHUNK");
        Ok(())
    }
}
async fn event(reader: &mut BufReader<tokio::net::TcpStream>) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if let Some(data) = line.strip_prefix("data: ") {
                return serde_json::from_str(data.trim()).unwrap();
            }
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn stream_revalidates_before_each_chunk_after_source_deletion_and_cube_revocation() {
    for revoke in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let api = MemoryApi::open(directory.path().join("memory.sqlite"))
            .await
            .unwrap();
        let identity: MemoryIdentity = serde_json::from_value(
            json!({"workspaceId":"w","cubeId":"cube","userId":"alice","sessionId":"s"}),
        )
        .unwrap();
        api.create_cube(CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        api.add(AddMemoryRequest {
            identity: identity.clone(),
            key: "fact".into(),
            value: "orchid secret".into(),
            scope: Default::default(),
            metadata: None,
        })
        .await
        .unwrap();
        let (release, resume) = mpsc::channel();
        let adapter = MemOsHttpAdapter::new(api.clone())
            .with_model(Arc::new(PausedModel(Mutex::new(resume))));
        let server = MemOsHttpServer::bind_with_config(
            "127.0.0.1:0".parse().unwrap(),
            adapter,
            HttpServerConfig {
                bearer_token: Some("test".into()),
                requests_per_minute: None,
                principal: Some(HttpPrincipal {
                    workspace_id: "w".into(),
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
        let body =
            json!({"identity":identity,"query":"orchid","addMessageOnAnswer":false}).to_string();
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        socket.write_all(format!("POST /product/chat/stream HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        let mut reader = BufReader::new(socket);
        let first = event(&mut reader).await;
        assert_eq!(first["type"], "text");
        assert_eq!(first["data"], "first authorized chunk");
        if revoke {
            api.sqlite_store()
                .delete_memos_cube(
                    &poem_db::MemoryAccessContext {
                        workspace_id: "w".into(),
                        user_id: Some("alice".into()),
                        agent_id: None,
                        session_id: Some("s".into()),
                        allow_cross_session: false,
                        allow_cross_workspace: false,
                        system: false,
                    },
                    &identity.cube_id,
                )
                .await
                .unwrap();
        } else {
            api.delete(DeleteMemoryRequest {
                identity: identity.clone(),
                thread_id: "s".into(),
                key: "fact".into(),
                reason: "source removed between chunks".into(),
            })
            .await
            .unwrap();
        }
        release.send(()).unwrap();
        let next = event(&mut reader).await;
        assert_eq!(next["type"], "error", "{next}");
        assert!(!next.to_string().contains("FORBIDDEN_LATER_CHUNK"));
        if revoke {
            assert!(
                api.search(SearchMemoryRequest {
                    identity: identity.clone(),
                    query: "orchid".into(),
                    limit: 5
                })
                .await
                .is_err()
            );
        }
        task.abort();
    }
}
