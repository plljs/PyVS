use poem_app_server::{memory_agent_api::AgentRequest, memos_generation::MemoryModel, *};
use poem_memory::memos_openai::Overrides;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};

struct Model {
    gate: Option<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>,
}
impl MemoryModel for Model {
    fn generate(&self, messages: &Value, _: &Overrides) -> Result<String, String> {
        let text = messages[0]["content"].as_str().unwrap();
        assert!(!text.contains("SECRET_OTHER_CUBE"));
        if text.contains("query rewriting specialist") {
            return Ok("orchid".into());
        }
        assert!(text.contains("information sufficiency analyst"));
        if let Some((ready, release)) = &self.gate {
            ready.send(()).unwrap();
            release
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
        }
        Ok(r#"{"status":"needs_raw"}"#.into())
    }
    fn generate_stream(
        &self,
        _: &Value,
        _: &Overrides,
        _: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), String> {
        unreachable!()
    }
}
fn identity(cube: &str) -> MemoryIdentity {
    serde_json::from_value(json!({"workspaceId":"w","cubeId":cube,"userId":"u","sessionId":"s"}))
        .unwrap()
}

#[tokio::test]
async fn upstream_raw_sources_are_scoped_ephemeral_and_revalidated() {
    for revoke in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let api = MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        for (cube, text) in [("a", "orchid summary"), ("b", "orchid SECRET_OTHER_CUBE")] {
            api.add(AddMemoryRequest {
                identity: identity(cube), key: "fact".into(), value: text.into(), scope: Default::default(),
                metadata: Some(json!({"sources":[{"type":"chat","chat_time":"2026-10-16","role":"user","content":"original orchid fact"}]})),
            }).await.unwrap();
        }
        let (ready_tx, ready_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let adapter = MemOsAgentAdapter::new(api.sqlite_store()).with_model(Arc::new(Model {
            gate: revoke.then(|| (ready_tx, Mutex::new(release_rx))),
        }));
        let request: AgentRequest =
            serde_json::from_value(json!({"identity":identity("a"),"query":"orchid"})).unwrap();
        let task = tokio::spawn(async move { adapter.deepsearch(request, false).await });
        if revoke {
            tokio::task::spawn_blocking(move || {
                ready_rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap()
            })
            .await
            .unwrap();
            api.delete(DeleteMemoryRequest {
                identity: identity("a"),
                thread_id: "s".into(),
                key: "fact".into(),
                reason: "removed during model call".into(),
            })
            .await
            .unwrap();
            release_tx.send(()).unwrap();
        }
        let result = task.await.unwrap();
        if revoke {
            assert!(result.unwrap_err().to_string().contains("sources changed"));
        } else {
            let result = result.unwrap();
            assert_eq!(result.context.len(), 1);
            assert_eq!(
                result.context[0].value,
                "2026-10-16 user: original orchid fact\n"
            );
            assert!(result.answer.is_none());
            assert_eq!(result.rounds, 1);
            assert_eq!(
                api.list_cube_memories(&identity("a")).await.unwrap()[0].value,
                "orchid summary"
            );
        }
    }
}
