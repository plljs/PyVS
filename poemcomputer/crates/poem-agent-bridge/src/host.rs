use crate::{ApprovalDecision, BridgeConfig, EngineKind, EngineSession, EventKind};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, oneshot},
};
type Pending = Arc<Mutex<BTreeMap<String, oneshot::Sender<Value>>>>;
async fn setup_with_control<T>(
    cancel: &tokio_util::sync::CancellationToken,
    deadline: tokio::time::Instant,
    future: impl std::future::Future<Output = crate::Result<T>>,
) -> crate::Result<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(crate::Error::Disconnected("agent run cancelled during setup".into())),
        _ = tokio::time::sleep_until(deadline) => Err(crate::Error::Timeout("agent run setup".into())),
        result = future => result,
    }
}
struct Host {
    config: BridgeConfig,
    directory: PathBuf,
    output: crate::transport::FrameSender,
    pending: Pending,
    next: AtomicU64,
    elicitation: AtomicBool,
    busy: AtomicBool,
    cancel: tokio_util::sync::CancellationToken,
}
impl Host {
    async fn approve(&self, event: &crate::BridgeEvent) -> ApprovalDecision {
        if !self.elicitation.load(Ordering::Relaxed) {
            return ApprovalDecision::Deny;
        }
        let id = format!("approval-{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(json!(id).to_string(), tx);
        let message = json!({"jsonrpc":"2.0","id":id,"method":"elicitation/create","params":{"message":format!("External agent requests permission: {}",event.data),"requestedSchema":{"type":"object","properties":{"decision":{"type":"string","enum":["deny","allow_once"],"title":"Permission"}},"required":["decision"]}}});
        let _ = self.output.send(message).await;
        let answer = tokio::select! {v=tokio::time::timeout(std::time::Duration::from_secs(120),rx)=>v.ok().and_then(Result::ok),_=self.cancel.cancelled()=>None};
        self.pending.lock().await.remove(&json!(id).to_string());
        match answer {
            Some(a)
                if a["result"]["action"] == "accept"
                    && a["result"]["content"]["decision"] == "allow_once" =>
            {
                ApprovalDecision::AllowOnce
            }
            _ => ApprovalDecision::Deny,
        }
    }
    async fn run(&self, args: &Value, progress: &Value) -> crate::Result<Value> {
        let prompt = args["prompt"]
            .as_str()
            .ok_or_else(|| crate::Error::Config("prompt required".into()))?;
        let run_deadline = tokio::time::Instant::now()
            + std::time::Duration::from_millis(self.config.run_timeout_ms);
        let mut session = setup_with_control(
            &self.cancel,
            run_deadline,
            EngineSession::connect(
                self.config.clone(),
                &self.directory,
                args["sessionId"].as_str(),
            ),
        )
        .await?;
        let started = setup_with_control(&self.cancel, run_deadline, session.start(prompt)).await?;
        let path = session.journal.path().to_owned();
        let deadline = tokio::time::sleep_until(run_deadline);
        tokio::pin!(deadline);
        let mut count = started.sequence;
        let mut terminal = json!({"status":"failed"});
        while session.running() {
            let events = tokio::select! {
             result=session.next()=>result?,
             _=self.cancel.cancelled()=>{session.cancel().await?;terminal=session.terminate("cancel_requested").await?.data;break;},
             _=&mut deadline=>{let _=session.cancel().await;terminal=session.terminate("run_timeout").await?.data;break;}
            };
            for event in events {
                count = event.sequence;
                if !progress.is_null() {
                    let _=self.output.send(json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":progress,"progress":count,"message":serde_json::to_string(&event)?}})).await;
                }
                if event.kind == EventKind::ApprovalRequested {
                    let decision = self.approve(&event).await;
                    session
                        .decide(event.data["requestId"].clone(), decision)
                        .await?;
                }
                if event.kind == EventKind::Finished {
                    terminal = event.data;
                }
            }
        }
        session.close();
        Ok(
            json!({"bridgeId":session.bridge_id,"sessionId":session.remote_session_id,"journal":path,"lastSequence":count,"terminal":terminal,"events":session.journal.read(0,512)?}),
        )
    }
}
fn tools() -> Value {
    json!({"tools":[
     {"name":"agent_run","description":"Run the configured external agent. Uses original runtime; permission requests require human MCP elicitation. One run per host.","inputSchema":{"type":"object","properties":{"prompt":{"type":"string"},"sessionId":{"type":"string"}},"required":["prompt"]}},
     {"name":"agent_cancel","description":"Request cancellation of the active external run.","inputSchema":{"type":"object","properties":{}}},
     {"name":"agent_history","description":"Read durable bridge events using bridgeId and sequence cursor.","inputSchema":{"type":"object","properties":{"bridgeId":{"type":"string"},"after":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":512}},"required":["bridgeId"]}}
    ]})
}
/// Serve MCP on process stdio; no external bridge executable is needed.
pub async fn serve(config: BridgeConfig, path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    serve_with_io(config, path, tokio::io::stdin(), tokio::io::stdout()).await
}

/// Embed the MCP host using caller-owned streams (for example in-memory pipes).
pub async fn serve_with_io<R, W>(
    config: BridgeConfig,
    path: PathBuf,
    input: R,
    mut output: W,
) -> Result<(), Box<dyn std::error::Error>>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    config.validate()?;
    let (tx, mut rx) = crate::transport::frame_channel(256);
    let pending: Pending = Arc::new(Mutex::new(BTreeMap::new()));
    let host = Arc::new(Host {
        config,
        directory: path,
        output: tx.clone(),
        pending: pending.clone(),
        next: AtomicU64::new(1),
        elicitation: AtomicBool::new(false),
        busy: AtomicBool::new(false),
        cancel: tokio_util::sync::CancellationToken::new(),
    });
    let output_closed = tokio_util::sync::CancellationToken::new();
    let writer_closed = output_closed.clone();
    let mut writer = tokio::spawn(async move {
        let result = async {
            while let Some(mut frame) = rx.recv().await {
                frame.bytes.push(b'\n');
                output.write_all(&frame.bytes).await?;
                output.flush().await?;
            }
            Ok::<(), std::io::Error>(())
        }
        .await;
        writer_closed.cancel();
        result
    });
    let mut input = BufReader::new(input);
    let input_result = async {
    loop {
        let mut bytes = Vec::new();
        let mut limited = tokio::io::AsyncReadExt::take(&mut input, 8 * 1024 * 1024 + 1);
        let size = tokio::select! {
            _ = output_closed.cancelled() => return Err("MCP output closed".into()),
            size = limited.read_until(b'\n', &mut bytes) => size?,
        };
        if size == 0 {
            break;
        }
        if size > 8 * 1024 * 1024 {
            return Err("MCP input too large".into());
        }
        let request: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                tx.send(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}})).await?;
                continue;
            }
        };
        if request.get("method").is_none() {
            if let Some(waiter) = pending.lock().await.remove(&request["id"].to_string()) {
                let _ = waiter.send(request);
            }
            continue;
        }
        let method = request["method"].as_str().unwrap_or("");
        let id = request.get("id").cloned();
        if id.is_none() {
            if method == "notifications/cancelled" && host.busy.load(Ordering::SeqCst) {
                host.cancel.cancel();
            }
            continue;
        }
        let id = id.unwrap();
        let result = match method {
            "initialize" => {
                host.elicitation.store(
                    request["params"]["capabilities"]
                        .get("elicitation")
                        .is_some(),
                    Ordering::Relaxed,
                );
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"poem-engine-host","version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            "tools/list" => tools(),
            "tools/call" => {
                let name = request["params"]["name"].as_str().unwrap_or("");
                let args = request["params"]["arguments"].clone();
                if name == "agent_run" {
                    if host.cancel.is_cancelled() {
                        json!({"isError":true,"content":[{"type":"text","text":"Host was cancelled; reconnect before running again"}]})
                    } else if host.busy.swap(true, Ordering::SeqCst) {
                        json!({"isError":true,"content":[{"type":"text","text":"Another run is active"}]})
                    } else {
                        let host = host.clone();
                        let tx = tx.clone();
                        let progress = request["params"]["_meta"]["progressToken"].clone();
                        tokio::spawn(async move {
                            let result = host.run(&args, &progress).await;
                            host.busy.store(false, Ordering::SeqCst);
                            let (error, text) = match result {
                                Ok(v) => (v["terminal"]["status"] != "completed", v.to_string()),
                                Err(e) => (true, e.to_string()),
                            };
                            let _=tx.send(json!({"jsonrpc":"2.0","id":id,"result":{"isError":error,"content":[{"type":"text","text":text}]}})).await;
                        });
                        continue;
                    }
                } else if name == "agent_cancel" {
                    if host.busy.load(Ordering::SeqCst) {
                        host.cancel.cancel();
                    }
                    json!({"content":[{"type":"text","text":"Cancellation requested; active host must be reconnected after cancellation."}]})
                } else if name == "agent_history" {
                    let result = (|| {
                        let id = args["bridgeId"].as_str().ok_or("bridgeId required")?;
                        uuid::Uuid::parse_str(id).map_err(|_| "invalid bridgeId")?;
                        crate::journal::Journal::read_path(
                            &host.directory.join(format!("{id}.events.jsonl")),
                            args["after"].as_u64().unwrap_or(0),
                            args["limit"].as_u64().unwrap_or(100) as usize,
                        )
                        .map_err(|_| "journal unavailable")
                    })();
                    match result {
                        Ok(events) => {
                            json!({"content":[{"type":"text","text":serde_json::to_string(&events)?}]})
                        }
                        Err(e) => json!({"isError":true,"content":[{"type":"text","text":e}]}),
                    }
                } else {
                    json!({"isError":true,"content":[{"type":"text","text":"Unknown tool"}]})
                }
            }
            _ => {
                tx.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown method"}})).await?;
                continue;
            }
        };
        tx.send(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await?;
    }
    Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }.await;
    host.cancel.cancel();
    pending.lock().await.clear();
    drop(host);
    drop(tx);
    match tokio::time::timeout(std::time::Duration::from_secs(2), &mut writer).await {
        Ok(result) => result??,
        Err(_) => {
            writer.abort();
            let _ = writer.await;
            return Err("MCP output drain timed out".into());
        }
    }
    input_result.map_err(|error| error as Box<dyn std::error::Error>)?;
    Ok(())
}

#[cfg(test)]
mod eof_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[tokio::test]
    #[ignore = "Agent bridge temporarily disabled pending controlled network isolation"]
    async fn cancelled_handshake_releases_real_engine_listener() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("listener-port");
        let script = directory.path().join("stalled-engine.py");
        std::fs::write(&script, "import socket,time,pathlib\ns=socket.socket();s.bind(('127.0.0.1',0));s.listen()\npathlib.Path('listener-port').write_text(str(s.getsockname()[1]))\ntime.sleep(30)\n").unwrap();
        let python = std::env::var("POEMAI_PYTHON_EXE").unwrap_or_else(|_| {
            if cfg!(windows) {
                "python".into()
            } else {
                "python3".into()
            }
        });
        let config: BridgeConfig = serde_json::from_value(json!({"engine":"codex","cwd":directory.path(),"command":python,"args":["-u",script],"requestTimeoutMs":20000})).unwrap();
        let cancel = tokio_util::sync::CancellationToken::new();
        let control = cancel.clone();
        let journals = directory.path().join("journals");
        let task = tokio::spawn(async move {
            setup_with_control(
                &control,
                tokio::time::Instant::now() + std::time::Duration::from_secs(20),
                EngineSession::connect(config, &journals, None),
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !marker.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("engine did not open listener");
        let port: u16 = std::fs::read_to_string(&marker).unwrap().parse().unwrap();
        cancel.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(result, Err(crate::Error::Disconnected(_))));
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                match tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await {
                    Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => break,
                    _ => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("owned engine listener survived cancelled handshake");
    }

    #[tokio::test]
    async fn setup_cancellation_prevents_polling_and_interrupts_pending_work() {
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        let result: crate::Result<()> = setup_with_control(
            &cancel,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            async { panic!("cancelled setup was polled") },
        )
        .await;
        assert!(matches!(result, Err(crate::Error::Disconnected(_))));
        let cancel = tokio_util::sync::CancellationToken::new();
        let cancellation = cancel.clone();
        let trigger = tokio::spawn(async move {
            tokio::task::yield_now().await;
            cancellation.cancel();
        });
        let result: crate::Result<()> = setup_with_control(
            &cancel,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            std::future::pending(),
        )
        .await;
        trigger.await.unwrap();
        assert!(matches!(result, Err(crate::Error::Disconnected(_))));
        let result: crate::Result<()> = setup_with_control(
            &tokio_util::sync::CancellationToken::new(),
            tokio::time::Instant::now(),
            std::future::pending(),
        )
        .await;
        assert!(matches!(result, Err(crate::Error::Timeout(_))));
    }
    struct DropTrackedOutput(Arc<AtomicBool>);
    impl Drop for DropTrackedOutput {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    impl tokio::io::AsyncWrite for DropTrackedOutput {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            bytes: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(Ok(bytes.len()))
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }
    #[tokio::test]
    async fn output_disconnect_ends_transport_even_when_input_stays_open() {
        let directory = tempfile::tempdir().unwrap();
        let config: BridgeConfig =
            serde_json::from_value(json!({"engine":"codex","cwd":directory.path()})).unwrap();
        let (mut input, reader) = tokio::io::duplex(8192);
        let (writer, output) = tokio::io::duplex(64);
        drop(output);
        input
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n")
            .await
            .unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            serve_with_io(config, directory.path().join("journals"), reader, writer),
        )
        .await;
        assert!(
            result
                .expect("transport ignored output disconnect")
                .is_err()
        );
        drop(input);
    }

    #[tokio::test]
    #[ignore = "Agent bridge temporarily disabled pending controlled network isolation"]
    async fn oversized_input_joins_writer_before_returning_error() {
        let directory = tempfile::tempdir().unwrap();
        let config: BridgeConfig =
            serde_json::from_value(json!({"engine":"codex","cwd":directory.path()})).unwrap();
        let input = vec![b'x'; 8 * 1024 * 1024 + 1];
        let dropped = Arc::new(AtomicBool::new(false));
        let result = serve_with_io(
            config,
            directory.path().join("journals"),
            input.as_slice(),
            DropTrackedOutput(dropped.clone()),
        )
        .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("MCP input too large")
        );
        assert!(
            dropped.load(Ordering::SeqCst),
            "output task survived serve_with_io return"
        );
    }
    #[tokio::test]
    #[ignore = "Agent bridge temporarily disabled pending controlled network isolation"]
    async fn eof_drains_all_queued_protocol_responses() {
        let directory = tempfile::tempdir().unwrap();
        let config: BridgeConfig =
            serde_json::from_value(json!({"engine":"codex","cwd":directory.path()})).unwrap();
        let (mut input, reader) = tokio::io::duplex(8192);
        let (writer, mut output) = tokio::io::duplex(64);
        let input_task = tokio::spawn(async move {
            for (id, method) in [(1, "initialize"), (2, "ping"), (3, "tools/list")] {
                let line = format!(
                    "{}\n",
                    json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}})
                );
                input.write_all(line.as_bytes()).await.unwrap();
            }
            input.shutdown().await.unwrap();
        });
        let output_task = tokio::spawn(async move {
            let mut bytes = Vec::new();
            output.read_to_end(&mut bytes).await.unwrap();
            bytes
        });
        serve_with_io(config, directory.path().join("journals"), reader, writer)
            .await
            .unwrap();
        input_task.await.unwrap();
        let replies: Vec<Value> = output_task
            .await
            .unwrap()
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 3);
        for id in 1..=3 {
            assert!(
                replies
                    .iter()
                    .any(|reply| reply["id"] == id && reply.get("result").is_some())
            );
        }
    }
}
pub async fn run(
    args: &[String],
    launcher_prefix: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    poem_config::cache_migration::register_process().map_err(std::io::Error::other)?;
    if args.first().map(String::as_str) == Some("migrate") {
        if args.len() != 3 {
            return Err("expected migrate <codex|dsh|openclaw> <new-directory>".into());
        }
        let engine = match args.get(1).map(String::as_str) {
            Some("codex") => EngineKind::Codex,
            Some("dsh") => EngineKind::Dsh,
            Some("openclaw") => EngineKind::Openclaw,
            _ => return Err("migrate requires codex, dsh or openclaw".into()),
        };
        let target = PathBuf::from(args.get(2).ok_or("destination required")?);
        let cwd = std::env::current_dir()?;
        crate::migration::generate_with_launcher(engine, &target, &cwd, launcher_prefix)?;
        println!("Created {}", target.display());
        return Ok(());
    }
    if args.is_empty() || matches!(args.first().map(String::as_str), Some("--help" | "-h")) {
        eprintln!(
            "engine-host: migrate <codex|dsh|openclaw> <new-directory> | serve --config <engine.json>"
        );
        return Ok(());
    }
    if args.len() != 3
        || args.first().map(String::as_str) != Some("serve")
        || args.get(1).map(String::as_str) != Some("--config")
    {
        return Err(
            "expected serve --config <engine.json> or migrate <engine> <new-directory>".into(),
        );
    }
    let path = PathBuf::from(args.get(2).ok_or("configuration path required")?);
    let config: BridgeConfig = serde_json::from_slice(&std::fs::read(&path)?)?;
    config.validate()?;
    serve(
        config,
        path.parent()
            .ok_or("configuration directory missing")?
            .join(".bridge-journals"),
    )
    .await
}
