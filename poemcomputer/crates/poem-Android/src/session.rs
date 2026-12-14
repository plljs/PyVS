//! `HappySession`：对外门面。把 HTTP、Socket.IO、游标、映射器、权限串起来。
//!
//! 连接模型：
//! - 电脑 → 手机的消息走 HTTP `POST /v3/sessions/:id/messages`（单发送任务，保序，失败退避重试）。
//! - 手机 → 电脑的消息走 socket 推送，序号不连续时回落到 HTTP 补取。
//! - socket 断开后指数退避重连；重连后重新注册 RPC、重发 agentState、补取消息。

use crate::credentials::Credentials;
use crate::cursor::{Cursor, Verdict, should_continue_fetch};
use crate::envelope::{Event, TurnStatus, new_id, wrap_with_target};
use crate::frames::{self, Frame};
use crate::http::Http;
use crate::mapper::{Mapper, Out};
use crate::permission::{AgentState, Decision, Pending, parse_reply};
use crate::{HappyError, crypto};
use futures_util::{SinkExt, StreamExt};
use poem_protocol::message::QueryEvent;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// 审批超时按拒绝处理。
pub const PERMISSION_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// 用户消息的内部编码：带目标会话时为 `前缀 + 会话id + \u{1f} + 正文`。
pub const TARGET_PREFIX: &str = "\u{1e}target:";

/// 拆出 [`TARGET_PREFIX`] 编码的目标会话；没有目标就原样返回。
pub fn split_target(msg: &str) -> (Option<&str>, &str) {
    match msg
        .strip_prefix(TARGET_PREFIX)
        .and_then(|r| r.split_once('\u{1f}'))
    {
        Some((id, text)) => (Some(id), text),
        None => (None, msg),
    }
}

/// 手机选的电脑供应商/模型的内部编码:`MODEL_PREFIX + {"profileId","model"} 的 JSON + \u{1f} + 正文`。
/// 顺序固定:先 [`TARGET_PREFIX`],再 `MODEL_PREFIX`,最后附件前缀(先拆 target,再拆 model,再拆附件)。
pub const MODEL_PREFIX: &str = "\u{1e}model:";

/// 手机为本条消息选定的电脑供应商配置与模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub profile_id: String,
    /// 空串 = 用该供应商配置里的默认模型。
    pub model: String,
    /// 手机上改过这个供应商(或是手机上自己加的)时,手机带来的覆盖:电脑照这个执行,不写回电脑的配置。
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub kind: Option<String>,
    /// Mobile per-message thinking-level override; never persisted to desktop settings.
    pub reasoning_effort: Option<String>,
}

impl ModelChoice {
    pub fn new(profile_id: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            profile_id: profile_id.into(),
            model: model.into(),
            base_url: None,
            api_key: None,
            kind: None,
            reasoning_effort: None,
        }
    }
}

/// 编码 [`ModelChoice`](没有选择则原样返回正文)。
pub fn encode_model(choice: Option<&ModelChoice>, text: &str) -> String {
    match choice.filter(|c| !c.profile_id.is_empty()) {
        // JSON 会转义控制字符,所以 \u{1f} 不会出现在 JSON 里。
        Some(c) => {
            let mut v = json!({"profileId": c.profile_id, "model": c.model});
            if let Some(x) = &c.base_url {
                v["baseUrl"] = json!(x);
            }
            if let Some(x) = &c.api_key {
                v["apiKey"] = json!(x);
            }
            if let Some(x) = &c.kind {
                v["kind"] = json!(x);
            }
            if let Some(x) = &c.reasoning_effort {
                v["reasoningEffort"] = json!(x);
            }
            format!("{MODEL_PREFIX}{v}\u{1f}{text}")
        }
        None => text.to_string(),
    }
}

/// 拆出 [`MODEL_PREFIX`] 编码的模型选择;没有或格式不对就原样返回。
/// 从 JSON(`meta.model` 或编码里的对象)取出模型选择;空字符串按没有处理。
fn choice_from(v: &Value, id: &str) -> ModelChoice {
    let opt = |k: &str| {
        v[k].as_str()
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_string)
    };
    ModelChoice {
        profile_id: id.to_string(),
        model: v["model"].as_str().unwrap_or("").to_string(),
        base_url: opt("baseUrl"),
        api_key: opt("apiKey"),
        kind: opt("kind"),
        reasoning_effort: opt("reasoningEffort"),
    }
}

pub fn split_model(msg: &str) -> (Option<ModelChoice>, &str) {
    let Some((js, text)) = msg
        .strip_prefix(MODEL_PREFIX)
        .and_then(|r| r.split_once('\u{1f}'))
    else {
        return (None, msg);
    };
    let Ok(v) = serde_json::from_str::<Value>(js) else {
        return (None, msg);
    };
    match v["profileId"].as_str().filter(|x| !x.is_empty()) {
        Some(id) => (Some(choice_from(&v, id)), text),
        None => (None, text),
    }
}

const KEEPALIVE: Duration = Duration::from_secs(2);

/// 诊断日志:追加写到 `<data_dir>/poem/happy/relay.log`(发布版没有控制台,否则看不到)。
pub fn relay_log(msg: &str) {
    use std::io::Write;
    eprintln!("[mobile-relay] {msg}");
    if let Some(dir) = dirs::data_dir().map(|d| d.join("poem").join("happy")) {
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("relay.log");
        if std::fs::metadata(&path)
            .map(|m| m.len() > 2_000_000)
            .unwrap_or(false)
        {
            let _ = std::fs::remove_file(&path);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{} {msg}", now_ms());
        }
    }
}

const MAX_BATCH: usize = 50;
const STATE_RETRIES: usize = 5;
const ACK_TIMEOUT: Duration = Duration::from_secs(15);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 会话元数据（App 据此显示会话）。`flavor` 固定 `poem`。
#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub path: String,
    pub host: String,
    pub home_dir: String,
    pub name: Option<String>,
    pub os: Option<String>,
    pub machine_id: Option<String>,
    /// 该会话是否提供电脑级 RPC（会话管理、提问回答等）；手机据此找到该打哪个会话。
    pub desktop: bool,
}

impl SessionMeta {
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "path": self.path, "host": self.host, "homeDir": self.home_dir,
            "happyHomeDir": self.home_dir, "happyLibDir": self.home_dir, "happyToolsDir": self.home_dir,
            "flavor": "poem", "version": env!("CARGO_PKG_VERSION"),
            "startedBy": "terminal", "lifecycleState": "running",
        });
        if self.desktop {
            v["desktop"] = json!(true);
        }
        for (k, o) in [
            ("name", &self.name),
            ("os", &self.os),
            ("machineId", &self.machine_id),
        ] {
            if let Some(s) = o {
                v[k] = json!(s);
            }
        }
        v
    }
}

/// 外部（GUI）注册的 RPC：方法名（不含会话前缀）与异步处理函数。
/// 处理函数收到解密后的参数，返回要加密回给手机的 JSON（失败时返回 `{"error": ...}`）。
pub type RpcFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send>>;
pub type RpcFn = Arc<dyn Fn(String, Value) -> RpcFuture + Send + Sync>;

#[derive(Clone)]
pub struct RpcExt {
    pub methods: Vec<String>,
    pub handler: RpcFn,
}

struct Core {
    mapper: Mapper,
    agent_state: AgentState,
    pending: Pending,
    cursor: Cursor,
    state_version: u64,
    /// 当前轮次属于电脑上的哪个会话；事件打包时附带，手机据此分流。
    target: Option<String>,
}

struct Inner {
    sid: String,
    token: String,
    key: [u8; 32],
    ws_url: String,
    http: Http,
    core: Mutex<Core>,
    state_lock: tokio::sync::Mutex<()>,
    fetch_lock: tokio::sync::Mutex<()>,
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    acks: Mutex<HashMap<u64, oneshot::Sender<Vec<Value>>>>,
    ack_counter: AtomicU64,
    user_tx: mpsc::Sender<String>,
    abort_tx: watch::Sender<u64>,
    /// 令牌被服务器拒绝(已撤销)后置 true;一旦为 true 不再重连。
    rejected_tx: watch::Sender<bool>,
    post_tx: mpsc::UnboundedSender<(String, String, Option<String>)>,
    closed: AtomicBool,
    thinking: AtomicBool,
    ext: Option<RpcExt>,
    /// 创建会话时所在的 tokio 运行时。提问/权限的登记可能发生在查询的工作线程里(没有运行时),
    /// 这时 `tokio::spawn` 会 panic,必须用这个句柄派发同步任务。
    rt: tokio::runtime::Handle,
}

/// 把 `http(s)://host` 转为 `ws(s)://host/v1/updates/?EIO=4&transport=websocket`。
pub fn ws_url(server: &str) -> Result<String, HappyError> {
    let mut u = url::Url::parse(server).map_err(|e| HappyError::Socket(e.to_string()))?;
    let scheme = match u.scheme() {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        s => return Err(HappyError::Socket(format!("不支持的协议: {s}"))),
    };
    u.set_scheme(scheme)
        .map_err(|_| HappyError::Socket("设置 scheme 失败".into()))?;
    u.set_path("/v1/updates/");
    u.set_query(Some("EIO=4&transport=websocket"));
    Ok(u.to_string())
}

impl Inner {
    fn enc_b64(&self, v: &Value) -> String {
        crypto::b64(&crypto::encrypt(&self.key, v))
    }

    fn dec_b64(&self, s: &str) -> Option<Value> {
        crypto::decrypt(&self.key, &crypto::unb64(s).ok()?)
    }

    fn send_raw(&self, s: String) -> bool {
        self.out
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|tx| tx.send(s).is_ok())
    }

    fn send_event(&self, name: &str, payload: &Value) -> bool {
        self.send_raw(frames::event(None, name, payload))
    }

    /// 发送需要应答的事件并等待 ack。
    async fn emit_ack(&self, name: &str, payload: &Value) -> Result<Value, HappyError> {
        let id = self.ack_counter.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.acks.lock().unwrap().insert(id, tx);
        if !self.send_raw(frames::event(Some(id), name, payload)) {
            self.acks.lock().unwrap().remove(&id);
            return Err(HappyError::Socket("socket 未连接".into()));
        }
        match tokio::time::timeout(ACK_TIMEOUT, rx).await {
            Ok(Ok(mut args)) if !args.is_empty() => Ok(args.remove(0)),
            _ => {
                self.acks.lock().unwrap().remove(&id);
                Err(HappyError::Socket(format!("{name} 等待应答失败")))
            }
        }
    }

    /// 把当前 agentState 同步到服务器（乐观并发：version-mismatch 时采用服务器版本并重试）。
    async fn sync_agent_state(&self) -> Result<(), HappyError> {
        let _g = self.state_lock.lock().await;
        for _ in 0..STATE_RETRIES {
            let (json, version) = {
                let c = self.core.lock().unwrap();
                (c.agent_state.to_json(), c.state_version)
            };
            let ans = self
                .emit_ack(
                    "update-state",
                    &json!({"sid": self.sid, "expectedVersion": version, "agentState": self.enc_b64(&json)}),
                )
                .await?;
            let server_version = ans["version"].as_u64();
            match ans["result"].as_str() {
                Some("success") => {
                    if let Some(v) = server_version {
                        self.core.lock().unwrap().state_version = v;
                    }
                    return Ok(());
                }
                Some("version-mismatch") => {
                    // 采用服务器版本后重试；handler（即当前内存状态）会被重新套用。
                    if let Some(v) = server_version {
                        let mut c = self.core.lock().unwrap();
                        if v > c.state_version {
                            c.state_version = v;
                        }
                    }
                }
                _ => return Err(HappyError::Socket("update-state 被服务器拒绝".into())),
            }
        }
        Err(HappyError::Socket("update-state 重试耗尽".into()))
    }

    fn queue_out(&self, outs: Vec<Out>) {
        let target = self.core.lock().unwrap().target.clone();
        self.queue_out_to(outs, target.as_deref());
    }

    fn queue_out_to(&self, outs: Vec<Out>, target: Option<&str>) {
        for o in outs {
            let msg = wrap_with_target(&o.event, &o.turn, now_ms(), target);
            let admin = admin_text_of(&o.event);
            let _ = self.post_tx.send((self.enc_b64(&msg), new_id(), admin));
        }
    }

    fn route_decrypted(&self, body: &Value) {
        if body["role"] == "user" && body["content"]["type"] == "text" {
            if let Some(t) = body["content"]["text"].as_str() {
                // 附件引用（可选）：编码在正文前，电脑端用 attachments::split_attachments 拆出。
                let t = &crate::attachments::encode_refs(
                    &crate::attachments::parse_refs(&body["content"]["attachments"]),
                    t,
                );
                // 手机选的电脑供应商/模型(可选):meta.model = {profileId, model}。
                let choice = body["meta"]["model"]["profileId"]
                    .as_str()
                    .filter(|x| !x.is_empty())
                    .map(|id| choice_from(&body["meta"]["model"], id));
                let t = &encode_model(choice.as_ref(), t);
                // 手机在 meta.target 里指明要在电脑上的哪个会话里说这句话；没有就是纯文本。
                let msg = match body["meta"]["target"].as_str().filter(|x| !x.is_empty()) {
                    Some(target) => format!("{TARGET_PREFIX}{target}\u{1f}{t}"),
                    None => t.to_string(),
                };
                if self.user_tx.try_send(msg).is_err() {
                    relay_log("用户消息队列已满或已关闭,消息被丢弃");
                }
            }
        }
        // 其余（权限结果等）走 RPC；未识别的忽略。
    }

    fn route_cipher(&self, c: &str) {
        match self.dec_b64(c) {
            Some(body) => {
                relay_log(&format!(
                    "收到消息 role={} type={}",
                    body["role"], body["content"]["type"]
                ));
                self.route_decrypted(&body)
            }
            None => relay_log("收到消息但解密失败(密钥不匹配?)"),
        }
    }

    async fn fetch_missing(self: &Arc<Self>) {
        let _g = self.fetch_lock.lock().await;
        loop {
            let after = self.core.lock().unwrap().cursor.last();
            let (msgs, more) = match self.http.get_messages(&self.sid, after, 100).await {
                Ok(r) => r,
                Err(e) => {
                    if crate::login::is_session_expired(&e) {
                        self.mark_rejected();
                    }
                    return;
                }
            };
            let mut max = after;
            for m in msgs {
                max = max.max(m.seq);
                let take = self.core.lock().unwrap().cursor.advance_if_newer(m.seq);
                if take {
                    if let Some(c) = &m.cipher {
                        self.route_cipher(c);
                    }
                }
            }
            if !should_continue_fetch(more, max, after) {
                return;
            }
        }
    }

    fn on_update(self: &Arc<Self>, data: &Value) {
        let body = &data["body"];
        relay_log(&format!(
            "update t={} seq={}",
            body["t"], body["message"]["seq"]
        ));
        if body["t"] != "new-message" {
            return;
        }
        let msg = &body["message"];
        let (Some(seq), Some("encrypted")) = (msg["seq"].as_u64(), msg["content"]["t"].as_str())
        else {
            let me = self.clone();
            tokio::spawn(async move { me.fetch_missing().await });
            return;
        };
        let verdict = self.core.lock().unwrap().cursor.on_push(seq);
        match verdict {
            Verdict::Accept => {
                if let Some(c) = msg["content"]["c"].as_str() {
                    self.route_cipher(c);
                }
            }
            Verdict::Stale => {}
            Verdict::Gap { .. } => {
                let me = self.clone();
                tokio::spawn(async move { me.fetch_missing().await });
            }
        }
    }

    /// 令牌被服务器拒绝:通知订阅者,socket_loop/post_loop 随后停止。
    fn mark_rejected(&self) {
        self.rejected_tx.send_replace(true);
    }

    fn is_rejected(&self) -> bool {
        *self.rejected_tx.borrow()
    }

    fn rpc_name(&self, m: &str) -> String {
        format!("{}:{m}", self.sid)
    }

    /// 处理手机发来的 RPC，返回加密后的应答。
    fn handle_rpc(self: &Arc<Self>, method: &str, params_b64: &str) -> String {
        let result = (|| -> Value {
            if method == self.rpc_name("permission") {
                let Some(params) = self.dec_b64(params_b64) else {
                    return json!({"error": "decrypt failed"});
                };
                let Some((id, d)) = parse_reply(&params) else {
                    return json!({"error": "bad params"});
                };
                let mut c = self.core.lock().unwrap();
                // 找不到 pending：静默（可能已被处理）。
                if c.pending.resolve(&id, d) {
                    c.agent_state.complete(&id, d, now_ms());
                    drop(c);
                    self.spawn_sync_state();
                }
                json!({"ok": true})
            } else if method == self.rpc_name("abort") {
                self.abort_all("Aborted by user");
                json!({"ok": true})
            } else {
                json!({"error": "Method not found"})
            }
        })();
        self.enc_b64(&result)
    }

    fn abort_all(self: &Arc<Self>, reason: &str) {
        {
            let mut c = self.core.lock().unwrap();
            c.pending.abort_all();
            c.agent_state.cancel_all(reason, now_ms());
        }
        self.abort_tx.send_modify(|n| *n += 1);
        self.spawn_sync_state();
    }

    fn spawn_sync_state(self: &Arc<Self>) {
        let me = self.clone();
        // 用保存的运行时句柄:任何线程(包括查询工作线程、GUI 命令线程)调用都安全。
        self.rt.spawn(async move {
            let _ = me.sync_agent_state().await;
        });
    }

    fn on_connected(self: &Arc<Self>) {
        for m in ["permission", "abort"] {
            self.send_event("rpc-register", &json!({"method": self.rpc_name(m)}));
        }
        if let Some(ext) = &self.ext {
            for m in &ext.methods {
                self.send_event("rpc-register", &json!({"method": self.rpc_name(m)}));
            }
        }
        let me = self.clone();
        tokio::spawn(async move {
            me.fetch_missing().await;
            let _ = me.sync_agent_state().await;
        });
    }

    /// 处理一帧；返回 false 表示应断开重连。
    fn on_frame(self: &Arc<Self>, f: Frame) -> bool {
        match f {
            Frame::Ping => {
                self.send_raw(frames::pong());
            }
            Frame::Connected(_) => {
                relay_log("socket 已连接");
                self.on_connected()
            }
            Frame::ConnectError(v) => {
                if frames::is_token_rejected(&v) {
                    self.mark_rejected();
                }
                return false;
            }
            Frame::Ack { id, args } => {
                if let Some(tx) = self.acks.lock().unwrap().remove(&id) {
                    let _ = tx.send(args);
                }
            }
            Frame::Event { ack_id, name, args } => match name.as_str() {
                "update" => {
                    if let Some(d) = args.first() {
                        self.on_update(d);
                    }
                }
                "rpc-request" => {
                    let d = args.first().cloned().unwrap_or(Value::Null);
                    let method = d["method"].as_str().unwrap_or("").to_string();
                    let params = d["params"].as_str().unwrap_or("").to_string();
                    let ext_name = self.ext.as_ref().and_then(|e| {
                        let short = method.strip_prefix(&format!("{}:", self.sid))?;
                        e.methods
                            .iter()
                            .any(|m| m == short)
                            .then(|| short.to_string())
                    });
                    if let Some(name) = ext_name {
                        // GUI 提供的方法可能要等很久（磁盘、模型），不能堵住收帧循环。
                        let me = self.clone();
                        tokio::spawn(async move {
                            let result = match me.dec_b64(&params) {
                                Some(p) => (me.ext.as_ref().unwrap().handler)(name, p).await,
                                None => json!({"error": "decrypt failed"}),
                            };
                            if let Some(id) = ack_id {
                                me.send_raw(frames::ack(id, &Value::String(me.enc_b64(&result))));
                            }
                        });
                    } else {
                        let reply = self.handle_rpc(&method, &params);
                        if let Some(id) = ack_id {
                            self.send_raw(frames::ack(id, &Value::String(reply)));
                        }
                    }
                }
                _ => {}
            },
            Frame::Open(_) | Frame::Pong => {}
        }
        true
    }

    async fn connect_once(self: &Arc<Self>) -> Result<(), HappyError> {
        let (ws, _) = tokio_tungstenite::connect_async(&self.ws_url)
            .await
            .map_err(|e| HappyError::Socket(e.to_string()))?;
        let (mut sink, mut stream) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        *self.out.lock().unwrap() = Some(tx);
        let mut idle = Duration::from_secs(45);
        let mut tick = tokio::time::interval(KEEPALIVE);
        let result = loop {
            tokio::select! {
                incoming = tokio::time::timeout(idle, stream.next()) => {
                    let Ok(item) = incoming else { break Err(HappyError::Socket("心跳超时".into())) };
                    match item {
                        Some(Ok(WsMessage::Text(t))) => match frames::decode(&t) {
                            Ok(f) => {
                                if let Frame::Open(v) = &f {
                                    let ms = v["pingInterval"].as_u64().unwrap_or(25000) + v["pingTimeout"].as_u64().unwrap_or(20000);
                                    idle = Duration::from_millis(ms + 5000);
                                    let auth = json!({"token": self.token, "clientType": "session-scoped",
                                        "sessionId": self.sid, "happyClient": crate::http::CLIENT_TAG});
                                    let _ = sink.send(WsMessage::Text(frames::connect(&auth))).await;
                                }
                                if !self.on_frame(f) {
                                    break Err(if self.is_rejected() { HappyError::TokenRejected } else { HappyError::Socket("服务器拒绝连接".into()) });
                                }
                            }
                            Err(_) => {} // 未知帧忽略
                        },
                        Some(Ok(WsMessage::Close(_))) | None => break Err(HappyError::Socket("连接关闭".into())),
                        Some(Ok(_)) => {}
                        Some(Err(e)) => break Err(HappyError::Socket(e.to_string())),
                    }
                }
                Some(s) = rx.recv() => {
                    if sink.send(WsMessage::Text(s)).await.is_err() { break Err(HappyError::Socket("发送失败".into())); }
                }
                _ = tick.tick() => {
                    let payload = json!({"sid": self.sid, "time": now_ms(),
                        "thinking": self.thinking.load(Ordering::Relaxed), "mode": "remote"});
                    let _ = sink.send(WsMessage::Text(frames::event(None, "session-alive", &payload))).await;
                }
            }
            if self.closed.load(Ordering::Relaxed) {
                break Ok(());
            }
        };
        *self.out.lock().unwrap() = None;
        self.acks.lock().unwrap().clear(); // 等待者收到 RecvError，上层重试
        relay_log(&format!(
            "socket 断开: {:?}",
            result.as_ref().err().map(|e| e.to_string())
        ));
        result
    }
}

async fn socket_loop(inner: Arc<Inner>) {
    let conn = inner.clone();
    reconnect_loop(&inner.closed, &inner.rejected_tx, move || {
        let conn = conn.clone();
        async move { conn.connect_once().await }
    })
    .await;
}

/// 重连状态机:令牌被拒(`TokenRejected` 或 `rejected` 已置位)立即停止并保持 `rejected=true`,
/// 其余错误指数退避后重连,直到 `closed`。
async fn reconnect_loop<F, Fut>(closed: &AtomicBool, rejected: &watch::Sender<bool>, mut connect: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<(), HappyError>>,
{
    let mut backoff = Duration::from_secs(1);
    while !closed.load(Ordering::Relaxed) {
        let started = std::time::Instant::now();
        let result = connect().await;
        if matches!(result, Err(HappyError::TokenRejected)) || *rejected.borrow() {
            rejected.send_replace(true);
            break;
        }
        if closed.load(Ordering::Relaxed) {
            break;
        }
        if started.elapsed() > Duration::from_secs(30) {
            backoff = Duration::from_secs(1);
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// 单发送任务：保序，失败退避重试，单批最多 50 条。
/// 给管理员看的文本副本：只带正文和服务提示，不带思考过程与工具输出。
fn admin_text_of(ev: &Event) -> Option<String> {
    match ev {
        Event::Text {
            text,
            thinking: false,
        } if !text.trim().is_empty() => Some(format!("[助手] {text}")),
        Event::Service { text } if !text.trim().is_empty() => Some(format!("[提示] {text}")),
        _ => None,
    }
}

async fn post_loop(
    inner: Arc<Inner>,
    mut rx: mpsc::UnboundedReceiver<(String, String, Option<String>)>,
) {
    while let Some(first) = rx.recv().await {
        if inner.is_rejected() {
            return;
        }
        let mut batch = vec![first];
        // Bound token batching latency without issuing one HTTP request per model delta.
        tokio::time::sleep(Duration::from_millis(25)).await;
        while batch.len() < MAX_BATCH {
            match rx.try_recv() {
                Ok(m) => batch.push(m),
                Err(_) => break,
            }
        }
        let mut delay = Duration::from_millis(500);
        while let Err(e) = inner.http.post_messages(&inner.sid, &batch).await {
            if crate::login::is_session_expired(&e) {
                inner.mark_rejected();
                return;
            }
            if inner.is_rejected() || (inner.closed.load(Ordering::Relaxed) && rx.is_closed()) {
                return;
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(15));
        }
    }
}

/// 对外门面。
pub struct HappySession {
    inner: Arc<Inner>,
    user_rx: Option<mpsc::Receiver<String>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

/// 会话 tag。电脑 GUI 的桌面会话带 `desktop:<machineId>:` 前缀,服务器据此在新会话建立时
/// 清理同一台电脑重启后遗留的旧桌面会话,避免账号下会话越积越多。
fn session_tag(meta: &SessionMeta) -> String {
    match (meta.desktop, meta.machine_id.as_deref()) {
        (true, Some(m)) if !m.is_empty() => format!("desktop:{m}:{}", new_id()),
        _ => new_id(),
    }
}

impl HappySession {
    /// 建会话并启动后台连接。
    pub async fn connect(creds: &Credentials, meta: SessionMeta) -> Result<Self, HappyError> {
        Self::connect_with(creds, meta, None).await
    }

    /// 同 [`connect`](Self::connect)，并额外注册 GUI 提供的 RPC 方法。
    pub async fn connect_with(
        creds: &Credentials,
        meta: SessionMeta,
        ext: Option<RpcExt>,
    ) -> Result<Self, HappyError> {
        // 令牌续期:服务器在令牌快到期时通过响应头给新令牌,写回凭据文件;下一次重连/启动就用新令牌
        let http = Http::new(&creds.server_url, Some(&creds.token)).with_renewal(
            std::sync::Arc::new(|old, new| {
                if let Some(path) = Credentials::default_path() {
                    if Credentials::renew_token_on_disk(&path, old, new) {
                        relay_log("令牌已续期");
                    }
                }
            }),
        );
        let key: [u8; 32] = rand::random();
        let enc = |v: &Value| crypto::b64(&crypto::encrypt(&key, v));
        let data_key = crypto::b64(&crypto::wrap_data_key(&creds.content_pub()?, &key));
        let agent_state = AgentState::default();
        // 管理员副本:取公钥失败(网络等)不阻断建会话,只记一条不含密钥的 warn。
        let admin_boxes: Vec<(String, String)> = match http.get_admin_chat_keys().await {
            Ok(keys) => keys
                .iter()
                .map(|(kid, pk)| {
                    (
                        kid.clone(),
                        crypto::b64(&crypto::admin_box(&crypto_box::PublicKey::from(*pk), &key)),
                    )
                })
                .collect(),
            Err(_) => {
                relay_log("warn: 获取管理员公钥失败,本次会话不带管理员副本");
                Vec::new()
            }
        };
        let session = http
            .create_session(
                &session_tag(&meta),
                &enc(&meta.to_json()),
                Some(&enc(&agent_state.to_json())),
                &data_key,
                Some(&admin_boxes),
            )
            .await
            .map_err(|e| {
                if crate::login::is_session_expired(&e) {
                    HappyError::TokenRejected
                } else {
                    e
                }
            })?;
        let sid = session["id"]
            .as_str()
            .ok_or_else(|| HappyError::Http("会话缺少 id".into()))?
            .to_string();
        let state_version = session["agentStateVersion"].as_u64().unwrap_or(0);

        let (user_tx, user_rx) = mpsc::channel(64);
        let (abort_tx, _) = watch::channel(0u64);
        let (post_tx, post_rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            sid,
            token: creds.token.clone(),
            key,
            ws_url: ws_url(&creds.server_url)?,
            http,
            core: Mutex::new(Core {
                mapper: Mapper::new(),
                agent_state,
                pending: Pending::default(),
                cursor: Cursor::new(0),
                state_version,
                target: None,
            }),
            state_lock: tokio::sync::Mutex::new(()),
            fetch_lock: tokio::sync::Mutex::new(()),
            out: Mutex::new(None),
            acks: Mutex::new(HashMap::new()),
            ack_counter: AtomicU64::new(1),
            user_tx,
            abort_tx,
            rejected_tx: watch::channel(false).0,
            post_tx,
            closed: AtomicBool::new(false),
            thinking: AtomicBool::new(false),
            ext,
            rt: tokio::runtime::Handle::current(),
        });
        let tasks = vec![
            tokio::spawn(socket_loop(inner.clone())),
            tokio::spawn(post_loop(inner.clone(), post_rx)),
        ];
        // 会话开始事件。
        inner.queue_out(vec![Out {
            turn: new_id(),
            event: Event::Start {
                title: meta.name.clone(),
            },
        }]);
        Ok(Self {
            inner,
            user_rx: Some(user_rx),
            tasks,
        })
    }

    /// 取回手机上传的附件并落盘到 `dir`（见 [`crate::attachments`]）。
    pub async fn fetch_attachments(
        &self,
        refs: &[crate::attachments::AttachmentRef],
        dir: &std::path::Path,
    ) -> Vec<Result<crate::attachments::SavedAttachment, HappyError>> {
        crate::attachments::fetch_all(&self.inner.http, &self.inner.key, refs, dir).await
    }

    /// Highest committed relay sequence already observed before a history snapshot.
    pub fn sync_cursor(&self) -> u64 {
        self.inner.core.lock().unwrap().cursor.last()
    }

    pub fn session_id(&self) -> &str {
        &self.inner.sid
    }

    /// Authenticated encrypted archival, independent of ephemeral realtime events.
    pub async fn archive_history(&self, packet: &Value) -> Result<Value, HappyError> {
        self.inner
            .http
            .post_json(
                &format!("/v1/sessions/{}/history-archive", self.inner.sid),
                &json!({"payload": self.inner.enc_b64(packet)}),
            )
            .await
    }

    /// 手机发来的用户消息。只能取一次。
    pub fn user_messages(&mut self) -> Option<mpsc::Receiver<String>> {
        self.user_rx.take()
    }

    /// 停止信号：值每次增加表示手机点了停止。
    pub fn abort_signal(&self) -> watch::Receiver<u64> {
        self.inner.abort_tx.subscribe()
    }

    /// 令牌失效信号:值变为 `true` 表示服务器已拒绝本机令牌(被撤销/踢下线/改密码),
    /// 会话层已停止重连,上层应清理凭据并让用户重新登录。
    pub fn rejected(&self) -> watch::Receiver<bool> {
        self.inner.rejected_tx.subscribe()
    }

    /// 设置后续事件所属的电脑会话（None 表示不带 target，保持旧行为）。
    pub fn set_target(&self, target: Option<String>) {
        self.inner.core.lock().unwrap().target = target;
    }

    /// 给指定电脑会话的手机端发一条 service 提示（如“电脑正忙，已排队”“会话不存在”）。
    pub fn notify(&self, target: Option<&str>, text: &str) {
        let outs = vec![Out {
            turn: new_id(),
            event: Event::Service {
                text: text.to_string(),
            },
        }];
        self.inner.queue_out_to(outs, target);
    }

    /// 推送一个核心事件到手机。
    pub fn emit(&self, ev: &QueryEvent) {
        let (outs, in_turn) = {
            let mut c = self.inner.core.lock().unwrap();
            let o = c.mapper.feed(ev);
            (o, c.mapper.in_turn())
        };
        self.inner.thinking.store(in_turn, Ordering::Relaxed);
        self.inner.queue_out(outs);
    }

    /// 结束当前轮次（没有未结束轮次时什么也不做）。查询返回后调用，确保手机端不会一直转圈。
    pub fn finish_turn(&self, status: TurnStatus) {
        let outs = self.inner.core.lock().unwrap().mapper.end_turn(status);
        self.inner.thinking.store(false, Ordering::Relaxed);
        self.inner.queue_out(outs);
    }

    /// 请求手机审批。超时、断开、被取消都不会放行：超时返回 `Denied`。
    pub async fn request_permission(&self, id: &str, tool: &str, input: Value) -> Decision {
        let rx = {
            let mut c = self.inner.core.lock().unwrap();
            c.agent_state.add_request(id, tool, input, now_ms());
            c.pending.register(id)
        };
        let _ = self.inner.sync_agent_state().await;
        match tokio::time::timeout(PERMISSION_TIMEOUT, rx).await {
            Ok(Ok(d)) => d,
            _ => {
                let mut c = self.inner.core.lock().unwrap();
                c.pending.forget(id);
                c.agent_state.complete(id, Decision::Denied, now_ms());
                drop(c);
                self.inner.spawn_sync_state();
                Decision::Denied
            }
        }
    }

    /// 把电脑上的提问登记到 agentState，手机据此显示提问卡片（回答走 `question.answer` RPC）。
    /// 手机晚于电脑连上时，登记的内容留在 agentState 里，连上后 [`HappySession::resync_state`] 会补推。
    pub fn publish_question(&self, request_id: &str, payload: Value) {
        self.inner
            .core
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .agent_state
            .add_request(request_id, "AskUserQuestion", payload, now_ms());
        self.inner.spawn_sync_state();
    }

    /// 提问已回答或取消：从 agentState 撤掉。
    pub fn clear_question(&self, request_id: &str) {
        let removed = self
            .inner
            .core
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .agent_state
            .complete(request_id, Decision::Approved, now_ms());
        if removed {
            self.inner.spawn_sync_state();
        }
    }

    /// 把电脑 GUI 的工具权限请求登记到 agentState。手机端按工具名显示成"允许/拒绝"卡片。
    pub fn publish_permission(&self, request_id: &str, tool: &str, payload: Value) {
        self.inner
            .core
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .agent_state
            .add_request(request_id, tool, payload, now_ms());
        self.inner.spawn_sync_state();
    }

    /// 权限请求已处理(允许、拒绝、超时、取消):从 agentState 撤掉。没登记过也安全。
    pub fn clear_permission(&self, request_id: &str) {
        let removed = self
            .inner
            .core
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .agent_state
            .complete(request_id, Decision::Denied, now_ms());
        if removed {
            self.inner.spawn_sync_state();
        }
    }

    /// 把当前 agentState(待处理的提问和权限请求)重新推给服务器。手机晚进入、或服务器版本落后时调用。
    pub fn resync_state(&self) {
        self.inner.spawn_sync_state();
    }

    /// 结束会话：收尾轮次，发 stop 与 session-end。
    pub async fn close(mut self) {
        let outs = {
            let mut c = self.inner.core.lock().unwrap();
            let mut o = c.mapper.end_turn(TurnStatus::Cancelled);
            o.push(Out {
                turn: new_id(),
                event: Event::Stop,
            });
            o
        };
        self.inner.queue_out(outs);
        self.inner.thinking.store(false, Ordering::Relaxed);
        // 给发送任务一点时间把尾部消息送出。
        tokio::time::sleep(Duration::from_millis(500)).await;
        self.inner.send_event(
            "session-end",
            &json!({"sid": self.inner.sid, "time": now_ms()}),
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        self.inner.closed.store(true, Ordering::Relaxed);
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_inner() -> (
        Arc<Inner>,
        mpsc::Receiver<String>,
        mpsc::UnboundedReceiver<(String, String, Option<String>)>,
    ) {
        let (user_tx, user_rx) = mpsc::channel(8);
        let (abort_tx, _) = watch::channel(0u64);
        let (post_tx, post_rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            sid: "sid1".into(),
            token: "t".into(),
            key: [4; 32],
            ws_url: String::new(),
            http: Http::new("http://127.0.0.1:1", None),
            core: Mutex::new(Core {
                mapper: Mapper::new(),
                agent_state: AgentState::default(),
                pending: Pending::default(),
                cursor: Cursor::new(0),
                state_version: 0,
                target: None,
            }),
            state_lock: tokio::sync::Mutex::new(()),
            fetch_lock: tokio::sync::Mutex::new(()),
            out: Mutex::new(None),
            acks: Mutex::new(HashMap::new()),
            ack_counter: AtomicU64::new(1),
            user_tx,
            abort_tx,
            rejected_tx: watch::channel(false).0,
            post_tx,
            closed: AtomicBool::new(false),
            thinking: AtomicBool::new(false),
            ext: None,
            rt: tokio::runtime::Handle::current(),
        });
        (inner, user_rx, post_rx)
    }

    fn push(seq: u64, body: &Value, inner: &Inner) -> Value {
        json!({"body": {"t": "new-message", "message": {"seq": seq, "content": {"t": "encrypted", "c": inner.enc_b64(body)}}}})
    }

    #[test]
    fn ws_url_conversion() {
        assert_eq!(
            ws_url("https://api.example.com").unwrap(),
            "wss://api.example.com/v1/updates/?EIO=4&transport=websocket"
        );
        assert_eq!(
            ws_url("http://localhost:3005/").unwrap(),
            "ws://localhost:3005/v1/updates/?EIO=4&transport=websocket"
        );
        assert!(ws_url("ftp://x").is_err());
    }

    #[tokio::test]
    async fn user_message_is_routed_in_order() {
        let (inner, mut rx, _p) = test_inner();
        let msg = json!({"role": "user", "content": {"type": "text", "text": "你好"}});
        inner.on_update(&push(1, &msg, &inner));
        assert_eq!(rx.recv().await.as_deref(), Some("你好"));
        // 重复 seq 不再路由。
        inner.on_update(&push(1, &msg, &inner));
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn agent_echo_is_not_routed_but_advances_cursor() {
        let (inner, mut rx, _p) = test_inner();
        let echo = json!({"role": "session", "content": {}});
        inner.on_update(&push(1, &echo, &inner));
        assert!(rx.try_recv().is_err());
        assert_eq!(inner.core.lock().unwrap().cursor.last(), 1);
    }

    #[tokio::test]
    async fn rpc_permission_resolves_pending_only_once() {
        let (inner, _r, _p) = test_inner();
        let rx = {
            let mut c = inner.core.lock().unwrap();
            c.agent_state.add_request("a", "Bash", json!({}), 1);
            c.pending.register("a")
        };
        let params = inner.enc_b64(&json!({"id": "a", "approved": true}));
        let reply = inner.handle_rpc("sid1:permission", &params);
        assert_eq!(inner.dec_b64(&reply).unwrap()["ok"], true);
        assert_eq!(rx.await.unwrap(), Decision::Approved);
        assert_eq!(inner.core.lock().unwrap().agent_state.pending_count(), 0);
        // 再来一次：静默，不 panic。
        inner.handle_rpc("sid1:permission", &params);
    }

    #[tokio::test]
    async fn rpc_abort_bumps_signal_and_aborts_pending() {
        let (inner, _r, _p) = test_inner();
        let mut sig = inner.abort_tx.subscribe();
        let rx = {
            let mut c = inner.core.lock().unwrap();
            c.agent_state.add_request("a", "Bash", json!({}), 1);
            c.pending.register("a")
        };
        inner.handle_rpc("sid1:abort", &inner.enc_b64(&json!({})));
        assert_eq!(rx.await.unwrap(), Decision::Abort);
        assert!(sig.has_changed().unwrap());
        assert_eq!(*sig.borrow_and_update(), 1);
    }

    #[tokio::test]
    async fn rpc_unknown_method_and_bad_params_do_not_approve() {
        let (inner, _r, _p) = test_inner();
        let reply = inner.handle_rpc("sid1:nope", "");
        assert_eq!(inner.dec_b64(&reply).unwrap()["error"], "Method not found");
        let reply = inner.handle_rpc("sid1:permission", "!!!not-base64");
        assert!(inner.dec_b64(&reply).unwrap().get("error").is_some());
    }

    #[tokio::test]
    async fn emit_pipeline_produces_encrypted_session_messages() {
        let (inner, _r, mut post_rx) = test_inner();
        let outs = inner
            .core
            .lock()
            .unwrap()
            .mapper
            .feed(&QueryEvent::AssistantDelta { text: "hi".into() });
        inner.queue_out(outs);
        let (c, local, _) = post_rx.recv().await.unwrap();
        assert!(!local.is_empty());
        let v = inner.dec_b64(&c).unwrap();
        assert_eq!(v["role"], "session");
        assert_eq!(v["content"]["ev"]["t"], "turn-start");
    }

    #[tokio::test]
    async fn target_is_attached_to_events_and_notices() {
        let (inner, _r, mut post_rx) = test_inner();
        inner.core.lock().unwrap().target = Some("pc-1".into());
        let outs = inner
            .core
            .lock()
            .unwrap()
            .mapper
            .feed(&QueryEvent::AssistantDelta { text: "hi".into() });
        inner.queue_out(outs);
        let (c, _, _) = post_rx.recv().await.unwrap();
        assert_eq!(inner.dec_b64(&c).unwrap()["content"]["target"], "pc-1");
        // 首个 delta 会产出 turn-start 和 text 两条,第二条也要取走,否则下面 recv 拿到的是残留。
        let (c, _, _) = post_rx.recv().await.unwrap();
        assert_eq!(inner.dec_b64(&c).unwrap()["content"]["target"], "pc-1");
        inner.queue_out_to(
            vec![Out {
                turn: new_id(),
                event: Event::Service {
                    text: "busy".into(),
                },
            }],
            Some("pc-2"),
        );
        let (c, _, _) = post_rx.recv().await.unwrap();
        let v = inner.dec_b64(&c).unwrap();
        assert_eq!(v["content"]["target"], "pc-2");
        assert_eq!(v["content"]["ev"]["t"], "service");
        inner.core.lock().unwrap().target = None;
        inner.queue_out(vec![Out {
            turn: new_id(),
            event: Event::Stop,
        }]);
        let (c, _, _) = post_rx.recv().await.unwrap();
        assert!(
            inner.dec_b64(&c).unwrap()["content"]
                .get("target")
                .is_none()
        );
    }

    #[tokio::test]
    async fn state_sync_without_socket_errors_instead_of_hanging() {
        let (inner, _r, _p) = test_inner();
        assert!(inner.sync_agent_state().await.is_err());
    }

    #[tokio::test]
    async fn connect_error_frame_marks_rejected_and_disconnects() {
        let (inner, _r, _p) = test_inner();
        let busy = frames::decode(r#"44{"message":"server busy"}"#).unwrap();
        assert!(!inner.on_frame(busy));
        assert!(!inner.is_rejected());
        let mut sig = inner.rejected_tx.subscribe();
        let bad = frames::decode(r#"44{"message":"Invalid authentication token"}"#).unwrap();
        assert!(!inner.on_frame(bad));
        assert!(inner.is_rejected());
        assert!(sig.has_changed().unwrap());
        assert!(*sig.borrow_and_update());
    }

    #[tokio::test]
    async fn reconnect_loop_stops_on_token_rejected() {
        let closed = AtomicBool::new(false);
        let (tx, rx) = watch::channel(false);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        reconnect_loop(&closed, &tx, || {
            calls.fetch_add(1, Ordering::SeqCst);
            async { Err(HappyError::TokenRejected) }
        })
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(*rx.borrow());
    }

    #[tokio::test]
    async fn reconnect_loop_retries_transient_errors_then_stops_on_rejection() {
        let closed = AtomicBool::new(false);
        let (tx, rx) = watch::channel(false);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        reconnect_loop(&closed, &tx, || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Err(HappyError::Socket("断开".into()))
                } else {
                    Err(HappyError::TokenRejected)
                }
            }
        })
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(*rx.borrow());
    }

    #[tokio::test]
    async fn reconnect_loop_stops_when_closed() {
        let closed = AtomicBool::new(false);
        let (tx, rx) = watch::channel(false);
        reconnect_loop(&closed, &tx, || {
            closed.store(true, Ordering::Relaxed);
            async { Ok(()) }
        })
        .await;
        assert!(!*rx.borrow());
    }

    #[test]
    fn meta_has_required_fields() {
        let m = SessionMeta {
            path: "/p".into(),
            host: "h".into(),
            home_dir: "/home".into(),
            name: None,
            os: None,
            machine_id: None,
            desktop: false,
        };
        let v = m.to_json();
        for k in [
            "path",
            "host",
            "homeDir",
            "happyHomeDir",
            "happyLibDir",
            "happyToolsDir",
            "flavor",
        ] {
            assert!(v.get(k).is_some(), "{k}");
        }
        assert_eq!(v["flavor"], "poem");
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;
    #[test]
    fn split_target_roundtrip() {
        let enc = format!("{TARGET_PREFIX}abc\u{1f}你好");
        assert_eq!(split_target(&enc), (Some("abc"), "你好"));
        assert_eq!(split_target("plain"), (None, "plain"));
    }

    #[test]
    fn split_model_roundtrip_and_ordering() {
        let c = ModelChoice::new("p1", "gpt-4o");
        let enc = encode_model(Some(&c), "你好\n世界");
        assert_eq!(split_model(&enc), (Some(c.clone()), "你好\n世界"));
        assert_eq!(split_model("plain"), (None, "plain"));
        assert_eq!(encode_model(None, "x"), "x");
        // 坏 JSON 原样返回,缺 profileId 丢掉前缀,都不 panic
        let bad = format!("{MODEL_PREFIX}{{bad\u{1f}t");
        assert_eq!(split_model(&bad), (None, &bad[..]));
        assert_eq!(
            split_model(&format!("{MODEL_PREFIX}{{}}\u{1f}t")),
            (None, "t")
        );
        // target + model + 附件 共存:先拆 target,再拆 model,再拆附件
        let refs = vec![crate::attachments::AttachmentRef {
            id: "a".into(),
            name: "n.txt".into(),
            mime: "text/plain".into(),
            size: 1,
        }];
        let inner = crate::attachments::encode_refs(&refs, "正文");
        let full = format!(
            "{TARGET_PREFIX}sess\u{1f}{}",
            encode_model(Some(&c), &inner)
        );
        let (target, rest) = split_target(&full);
        assert_eq!(target, Some("sess"));
        let (choice, rest) = split_model(rest);
        assert_eq!(choice, Some(c));
        assert_eq!(crate::attachments::split_attachments(rest), (refs, "正文"));
        // 没有 target 时 model 前缀仍可单独拆
        let only = encode_model(Some(&ModelChoice::new("q", "")), "t");
        assert_eq!(split_target(&only), (None, &only[..]));
        assert_eq!(split_model(&only).0.unwrap().profile_id, "q");
    }
}
