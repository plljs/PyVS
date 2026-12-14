use crate::{BridgeConfig, EngineKind, Error, Result};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, broadcast, mpsc, oneshot},
};
use tokio_util::sync::CancellationToken;

const FRAME_LIMIT: usize = 8 * 1024 * 1024;
const QUEUE_BYTE_LIMIT: usize = 16 * 1024 * 1024;
pub(crate) struct QueuedFrame {
    pub bytes: Vec<u8>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}
#[derive(Clone)]
pub(crate) struct FrameSender {
    sender: mpsc::Sender<QueuedFrame>,
    budget: Arc<tokio::sync::Semaphore>,
}
pub(crate) fn frame_channel(capacity: usize) -> (FrameSender, mpsc::Receiver<QueuedFrame>) {
    let (sender, receiver) = mpsc::channel(capacity);
    (
        FrameSender {
            sender,
            budget: Arc::new(tokio::sync::Semaphore::new(QUEUE_BYTE_LIMIT)),
        },
        receiver,
    )
}
impl FrameSender {
    pub(crate) async fn send(&self, value: Value) -> Result<()> {
        // Reserve before encoding, then retain only the encoded wire size.
        let mut permit = tokio::select! {
            _=self.sender.closed()=>return Err(Error::Disconnected("writer closed".into())),
            permit=self.budget.clone().acquire_many_owned(FRAME_LIMIT as u32)=>permit.map_err(|_|Error::Disconnected("writer budget closed".into()))?,
        };
        let bytes = encode_message(&value)?;
        drop(permit.split(FRAME_LIMIT - bytes.len() - 1));
        self.sender
            .send(QueuedFrame {
                bytes,
                _permit: permit,
            })
            .await
            .map_err(|_| Error::Disconnected("writer closed".into()))
    }
}
pub(crate) fn encode_message(value: &Value) -> Result<Vec<u8>> {
    struct Frame(Vec<u8>);
    impl std::io::Write for Frame {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            // Reserve the newline used by stdio framing.
            if bytes.len() > (FRAME_LIMIT - 1).saturating_sub(self.0.len()) {
                return Err(std::io::Error::other("outbound frame too large"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut frame = Frame(Vec::new());
    serde_json::to_writer(&mut frame, value).map_err(|error| Error::Protocol(error.to_string()))?;
    Ok(frame.0)
}
type Pending = Arc<Mutex<BTreeMap<String, oneshot::Sender<Result<Value>>>>>;
struct Inner {
    sender: FrameSender,
    pending: Pending,
    stop: CancellationToken,
    done: CancellationToken,
    next: AtomicU64,
    gateway: bool,
    timeout: Duration,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
#[derive(Clone)]
pub struct WirePeer(Arc<Inner>);

async fn frame(
    reader: &mut (impl AsyncBufRead + Unpin),
    bytes: &mut Vec<u8>,
) -> Result<Option<Value>> {
    let remaining = FRAME_LIMIT + 1 - bytes.len();
    let n = reader
        .take(remaining as u64)
        .read_until(b'\n', bytes)
        .await?;
    if n == 0 {
        return Ok(None);
    }
    if bytes.len() > FRAME_LIMIT {
        return Err(Error::Protocol("external frame exceeds 8 MiB".into()));
    }
    let value = serde_json::from_slice(bytes)?;
    bytes.clear();
    Ok(Some(value))
}
async fn dispatch(
    value: Value,
    gateway: bool,
    pending: &Pending,
    events: &broadcast::Sender<Value>,
) -> Result<()> {
    let response = if gateway {
        value["type"] == "res"
    } else {
        value.get("id").is_some() && value.get("method").is_none()
    };
    if response {
        let key = value
            .get("id")
            .ok_or_else(|| Error::Protocol("response has no id".into()))?
            .to_string();
        if let Some(reply) = pending.lock().await.remove(&key) {
            let result = if gateway {
                if value["ok"] == true {
                    Ok(value["payload"].clone())
                } else {
                    Err(Error::Remote(value["error"].clone()))
                }
            } else if value.get("error").is_some() {
                Err(Error::Remote(value["error"].clone()))
            } else if let Some(result) = value.get("result") {
                Ok(result.clone())
            } else {
                Err(Error::Protocol(
                    "response has neither result nor error".into(),
                ))
            };
            let _ = reply.send(result);
        }
    } else {
        let _ = events.send(value);
    }
    Ok(())
}
async fn closed(pending: &Pending, events: &broadcast::Sender<Value>, reason: String) {
    for (_, reply) in std::mem::take(&mut *pending.lock().await) {
        let _ = reply.send(Err(Error::Disconnected(reason.clone())));
    }
    let _ = events.send(json!({"method":"__bridge/closed","params":{"reason":reason}}));
}
impl WirePeer {
    pub async fn connect(config: &BridgeConfig) -> Result<(Self, broadcast::Receiver<Value>)> {
        config.validate()?;
        let (tx, mut rx) = frame_channel(128);
        let (events, event_rx) = broadcast::channel(1024);
        let pending: Pending = Arc::new(Mutex::new(BTreeMap::new()));
        let stop = CancellationToken::new();
        let done = CancellationToken::new();
        let gateway = config.engine == EngineKind::Openclaw;
        let peer = Self(Arc::new(Inner {
            sender: tx,
            pending: pending.clone(),
            stop: stop.clone(),
            done: done.clone(),
            next: AtomicU64::new(1),
            gateway,
            timeout: Duration::from_millis(config.request_timeout_ms),
        }));
        if gateway {
            let options = tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
                max_message_size: Some(FRAME_LIMIT),
                max_frame_size: Some(FRAME_LIMIT),
                ..Default::default()
            };
            let (mut socket, _) = tokio::time::timeout(
                peer.0.timeout,
                tokio_tungstenite::connect_async_with_config(
                    config.endpoint.as_deref().unwrap(),
                    Some(options),
                    false,
                ),
            )
            .await
            .map_err(|_| Error::Timeout("Gateway connection".into()))?
            .map_err(|e| Error::Disconnected(e.to_string()))?;
            tokio::spawn(async move {
                let outcome:Result<()>=async {
                    loop {tokio::select! {
                        _=stop.cancelled()=>{let _=socket.close(None).await;break;},
                        message=rx.recv()=>{match message {Some(frame)=>{let QueuedFrame {bytes,_permit}=frame;let text=String::from_utf8(bytes).map_err(|error|Error::Protocol(error.to_string()))?;socket.send(tokio_tungstenite::tungstenite::Message::Text(text)).await.map_err(|e|Error::Disconnected(e.to_string()))?;drop(_permit);},None=>break}},
                        message=socket.next()=>{match message {
                            Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text)))=>dispatch(serde_json::from_str(&text)?,true,&pending,&events).await?,
                            Some(Ok(tokio_tungstenite::tungstenite::Message::Ping(bytes)))=>socket.send(tokio_tungstenite::tungstenite::Message::Pong(bytes)).await.map_err(|e|Error::Disconnected(e.to_string()))?,
                            Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))|None=>break,
                            Some(Err(e))=>return Err(Error::Disconnected(e.to_string())),_=>{}
                        }}
                    }} Ok(())
                }.await;
                closed(
                    &pending,
                    &events,
                    outcome
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "Gateway closed".into()),
                )
                .await;
                done.cancel();
            });
        } else {
            let mut command = config.executable();
            if matches!(command.as_str(), "node" | "node.exe") {
                command = std::env::var("POEMAI_NODE_EXE").unwrap_or(command);
            }
            if matches!(command.as_str(), "python" | "python.exe" | "python3") {
                command = std::env::var("POEMAI_PYTHON_EXE").unwrap_or(command);
            }
            let mut cmd = tokio::process::Command::new(command);
            cmd.args(config.arguments())
                .current_dir(&config.cwd)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            #[cfg(windows)]
            let (mut child, process_job) =
                poem_sandbox::windows_stdio_job::spawn_tokio_in_job(&mut cmd)
                    .map_err(Error::Disconnected)?;
            #[cfg(not(windows))]
            let mut child = cmd.spawn()?;
            let mut writer = child.stdin.take().unwrap();
            let mut reader = BufReader::new(child.stdout.take().unwrap());
            let mut line_buffer = Vec::new();
            let mut stderr = child.stderr.take().unwrap();
            let drain = tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                while let Ok(n) = stderr.read(&mut buffer).await {
                    if n == 0 {
                        break;
                    }
                }
            });
            tokio::spawn(async move {
                #[cfg(windows)]
                let _process_job = process_job;
                let outcome:Result<()>=async {
                    loop {tokio::select! {
                        _=stop.cancelled()=>break,
                        value=frame(&mut reader,&mut line_buffer)=>{match value? {Some(value)=>dispatch(value,false,&pending,&events).await?,None=>break}},
                        message=rx.recv()=>{match message {Some(mut frame)=>{frame.bytes.push(b'\n');writer.write_all(&frame.bytes).await?;writer.flush().await?;},None=>break}}
                    }} Ok(())
                }.await;
                drop(writer);
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                drain.abort();
                closed(
                    &pending,
                    &events,
                    outcome
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "owned process exited".into()),
                )
                .await;
                done.cancel();
            });
        }
        Ok((peer, event_rx))
    }
    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = format!("poem-{}", self.0.next.fetch_add(1, Ordering::Relaxed));
        let id_value = Value::String(id);
        let key = id_value.to_string();
        let (tx, rx) = oneshot::channel();
        self.0.pending.lock().await.insert(key.clone(), tx);
        let value = if self.0.gateway {
            json!({"type":"req","id":id_value,"method":method,"params":params})
        } else {
            json!({"jsonrpc":"2.0","id":id_value,"method":method,"params":params})
        };
        let result = tokio::time::timeout(self.0.timeout, async {
            self.send(value).await?;
            rx.await
                .map_err(|_| Error::Disconnected("response channel closed".into()))?
        })
        .await
        .unwrap_or_else(|_| Err(Error::Timeout(method.into())));
        self.0.pending.lock().await.remove(&key);
        result
    }
    pub async fn send(&self, value: Value) -> Result<()> {
        if self.0.stop.is_cancelled() {
            return Err(Error::Disconnected("peer closed".into()));
        }
        self.0
            .sender
            .send(value)
            .await
            .map_err(|_| Error::Disconnected("writer closed".into()))
    }
    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
            .await
    }
    pub async fn reply(&self, id: Value, result: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await
    }
    pub async fn reject(&self, id: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported bridge request"}})).await
    }
    pub async fn close_and_wait(&self) -> Result<()> {
        self.close();
        tokio::time::timeout(Duration::from_secs(6), self.0.done.cancelled())
            .await
            .map_err(|_| Error::Timeout("transport shutdown".into()))?;
        Ok(())
    }
    pub fn close(&self) {
        self.0.stop.cancel();
    }
}

#[cfg(test)]
mod encoding_tests {
    use super::*;
    #[tokio::test]
    async fn all_bridge_engines_are_disabled_before_connect_or_spawn() {
        let directory = tempfile::tempdir().unwrap();
        for engine in ["codex", "dsh", "openclaw"] {
            let config: BridgeConfig = serde_json::from_value(json!({
                "engine":engine,"cwd":directory.path(),"model":"fixture","provider":"fixture",
                "endpoint":if engine == "openclaw" { Some("ws://127.0.0.1:1") } else { None },
                "deviceKeyEnv":"MUST_NOT_READ_BRIDGE_SECRET",
                "command":"must-not-spawn-bridge.exe",
            }))
            .unwrap();
            let error = WirePeer::connect(&config)
                .await
                .err()
                .expect("bridge must remain disabled");
            assert!(
                error.to_string().contains("temporarily disabled"),
                "{error}"
            );
        }
        let config: BridgeConfig =
            serde_json::from_value(json!({"engine":"codex","cwd":directory.path()})).unwrap();
        let error = crate::host::serve_with_io(
            config,
            directory.path().join("must-not-create"),
            tokio::io::empty(),
            tokio::io::sink(),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("temporarily disabled"));
        assert!(!directory.path().join("must-not-create").exists());
    }
    #[tokio::test]
    async fn queue_budget_remains_held_until_written_frame_is_dropped() {
        let (sender, mut receiver) = frame_channel(128);
        for _ in 0..2 {
            sender
                .send(Value::String("x".repeat(7 * 1024 * 1024)))
                .await
                .unwrap();
        }
        assert!(sender.budget.available_permits() < FRAME_LIMIT);
        let mut pending = Box::pin(sender.send(json!({"id":3})));
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut pending)
                .await
                .is_err()
        );
        let frame = receiver.recv().await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut pending)
                .await
                .is_err()
        );
        drop(frame);
        tokio::time::timeout(Duration::from_secs(1), pending)
            .await
            .unwrap()
            .unwrap();
        drop(receiver);
        assert_eq!(sender.budget.available_permits(), QUEUE_BYTE_LIMIT);
        assert!(sender.send(json!({"id":4})).await.is_err());
    }
    #[test]
    fn output_budget_counts_escaped_json_and_reserves_stdio_delimiter() {
        let exact = Value::String("x".repeat(FRAME_LIMIT - 3));
        assert_eq!(encode_message(&exact).unwrap().len() + 1, FRAME_LIMIT);
        assert!(encode_message(&Value::String("x".repeat(FRAME_LIMIT - 2))).is_err());
        assert!(encode_message(&Value::String("\0".repeat(2 * 1024 * 1024))).is_err());
        let normal = json!({"jsonrpc":"2.0","id":1,"result":{"text":"正常"}});
        assert_eq!(
            serde_json::from_slice::<Value>(&encode_message(&normal).unwrap()).unwrap(),
            normal
        );
    }
}
