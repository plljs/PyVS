use crate::EngineKind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Started,
    AssistantDelta,
    AssistantSnapshot,
    ThinkingDelta,
    Message,
    ToolStarted,
    ToolProgress,
    ToolFinished,
    FileChange,
    ApprovalRequested,
    ApprovalResolved,
    SubagentStarted,
    SubagentFinished,
    Usage,
    Status,
    Unknown,
    Error,
    Finished,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeEvent {
    pub sequence: u64,
    pub bridge_id: String,
    pub engine: EngineKind,
    pub remote_session_id: String,
    pub remote_run_id: Option<String>,
    pub kind: EventKind,
    pub data: Value,
}
/// Normalized events retain the original notification under `raw` when semantics differ.
/// Credentials are not migrated between runtimes or written to the event journal.
pub fn redact(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if [
                    "token",
                    "devicetoken",
                    "password",
                    "apikey",
                    "api_key",
                    "authorization",
                    "privatekey",
                    "privatekeypem",
                    "signature",
                    "access_token",
                    "refresh_token",
                ]
                .contains(&key.to_ascii_lowercase().as_str())
                {
                    *value = json!("[redacted]");
                } else {
                    redact(value);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact(item)
            }
        }
        _ => {}
    }
}
pub struct Normalizer {
    pub engine: EngineKind,
    pub session: String,
    pub run: Option<String>,
    children: BTreeSet<String>,
    snapshots: BTreeMap<String, String>,
    pub prompt_receipt: Option<String>,
    pub receipt_seen: bool,
    last_gateway_sequence: Option<u64>,
}
fn string(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").into()
}
fn text_blocks(v: &Value) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}
impl Normalizer {
    pub fn new(
        engine: EngineKind,
        session: String,
        run: Option<String>,
        receipt: Option<String>,
    ) -> Self {
        Self {
            engine,
            session,
            run,
            children: BTreeSet::new(),
            snapshots: BTreeMap::new(),
            prompt_receipt: receipt,
            receipt_seen: false,
            last_gateway_sequence: None,
        }
    }
    pub fn apply(&mut self, wire: &Value) -> Vec<(EventKind, Value)> {
        let mut output = match self.engine {
            EngineKind::Codex => self.codex(wire),
            EngineKind::Dsh => self.dsh(wire),
            EngineKind::Openclaw => self.openclaw(wire),
        };
        for (_, data) in &mut output {
            redact(data);
        }
        output
    }
    fn codex(&mut self, wire: &Value) -> Vec<(EventKind, Value)> {
        let method = wire["method"].as_str().unwrap_or("");
        let p = &wire["params"];
        if p["threadId"].as_str() != Some(&self.session) {
            return vec![];
        }
        let turn = p["turnId"].as_str().or_else(|| p["turn"]["id"].as_str());
        if let (Some(expected), Some(actual)) = (&self.run, turn)
            && expected != actual
        {
            return vec![];
        }
        let data = json!({"raw":wire,"itemId":p["itemId"],"text":p["delta"]});
        match method {
            "item/agentMessage/delta" => vec![(EventKind::AssistantDelta, data)],
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                vec![(EventKind::ThinkingDelta, data)]
            }
            "item/commandExecution/outputDelta" => vec![(EventKind::ToolProgress, data)],
            "item/started" | "item/completed" => {
                let item = &p["item"];
                let completed = method == "item/completed";
                let kind = match item["type"].as_str().unwrap_or("") {
                    "agentMessage" if completed => EventKind::AssistantSnapshot,
                    "reasoning" => EventKind::Status,
                    "fileChange" => EventKind::FileChange,
                    "commandExecution" | "mcpToolCall" | "dynamicToolCall" | "webSearch" => {
                        if completed {
                            EventKind::ToolFinished
                        } else {
                            EventKind::ToolStarted
                        }
                    }
                    _ => EventKind::Unknown,
                };
                vec![(
                    kind,
                    json!({"itemId":item["id"],"text":item["text"],"item":item,"raw":wire}),
                )]
            }
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => vec![(
                EventKind::ApprovalRequested,
                json!({"requestId":wire["id"],"method":method,"request":p}),
            )],
            "serverRequest/resolved" => vec![(
                EventKind::ApprovalResolved,
                json!({"requestId":p["requestId"],"raw":wire}),
            )],
            "turn/completed" => {
                let status = match p["turn"]["status"].as_str() {
                    Some("completed") => "completed",
                    Some("interrupted") => "cancelled",
                    _ => "failed",
                };
                vec![(EventKind::Finished, json!({"status":status,"raw":wire}))]
            }
            "error" => vec![(EventKind::Error, json!({"error":p["error"],"raw":wire}))],
            "turn/diff/updated" => {
                vec![(EventKind::FileChange, json!({"diff":p["diff"],"raw":wire}))]
            }
            "thread/tokenUsage/updated" => vec![(EventKind::Usage, json!({"raw":wire}))],
            _ => vec![(EventKind::Unknown, json!({"raw":wire}))],
        }
    }
    fn dsh(&mut self, wire: &Value) -> Vec<(EventKind, Value)> {
        let method = wire["method"].as_str().unwrap_or("");
        let p = &wire["params"];
        if method == "subagent.started" {
            let parent = string(p, "parentSessionId");
            let child = string(p, "childSessionId");
            if (parent == self.session || self.children.contains(&parent)) && !child.is_empty() {
                self.children.insert(child);
                return vec![(
                    EventKind::SubagentStarted,
                    json!({"raw":wire,"parentSessionId":parent,"childSessionId":p["childSessionId"]}),
                )];
            }
            return vec![];
        }
        if method == "subagent.finished" {
            if p["parentSessionId"].as_str() == Some(&self.session)
                || p["childSessionId"]
                    .as_str()
                    .is_some_and(|s| self.children.contains(s))
            {
                return vec![(EventKind::SubagentFinished, json!({"raw":wire}))];
            }
            return vec![];
        }
        let sid = p["sessionId"].as_str().unwrap_or("");
        if sid != self.session && !self.children.contains(sid) {
            return vec![];
        }
        if method == "session.status" {
            let status = string(p, "status");
            if sid == self.session && status == "idle" && self.receipt_seen {
                return vec![(
                    EventKind::Finished,
                    json!({"status":"completed","raw":wire,"causalAttribution":"activity_interval"}),
                )];
            }
            return vec![(EventKind::Status, json!({"status":status,"raw":wire}))];
        }
        if method != "session.event" {
            return vec![(EventKind::Unknown, json!({"raw":wire}))];
        }
        let event = &p["event"];
        let event_type = event["type"].as_str().unwrap_or("");
        if event_type == "agent/inbox/spliced"
            && sid == self.session
            && let Some(id) = &self.prompt_receipt
        {
            self.receipt_seen |= contains_message_id(event, id);
        }
        let kind = match event_type {
            "assistant/message" => EventKind::Message,
            "assistant/text_delta" | "assistant/text-delta" => EventKind::AssistantDelta,
            "assistant/thinking_delta" | "assistant/thinking-delta" => EventKind::ThinkingDelta,
            "tool/call" | "tool/start" => EventKind::ToolStarted,
            "tool/result" | "tool/finish" => EventKind::ToolFinished,
            _ => EventKind::Unknown,
        };
        let event_data = &event["data"];
        let text = event_data["text"]
            .as_str()
            .or_else(|| event_data["delta"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| text_blocks(&event_data["message"]["content"]));
        vec![(kind, json!({"text":text,"sessionId":sid,"raw":wire}))]
    }
    fn openclaw(&mut self, wire: &Value) -> Vec<(EventKind, Value)> {
        if wire["type"] != "event" {
            return vec![];
        }
        let p = &wire["payload"];
        let event = wire["event"].as_str().unwrap_or("");
        // Gateway sequence is connection-wide. Check it before filtering other sessions.
        if let Some(seq) = wire["seq"].as_u64() {
            if let Some(last) = self.last_gateway_sequence {
                if seq <= last {
                    return vec![];
                }
                if seq != last + 1 {
                    self.last_gateway_sequence = Some(seq);
                    return vec![
                        (
                            EventKind::Error,
                            json!({"error":"Gateway event gap; reconnect and recover history before applying more deltas","expected":last+1,"actual":seq}),
                        ),
                        (
                            EventKind::Finished,
                            json!({"status":"failed","reason":"event_gap"}),
                        ),
                    ];
                }
            }
            self.last_gateway_sequence = Some(seq);
        }
        if let Some(run) = p["runId"]
            .as_str()
            .or_else(|| p["request"]["runId"].as_str())
        {
            if self.run.as_deref() != Some(run) {
                return vec![];
            }
        } else if p["sessionKey"].as_str() != Some(&self.session)
            && p["request"]["sessionKey"].as_str() != Some(&self.session)
        {
            return vec![];
        }
        match event {
            "agent" => {
                let data = &p["data"];
                let stream = p["stream"].as_str().unwrap_or("");
                if stream == "lifecycle" && matches!(data["phase"].as_str(), Some("end" | "error"))
                {
                    return vec![(
                        EventKind::Finished,
                        json!({"status":if data["phase"]=="end"{"completed"}else{"failed"},"raw":wire}),
                    )];
                }
                let kind = match stream {
                    "assistant" => EventKind::AssistantDelta,
                    "reasoning" | "thinking" => EventKind::ThinkingDelta,
                    "tool" => match data["phase"].as_str() {
                        Some("start") => EventKind::ToolStarted,
                        Some("result") => EventKind::ToolFinished,
                        _ => EventKind::ToolProgress,
                    },
                    "usage" => EventKind::Usage,
                    "lifecycle" => EventKind::Status,
                    _ => EventKind::Unknown,
                };
                // data.text is authoritative, not another delta. Never append both.
                if stream == "assistant" {
                    let item = string(data, "itemId");
                    if let Some(text) = data["text"].as_str() {
                        self.snapshots.insert(item.clone(), text.into());
                        return vec![(
                            EventKind::AssistantSnapshot,
                            json!({"itemId":item,"text":text,"replace":data["replace"],"raw":wire}),
                        )];
                    }
                }
                vec![(kind, json!({"text":data["delta"],"raw":wire}))]
            }
            // Use the agent projection only. chat deltas would duplicate it.
            "chat" => vec![],
            "exec.approval.requested" => vec![(
                EventKind::ApprovalRequested,
                json!({"requestId":p["id"],"method":"exec.approval.resolve","request":p}),
            )],
            "exec.approval.resolved" => vec![(
                EventKind::ApprovalResolved,
                json!({"requestId":p["id"],"raw":wire}),
            )],
            _ => vec![(EventKind::Unknown, json!({"raw":wire}))],
        }
    }
}
fn contains_message_id(value: &Value, id: &str) -> bool {
    match value {
        Value::String(s) => s == id,
        Value::Array(a) => a.iter().any(|v| contains_message_id(v, id)),
        Value::Object(o) => o
            .iter()
            .any(|(k, v)| k != "type" && contains_message_id(v, id)),
        _ => false,
    }
}

impl BridgeEvent {
    /// Display deltas map to Poem's existing query vocabulary. Structured events remain in data.
    pub fn query_delta(&self) -> Option<poem_protocol::QueryEvent> {
        let text = self.data["text"].as_str()?.to_owned();
        match self.kind {
            EventKind::AssistantDelta => Some(poem_protocol::QueryEvent::AssistantDelta { text }),
            EventKind::ThinkingDelta => {
                Some(poem_protocol::QueryEvent::ThinkingDelta { thinking: text })
            }
            _ => None,
        }
    }
}
