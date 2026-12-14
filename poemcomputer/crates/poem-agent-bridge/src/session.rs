use crate::{
    BridgeConfig, BridgeEvent, EngineKind, Error, EventKind, Result, events::Normalizer,
    journal::Journal, transport::WirePeer,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer, SigningKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, sync::Arc};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    Deny,
    Cancel,
}
pub struct EngineSession {
    pub config: BridgeConfig,
    peer: WirePeer,
    incoming: broadcast::Receiver<Value>,
    pub remote_session_id: String,
    pub bridge_id: String,
    pub journal: Arc<Journal>,
    normalizer: Normalizer,
    approvals: BTreeMap<String, (Value, String)>,
    running: bool,
}
impl EngineSession {
    pub async fn connect(
        config: BridgeConfig,
        directory: &Path,
        resume: Option<&str>,
    ) -> Result<Self> {
        if config.engine == EngineKind::Dsh && resume.is_some() {
            return Err(Error::Unsupported("DSH SDK cannot reload a session from a previous owned process; keep the Rust EngineSession alive for follow-up prompts".into()));
        }
        let (peer, mut incoming) = WirePeer::connect(&config).await?;
        let init:Result<String>=async {Ok(match config.engine {
   EngineKind::Codex=>{
    peer.request("initialize",json!({"clientInfo":{"name":"poem_agent_bridge","title":"Poem","version":env!("CARGO_PKG_VERSION")}})).await?;
    peer.notify("initialized",json!({})).await?;
    let mut params=json!({"cwd":config.cwd,"approvalPolicy":"on-request","sandbox":"workspace-write"});
    if let Some(model)=&config.model{params["model"]=json!(model);}
    let method=if let Some(id)=resume {params["threadId"]=json!(id);"thread/resume"}else{"thread/start"};
    let result=peer.request(method,params).await?;
    result["thread"]["id"].as_str().ok_or_else(||Error::Protocol("thread response missing id".into()))?.to_owned()
   },
   EngineKind::Dsh=>{
    let mut params=json!({"cwd":config.cwd,"provider":config.provider,"model":config.model});
    if let Some(effort)=&config.reasoning_effort {params["reasoningEffort"]=json!(effort);}
    peer.request("initialize",params).await?;
    // DSH creates unknown session identities lazily on prompt. It has no resume RPC.
    resume.map(str::to_owned).unwrap_or_else(||uuid::Uuid::new_v4().to_string())
   },
   EngineKind::Openclaw=>{
    let challenge=tokio::time::timeout(std::time::Duration::from_millis(config.request_timeout_ms),async {
     loop {let frame=incoming.recv().await.map_err(|e|Error::Disconnected(e.to_string()))?;if frame["event"]=="connect.challenge" {return Ok::<Value,Error>(frame["payload"].clone());}}
    }).await.map_err(|_|Error::Timeout("connect.challenge".into()))??;
    let nonce=challenge["nonce"].as_str().filter(|s|!s.is_empty()).ok_or_else(||Error::Protocol("challenge missing nonce".into()))?;
    let ts=challenge["ts"].as_u64().ok_or_else(||Error::Protocol("challenge missing timestamp".into()))?;
    let key_env=config.device_key_env.as_ref().unwrap();
    let seed=URL_SAFE_NO_PAD.decode(std::env::var(key_env).map_err(|_|Error::Config(format!("missing {key_env}")))?).map_err(|_|Error::Config("device seed must be base64url".into()))?;
    let seed:[u8;32]=seed.try_into().map_err(|_|Error::Config("device seed must contain 32 bytes".into()))?;
    let key=SigningKey::from_bytes(&seed);let public=key.verifying_key().to_bytes();
    let id=Sha256::digest(public).iter().map(|b|format!("{b:02x}")).collect::<String>();
    let token=match &config.token_env {Some(name)=>std::env::var(name).map_err(|_|Error::Config(format!("missing {name}")))?,None=>String::new()};
    let platform=std::env::consts::OS;
    let payload=format!("v3|{id}|cli|operator|operator|{}|{ts}|{token}|{nonce}|{platform}|",config.gateway_scopes.join(","));
    let signature=URL_SAFE_NO_PAD.encode(key.sign(payload.as_bytes()).to_bytes());
    let hello=peer.request("connect",json!({"minProtocol":config.gateway_protocol,"maxProtocol":config.gateway_protocol,"client":{"id":"cli","version":env!("CARGO_PKG_VERSION"),"platform":platform,"mode":"operator"},"role":"operator","scopes":config.gateway_scopes,"caps":["tool-events","exec-approvals"],"commands":[],"permissions":{},"auth":{"token":token},"device":{"id":id,"publicKey":URL_SAFE_NO_PAD.encode(public),"signature":signature,"signedAt":ts,"nonce":nonce}})).await?;
    if hello["type"]!="hello-ok" {return Err(Error::Protocol("expected Gateway hello-ok".into()));}
    let granted=hello["auth"]["scopes"].as_array().ok_or_else(||Error::Protocol("Gateway omitted effective scopes".into()))?;
    for scope in ["operator.read","operator.write"] {if !granted.iter().any(|s|s==scope){return Err(Error::Config(format!("Gateway did not grant {scope}; complete device pairing")));}}
    resume.map(str::to_owned).unwrap_or_else(||format!("agent:main:poem-{}",uuid::Uuid::new_v4()))
   }
  })}.await;
        let session = match init {
            Ok(s) => s,
            Err(e) => {
                peer.close();
                return Err(e);
            }
        };
        let bridge_id = uuid::Uuid::new_v4().to_string();
        let journal = Arc::new(Journal::create(directory, &bridge_id)?);
        let normalizer = Normalizer::new(config.engine, session.clone(), None, None);
        Ok(Self {
            config,
            peer,
            incoming,
            remote_session_id: session,
            bridge_id,
            journal,
            normalizer,
            approvals: BTreeMap::new(),
            running: false,
        })
    }
    fn record(&self, kind: EventKind, mut data: Value) -> Result<BridgeEvent> {
        crate::events::redact(&mut data);
        self.journal.append(BridgeEvent {
            sequence: 0,
            bridge_id: self.bridge_id.clone(),
            engine: self.config.engine,
            remote_session_id: self.remote_session_id.clone(),
            remote_run_id: self.normalizer.run.clone(),
            kind,
            data,
        })
    }
    pub async fn start(&mut self, prompt: &str) -> Result<BridgeEvent> {
        if self.running {
            return Err(Error::Protocol("a run is already active".into()));
        }
        if prompt.trim().is_empty() {
            return Err(Error::Config("prompt cannot be empty".into()));
        }
        self.approvals.clear();
        self.normalizer = Normalizer::new(
            self.config.engine,
            self.remote_session_id.clone(),
            None,
            None,
        );
        let result=match self.config.engine {
   EngineKind::Codex=>{let mut p=json!({"threadId":self.remote_session_id,"input":[{"type":"text","text":prompt}]});if let Some(e)=&self.config.reasoning_effort{p["effort"]=json!(e);}self.peer.request("turn/start",p).await?},
   EngineKind::Dsh=>self.peer.request("session/prompt",json!({"sessionId":self.remote_session_id,"contentBlocks":[{"type":"text","text":prompt}]})).await?,
   EngineKind::Openclaw=>self.peer.request("agent",json!({"sessionKey":self.remote_session_id,"message":prompt,"idempotencyKey":uuid::Uuid::new_v4().to_string(),"deliver":false})).await?,
  };
        match self.config.engine {
            EngineKind::Codex => {
                self.normalizer.run = Some(
                    result["turn"]["id"]
                        .as_str()
                        .ok_or_else(|| Error::Protocol("turn response missing id".into()))?
                        .into(),
                )
            }
            EngineKind::Dsh => {
                self.normalizer.prompt_receipt = Some(
                    result["messageId"]
                        .as_str()
                        .ok_or_else(|| Error::Protocol("prompt response missing receipt".into()))?
                        .into(),
                )
            }
            EngineKind::Openclaw => {
                self.normalizer.run = Some(
                    result["runId"]
                        .as_str()
                        .ok_or_else(|| Error::Protocol("agent response missing runId".into()))?
                        .into(),
                )
            }
        }
        self.running = true;
        self.record(
            EventKind::Started,
            json!({"prompt":prompt,"receipt":self.normalizer.prompt_receipt}),
        )
    }
    pub async fn next(&mut self) -> Result<Vec<BridgeEvent>> {
        if !self.running {
            return Err(Error::Protocol("no active run".into()));
        }
        let frame = match self.incoming.recv().await {
            Ok(f) => f,
            Err(e) => {
                self.running = false;
                self.peer.close();
                return Ok(vec![self.record(
                    EventKind::Finished,
                    json!({"status":"failed","reason":e.to_string()}),
                )?]);
            }
        };
        if frame["method"] == "__bridge/closed" {
            self.running = false;
            return Ok(vec![self.record(
                EventKind::Finished,
                json!({"status":"failed","reason":"engine disconnected"}),
            )?]);
        }
        let events = self.normalizer.apply(&frame);
        let is_request = frame.get("id").is_some() && frame.get("method").is_some();
        let mut handled = false;
        let mut output = Vec::new();
        for (kind, data) in events {
            if kind == EventKind::ApprovalRequested {
                let id = data["requestId"].clone();
                let method = data["method"].as_str().unwrap_or("").to_owned();
                self.approvals.insert(id.to_string(), (id, method));
                handled = true;
            }
            if kind == EventKind::Finished {
                self.running = false;
            }
            output.push(self.record(kind, data)?);
        }
        if is_request && !handled {
            if frame["method"] == "item/permissions/requestApproval" {
                self.peer
                    .reply(
                        frame["id"].clone(),
                        json!({"permissions":{},"scope":"turn"}),
                    )
                    .await?;
            } else {
                self.peer.reject(frame["id"].clone()).await?;
            }
        }
        Ok(output)
    }
    pub async fn decide(&mut self, id: Value, decision: ApprovalDecision) -> Result<BridgeEvent> {
        let (_, method) = self
            .approvals
            .get(&id.to_string())
            .ok_or_else(|| Error::Protocol("approval is stale or belongs to another run".into()))?
            .clone();
        // Intent is durable before a remote permission is granted.
        let event = self.record(
            EventKind::ApprovalResolved,
            json!({"requestId":id,"decision":decision,"phase":"submitted"}),
        )?;
        match self.config.engine {
   EngineKind::Codex=>self.peer.reply(id.clone(),json!({"decision":match decision {ApprovalDecision::AllowOnce=>"accept",ApprovalDecision::Deny=>"decline",ApprovalDecision::Cancel=>"cancel"}})).await?,
   EngineKind::Openclaw=>{self.peer.request(&method,json!({"id":id,"decision":if matches!(decision,ApprovalDecision::AllowOnce){"allow-once"}else{"deny"}})).await?;},
   EngineKind::Dsh=>return Err(Error::Unsupported("DSH SDK does not expose approvals".into())),
  }
        self.approvals.remove(&id.to_string());
        Ok(event)
    }
    pub async fn cancel(&mut self) -> Result<()> {
        if !self.running {
            return Ok(());
        }
        match self.config.engine {
            EngineKind::Codex => {
                self.peer
                    .request(
                        "turn/interrupt",
                        json!({"threadId":self.remote_session_id,"turnId":self.normalizer.run}),
                    )
                    .await?;
            }
            EngineKind::Openclaw => {
                self.peer
                    .request(
                        "chat.abort",
                        json!({"sessionKey":self.remote_session_id,"runId":self.normalizer.run}),
                    )
                    .await?;
            }
            EngineKind::Dsh => {
                self.peer.close_and_wait().await?;
                self.running = false;
                self.record(
                    EventKind::Finished,
                    json!({"status":"cancelled","mechanism":"owned_process_shutdown"}),
                )?;
            }
        }
        Ok(())
    }
    pub async fn terminate(&mut self, reason: &str) -> Result<BridgeEvent> {
        let remote = self.config.engine == EngineKind::Openclaw;
        self.peer.close_and_wait().await?;
        self.running = false;
        self.record(EventKind::Finished,json!({"status":if remote {"unknown"}else{"cancelled"},"reason":reason,"confirmation":if remote {"gateway_disconnected_remote_outcome_unconfirmed"}else{"owned_process_exited"}}))
    }
    pub fn close(&self) {
        self.peer.close();
    }
    pub fn running(&self) -> bool {
        self.running
    }
}

impl Drop for EngineSession {
    fn drop(&mut self) {
        if self.running {
            let _ = self.record(
                EventKind::Finished,
                json!({"status":"failed","reason":"bridge_owner_closed_before_terminal_event"}),
            );
        }
        self.peer.close();
    }
}
