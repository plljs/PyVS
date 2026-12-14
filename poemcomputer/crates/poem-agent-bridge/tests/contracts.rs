use poem_agent_bridge::{
    ApprovalDecision, BridgeConfig, EngineKind, EngineSession, EventKind, events::Normalizer,
    journal::Journal,
};
use serde_json::{Value, json};
use std::path::Path;
fn config(engine: &str) -> BridgeConfig {
    serde_json::from_value(json!({"engine":engine,"cwd":std::env::current_dir().unwrap(),"provider":"deepseek","model":"test","requestTimeoutMs":3000})).unwrap()
}
#[test]
fn config_security() {
    let mut c = config("openclaw");
    c.device_key_env = Some("TEST_SEED".into());
    for url in [
        "ws://example.com",
        "wss://user:pass@example.com",
        "wss://example.com?token=x",
    ] {
        c.endpoint = Some(url.into());
        assert!(c.validate().is_err());
    }
    c.endpoint = Some("ws://127.0.0.1:18789".into());
    assert!(
        c.validate()
            .unwrap_err()
            .to_string()
            .contains("temporarily disabled")
    );
}
#[test]
fn receipt_is_sticky_and_idle_is_not_receipt() {
    let mut n = Normalizer::new(EngineKind::Dsh, "s".into(), None, Some("receipt".into()));
    let idle = json!({"method":"session.status","params":{"sessionId":"s","status":"idle"}});
    assert_ne!(n.apply(&idle)[0].0, EventKind::Finished);
    for id in ["receipt", "different"] {
        n.apply(&json!({"method":"session.event","params":{"sessionId":"s","event":{"type":"agent/inbox/spliced","data":{"messageIds":[id]}}}}));
    }
    assert_eq!(n.apply(&idle)[0].0, EventKind::Finished);
}
#[test]
fn gateway_snapshot_gap_and_other_run() {
    let mut n = Normalizer::new(EngineKind::Openclaw, "s".into(), Some("r".into()), None);
    let mut v = json!({"type":"event","event":"agent","seq":10,"payload":{"runId":"r","stream":"assistant","data":{"text":"a","delta":"a"}}});
    assert_eq!(n.apply(&v)[0].0, EventKind::AssistantSnapshot);
    assert!(n.apply(&v).is_empty());
    v["seq"] = json!(11);
    v["payload"]["runId"] = json!("other");
    assert!(n.apply(&v).is_empty());
    v["seq"] = json!(13);
    assert_eq!(n.apply(&v)[1].0, EventKind::Finished);
}
#[test]
fn journal_recovers_cursor_and_partial_tail() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let j = Journal::create(d.path(), &id).unwrap();
    for _ in 0..3 {
        j.append(poem_agent_bridge::BridgeEvent {
            sequence: 0,
            bridge_id: id.clone(),
            engine: EngineKind::Codex,
            remote_session_id: "s".into(),
            remote_run_id: None,
            kind: EventKind::Status,
            data: json!({}),
        })
        .unwrap();
    }
    std::fs::OpenOptions::new()
        .append(true)
        .open(j.path())
        .unwrap()
        .write_all(b"{\"partial\":")
        .unwrap();
    assert_eq!(j.read(1, 1).unwrap()[0].sequence, 2);
    assert_eq!(j.read(0, 512).unwrap().len(), 3);
}
#[test]
fn migration_never_overwrites() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("plugin");
    poem_agent_bridge::migration::generate(
        EngineKind::Dsh,
        &path,
        &std::env::current_dir().unwrap(),
    )
    .unwrap();
    assert!(path.join("mcp.json").exists());
    assert!(
        poem_agent_bridge::migration::generate(
            EngineKind::Dsh,
            &path,
            &std::env::current_dir().unwrap()
        )
        .is_err()
    );
}
fn python() -> String {
    std::env::var("POEM_TEST_PYTHON")
        .unwrap_or_else(|_| if cfg!(windows) { "python" } else { "python3" }.into())
}
#[tokio::test]
#[ignore = "Agent bridge temporarily disabled pending controlled network isolation"]
async fn codex_early_events_and_denied_approval() {
    let d = tempfile::tempdir().unwrap();
    let mut c = config("codex");
    c.command = Some(python());
    c.args = vec![
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/mock_stdio.py")
            .to_string_lossy()
            .into(),
        "codex".into(),
    ];
    let mut s = EngineSession::connect(c, d.path(), None).await.unwrap();
    s.start("test").await.unwrap();
    let mut text = String::new();
    let mut denied = false;
    while s.running() {
        for e in tokio::time::timeout(std::time::Duration::from_secs(5), s.next())
            .await
            .unwrap()
            .unwrap()
        {
            if e.kind == EventKind::AssistantDelta {
                text.push_str(e.data["text"].as_str().unwrap());
            }
            if e.kind == EventKind::ApprovalRequested {
                s.decide(e.data["requestId"].clone(), ApprovalDecision::Deny)
                    .await
                    .unwrap();
                denied = true;
            }
        }
    }
    assert_eq!(text, "early text");
    assert!(denied);
    assert!(
        s.decide(json!("approval"), ApprovalDecision::AllowOnce)
            .await
            .is_err()
    );
}
#[tokio::test]
#[ignore = "Agent bridge temporarily disabled pending controlled network isolation"]
async fn dsh_receipt_tools_and_commit() {
    let d = tempfile::tempdir().unwrap();
    let mut c = config("dsh");
    c.command = Some(python());
    c.args = vec![
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/mock_stdio.py")
            .to_string_lossy()
            .into(),
        "dsh".into(),
    ];
    let mut s = EngineSession::connect(c, d.path(), None).await.unwrap();
    s.start("test").await.unwrap();
    let mut kinds = Vec::new();
    let mut text = String::new();
    while s.running() {
        for e in tokio::time::timeout(std::time::Duration::from_secs(5), s.next())
            .await
            .unwrap()
            .unwrap()
        {
            if e.kind == EventKind::Message {
                text = e.data["text"].as_str().unwrap().into();
            }
            kinds.push(e.kind);
        }
    }
    assert_eq!(text, "DSH done");
    assert!(kinds.contains(&EventKind::ToolStarted));
    assert!(kinds.contains(&EventKind::ToolFinished));
    assert_eq!(kinds.last(), Some(&EventKind::Finished));
}
#[tokio::test]
#[ignore = "Agent bridge temporarily disabled pending controlled network isolation"]
async fn gateway_signed_handshake_and_stream() {
    use base64::Engine;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    use futures::{SinkExt, StreamExt};
    let d = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seed_env = "POEM_BRIDGE_GATEWAY_TEST_SEED".to_owned();
    if std::env::var(&seed_env).is_err() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "gateway_signed_handshake_and_stream",
                "--nocapture",
            ])
            .env(
                &seed_env,
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32]),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"type":"event","event":"connect.challenge","payload":{"nonce":"nonce-1","ts":12345}}).to_string())).await.unwrap();
        while let Some(Ok(frame)) = ws.next().await {
            if !frame.is_text() {
                continue;
            }
            let r: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            let result = match r["method"].as_str().unwrap() {
                "connect" => {
                    let p = &r["params"];
                    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
                    let pubkey: [u8; 32] = b64
                        .decode(p["device"]["publicKey"].as_str().unwrap())
                        .unwrap()
                        .try_into()
                        .unwrap();
                    let sig = Signature::from_slice(
                        &b64.decode(p["device"]["signature"].as_str().unwrap())
                            .unwrap(),
                    )
                    .unwrap();
                    let payload = format!(
                        "v3|{}|cli|operator|operator|operator.read,operator.write,operator.approvals|12345||nonce-1|{}|",
                        p["device"]["id"].as_str().unwrap(),
                        std::env::consts::OS
                    );
                    VerifyingKey::from_bytes(&pubkey)
                        .unwrap()
                        .verify(payload.as_bytes(), &sig)
                        .unwrap();
                    json!({"type":"hello-ok","auth":{"scopes":["operator.read","operator.write","operator.approvals"]}})
                }
                "agent" => {
                    for (seq, stream, data) in [
                        (1, "assistant", json!({"text":"hello"})),
                        (2, "lifecycle", json!({"phase":"end"})),
                    ] {
                        ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"type":"event","event":"agent","seq":seq,"payload":{"runId":"run-1","stream":stream,"data":data}}).to_string())).await.unwrap();
                    }
                    json!({"runId":"run-1"})
                }
                _ => panic!("unexpected RPC"),
            };
            ws.send(tokio_tungstenite::tungstenite::Message::Text(
                json!({"type":"res","id":r["id"],"ok":true,"payload":result}).to_string(),
            ))
            .await
            .unwrap();
        }
    });
    let mut c = config("openclaw");
    c.endpoint = Some(format!("ws://{addr}"));
    c.device_key_env = Some(seed_env.clone());
    let mut s = EngineSession::connect(c, d.path(), None).await.unwrap();
    s.start("hi").await.unwrap();
    let mut kinds = Vec::new();
    while s.running() {
        for e in tokio::time::timeout(std::time::Duration::from_secs(5), s.next())
            .await
            .unwrap()
            .unwrap()
        {
            kinds.push(e.kind);
        }
    }
    assert_eq!(
        kinds,
        vec![EventKind::AssistantSnapshot, EventKind::Finished]
    );
    s.close();
    task.abort();
}

#[test]
fn unknown_events_preserved_and_credentials_redacted() {
    let mut n = Normalizer::new(EngineKind::Dsh, "s".into(), None, None);
    let events=n.apply(&json!({"method":"session.event","params":{"sessionId":"s","event":{"type":"custom/plugin-event","data":{"token":"secret","nested":{"api_key":"secret"},"payload":"keep me"}}}}));
    assert_eq!(events[0].0, EventKind::Unknown);
    assert!(events[0].1.to_string().contains("keep me"));
    assert!(!events[0].1.to_string().contains("secret"));
}
#[tokio::test]
async fn dsh_does_not_fake_cross_process_resume() {
    let d = tempfile::tempdir().unwrap();
    let c = config("dsh");
    let result = EngineSession::connect(c, d.path(), Some("previous-session")).await;
    assert!(matches!(
        result,
        Err(poem_agent_bridge::Error::Unsupported(_))
    ));
    assert!(!d.path().join("previous-session.events.jsonl").exists());
}
#[test]
fn gateway_approval_cannot_cross_run() {
    let mut n = Normalizer::new(
        EngineKind::Openclaw,
        "same-session".into(),
        Some("current".into()),
        None,
    );
    let wire = json!({"type":"event","event":"exec.approval.requested","payload":{"id":"approval","request":{"sessionKey":"same-session","runId":"other"}}});
    assert!(n.apply(&wire).is_empty());
}

#[test]
fn integrated_migration_preserves_launcher_and_does_not_copy_executable() {
    let temp = tempfile::tempdir().unwrap();
    let destination = temp.path().join("plugin with spaces");
    poem_agent_bridge::migration::generate_with_launcher(
        EngineKind::Codex,
        &destination,
        temp.path(),
        &["--engine-host".into()],
    )
    .unwrap();
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(destination.join("mcp.json")).unwrap()).unwrap();
    let server = &manifest["mcpServers"]["agent"];
    assert_eq!(
        server["args"],
        json!([
            "--engine-host",
            "serve",
            "--config",
            "${PLUGIN_ROOT}/engine.json"
        ])
    );
    assert_eq!(
        Path::new(server["command"].as_str().unwrap()),
        std::env::current_exe().unwrap()
    );
    assert!(!destination.join("bin").exists());
}

#[tokio::test]
#[ignore = "Agent bridge temporarily disabled pending controlled network isolation"]
async fn embedded_host_serves_mcp_without_child_executable() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().to_path_buf();
    let configuration = config("codex");
    let (mut input, server_input) = tokio::io::duplex(4096);
    let (server_output, output) = tokio::io::duplex(4096);
    let server = tokio::spawn(async move {
        poem_agent_bridge::host::serve_with_io(
            configuration,
            directory,
            server_input,
            server_output,
        )
        .await
        .map_err(|error| error.to_string())
    });
    input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
        .await
        .unwrap();
    let mut lines = BufReader::new(output).lines();
    let response = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let response: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["id"], 1);
    assert!(response["result"]["capabilities"]["tools"].is_object());
    input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n")
        .await
        .unwrap();
    let response = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let response: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["result"]["tools"].as_array().unwrap().len(), 3);
    drop(input);
    tokio::time::timeout(std::time::Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
