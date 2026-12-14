//! Durable child execution history, shared by CLI and GUI. Model context and
//! display history are separate: compaction must never erase execution history.
use poem_i18n::{t, t_with_params};
use poem_protocol::QueryEvent;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

pub fn event_json(event: &QueryEvent) -> Value {
    match event {
        QueryEvent::Started { .. } => json!({"type":"started"}),
        QueryEvent::AssistantDelta { text } => json!({"type":"content_delta","delta":text}),
        QueryEvent::ThinkingDelta { thinking } => {
            json!({"type":"thinking_delta","thinking":thinking})
        }
        QueryEvent::Message { message } => json!({"type":"message","message":message}),
        QueryEvent::ToolStarted { tool_use } => {
            json!({"type":"tool_call","toolCall":{"id":tool_use.id.as_str(),"name":tool_use.name,"input":serde_json::from_str::<Value>(&tool_use.input_json).unwrap_or_else(|_| Value::String(tool_use.input_json.clone()))}})
        }
        QueryEvent::ToolProgress {
            tool_use_id,
            message,
        } => json!({"type":"tool_progress","toolUseId":tool_use_id.as_str(),"message":message}),
        QueryEvent::ToolFinished { result } => {
            json!({"type":"tool_result","toolUseId":result.tool_use_id.as_str(),"content":result.content,"isError":result.is_error})
        }
        QueryEvent::ToolFailed { tool_use_id, error } => {
            json!({"type":"tool_failed","toolUseId":tool_use_id.as_str(),"error":error})
        }
        QueryEvent::PermissionRequested { request } => {
            json!({"type":"permission_requested","toolUseId":request.tool_use_id.as_str(),"toolName":request.tool_name,"reason":request.reason,"input":request.tool_input_json.as_ref().map(|input| serde_json::from_str::<Value>(input).unwrap_or_else(|_| Value::String(input.clone())))})
        }
        QueryEvent::PermissionResolved { response } => {
            json!({"type":"permission_resolved","toolUseId":response.tool_use_id.as_str()})
        }
        QueryEvent::Error {
            message,
            error_type,
        } => {
            json!({"type":if error_type == "cancelled" {"cancelled"} else {"error"},"errorType":error_type,"message":message})
        }
        QueryEvent::Finished { .. } => json!({"type":"finished"}),
        QueryEvent::Usage {
            input_tokens,
            output_tokens,
        } => json!({"type":"usage","inputTokens":input_tokens,"outputTokens":output_tokens}),
        QueryEvent::ContextCompacted { messages, .. } => {
            json!({"type":"context_compacted","messages":messages})
        }
        _ => json!({"type":event.event_type()}),
    }
}

fn path(root: &Path, session_id: &str) -> std::path::PathBuf {
    poem_config::cache_migration::workspace_state_directory(root)
        .join("sessions")
        .join(session_id)
        .join("agent-events.jsonl")
}

pub fn save_owner(root: &Path, session_id: &str, parent_session_id: &str) -> Result<(), String> {
    let generation = poem_session::root_registry::generation(parent_session_id)?;
    save_owner_with_generation(root, session_id, parent_session_id, Some(&generation))
}
pub fn save_owner_with_generation(
    root: &Path,
    session_id: &str,
    parent_session_id: &str,
    generation: Option<&str>,
) -> Result<(), String> {
    save_owner_in_sessions(
        &poem_config::cache_migration::workspace_state_directory(root).join("sessions"),
        session_id,
        parent_session_id,
        generation,
    )
}
pub fn save_owner_in_sessions(
    sessions: &Path,
    session_id: &str,
    parent_session_id: &str,
    generation: Option<&str>,
) -> Result<(), String> {
    let _session_io = crate::session_agent_state::session_io_guard();
    let _storage = poem_config::cache_migration::storage_io_guard()?;
    if generation.is_some_and(|epoch| {
        !poem_session::root_registry::generation_is_current(parent_session_id, epoch)
    }) {
        return Err(t("cli.subagentTranscript.staleParentGeneration"));
    }
    if poem_session::root_registry::is_deleted(parent_session_id) {
        return Err(t("cli.subagentTranscript.parentSessionDeleted"));
    }
    poem_session::root_registry::validate_storage_session_id(session_id)?;
    poem_session::root_registry::validate_storage_session_id(parent_session_id)?;
    let owner = sessions.join(session_id).join("agent-owner.json");
    if let Some(existing) = read_owner_file(&owner)? {
        return if existing == parent_session_id {
            Ok(())
        } else {
            Err(t("cli.subagentTranscript.ownedByOtherParent"))
        };
    }
    std::fs::create_dir_all(
        owner
            .parent()
            .ok_or(t("cli.subagentTranscript.invalidOwnerPath"))?,
    )
    .map_err(|e| e.to_string())?;
    match OpenOptions::new().write(true).create_new(true).open(&owner) {
        Ok(mut file) => file
            .write_all(
                json!({"parentSessionId":parent_session_id})
                    .to_string()
                    .as_bytes(),
            )
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if read_owner_file(&owner)?.as_deref() == Some(parent_session_id) {
                Ok(())
            } else {
                Err(t("cli.subagentTranscript.ownedByOtherParent"))
            }
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Resolve nested worker ownership from the parent worker's durable session.
pub fn read_owner_for_task_snapshot(snapshot: &Path) -> Result<Option<String>, String> {
    let Some(session) = snapshot.ancestors().find(|ancestor| {
        ancestor
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "sessions")
    }) else {
        return Ok(None);
    };
    read_owner_file(&session.join("agent-owner.json"))
}
fn read_owner_file(owner: &Path) -> Result<Option<String>, String> {
    let bytes = match std::fs::read(owner) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(t_with_params(
                "cli.subagentTranscript.cannotReadOwner",
                &[("error", &error.to_string())],
            ));
        }
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| {
        t_with_params(
            "cli.subagentTranscript.invalidOwner",
            &[("error", &e.to_string())],
        )
    })?;
    let parent = value["parentSessionId"]
        .as_str()
        .ok_or_else(|| t("cli.subagentTranscript.invalidOwnerParentId"))?;
    poem_session::root_registry::validate_storage_session_id(parent).map_err(|e| {
        t_with_params(
            "cli.subagentTranscript.invalidOwner",
            &[("error", &e.to_string())],
        )
    })?;
    Ok(Some(parent.to_string()))
}
pub fn owner_for_task_snapshot(snapshot: &Path) -> Option<String> {
    read_owner_for_task_snapshot(snapshot).ok().flatten()
}

pub fn load_events(root: &Path, session_id: &str) -> Result<Vec<Value>, String> {
    load_events_in_sessions(
        &poem_config::cache_migration::workspace_state_directory(root).join("sessions"),
        session_id,
    )
}
pub fn load_events_in_sessions(sessions: &Path, session_id: &str) -> Result<Vec<Value>, String> {
    poem_session::root_registry::validate_storage_session_id(session_id)?;
    let bytes = match std::fs::read(sessions.join(session_id).join("agent-events.jsonl")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(t_with_params(
                "cli.subagentTranscript.cannotReadHistory",
                &[("error", &error.to_string())],
            ));
        }
    };
    parse_events(&bytes)
}

fn parse_events(bytes: &[u8]) -> Result<Vec<Value>, String> {
    // A concurrent append or a crash may leave only the last line incomplete.
    let end = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    bytes[..end]
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| {
            serde_json::from_slice(line).map_err(|error| {
                t_with_params(
                    "cli.subagentTranscript.invalidHistoryRecord",
                    &[("error", &error.to_string())],
                )
            })
        })
        .collect()
}

/// Rebuild committed message/tool history when an interrupted legacy worker
/// never reached the final transcript projection. Streaming deltas and reasoning
/// are deliberately excluded; complete tool results retain their original IDs.
pub(crate) fn messages_from_events(
    events: &[Value],
) -> Result<Option<Vec<poem_protocol::Message>>, String> {
    use poem_protocol::{ContentBlock, Message, MessageRole, ToolUseId};
    let mut history = Vec::new();
    let mut available = false;
    for event in events {
        match event["type"].as_str() {
            Some("base_history" | "context_compacted") if event.get("messages").is_some() => {
                history =
                    serde_json::from_value(event["messages"].clone()).map_err(|e| e.to_string())?;
                available = true;
            }
            Some("round_started") => {
                let prompt = event["prompt"]
                    .as_str()
                    .ok_or("Agent round has no prompt")?;
                history.push(Message::text(MessageRole::User, prompt));
                available = true;
            }
            Some("message") => {
                history.push(
                    serde_json::from_value(event["message"].clone()).map_err(|e| e.to_string())?,
                );
                available = true;
            }
            Some("tool_result") => {
                let id = event["toolUseId"]
                    .as_str()
                    .ok_or("Agent tool result has no ID")?;
                history.push(Message::new(
                    MessageRole::User,
                    vec![ContentBlock::ToolResult {
                        tool_use_id: ToolUseId::new(id).map_err(|e| e.to_string())?,
                        content: event["content"]
                            .as_str()
                            .ok_or("Agent tool result has no content")?
                            .into(),
                        is_error: event["isError"]
                            .as_bool()
                            .ok_or("Agent tool result has no status")?,
                    }],
                ));
                available = true;
            }
            _ => {}
        }
    }
    Ok(available.then_some(history))
}

pub struct AgentEventJournal {
    file: File,
    _lease: File,
    generation: Option<String>,
    parent: Option<String>,
    sequence: u64,
    round_id: String,
    terminal: bool,
}
impl AgentEventJournal {
    pub fn open(root: &Path, session_id: &str, prompt: &str) -> Result<Self, String> {
        Self::open_with_history(root, session_id, prompt, &[])
    }
    pub fn open_with_history(
        root: &Path,
        session_id: &str,
        prompt: &str,
        history: &[poem_protocol::Message],
    ) -> Result<Self, String> {
        let parent = read_owner_for_task_snapshot(&path(root, session_id))?;
        Self::open_with_parent(root, session_id, prompt, history, parent.as_deref())
    }
    pub fn open_with_parent(
        root: &Path,
        session_id: &str,
        prompt: &str,
        history: &[poem_protocol::Message],
        parent: Option<&str>,
    ) -> Result<Self, String> {
        let generation = parent
            .map(poem_session::root_registry::generation)
            .transpose()?;
        Self::open_with_generation(
            root,
            session_id,
            prompt,
            history,
            parent,
            generation.as_deref(),
        )
    }
    pub fn open_with_generation(
        root: &Path,
        session_id: &str,
        prompt: &str,
        history: &[poem_protocol::Message],
        parent: Option<&str>,
        generation: Option<&str>,
    ) -> Result<Self, String> {
        Self::open_in_sessions(
            &poem_config::cache_migration::workspace_state_directory(root).join("sessions"),
            session_id,
            prompt,
            history,
            parent,
            generation,
        )
    }
    pub fn open_in_sessions(
        sessions: &Path,
        session_id: &str,
        prompt: &str,
        history: &[poem_protocol::Message],
        parent: Option<&str>,
        generation: Option<&str>,
    ) -> Result<Self, String> {
        let _session_io = crate::session_agent_state::session_io_guard();
        if parent.zip(generation).is_some_and(|(parent, epoch)| {
            !poem_session::root_registry::generation_is_current(parent, epoch)
        }) {
            return Err(t("cli.subagentTranscript.staleParentGeneration"));
        }
        if parent.is_some_and(poem_session::root_registry::is_deleted) {
            return Err(t("cli.subagentTranscript.parentSessionDeleted"));
        }
        poem_session::root_registry::validate_storage_session_id(session_id)?;
        let journal_path = sessions.join(session_id).join("agent-events.jsonl");
        std::fs::create_dir_all(
            journal_path
                .parent()
                .ok_or_else(|| t("cli.subagentTranscript.invalidHistoryPath"))?,
        )
        .map_err(|error| error.to_string())?;
        let lease = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(journal_path.with_file_name("agent-events.writer.lock"))
            .map_err(|e| e.to_string())?;
        lease.try_lock().map_err(|e| {
            t_with_params(
                "cli.subagentTranscript.activeWriter",
                &[("error", &e.to_string())],
            )
        })?;
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(journal_path)
            .map_err(|error| error.to_string())?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        let events = parse_events(&bytes)?;
        let complete_len = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        if complete_len != bytes.len() {
            file.set_len(complete_len as u64)
                .map_err(|error| error.to_string())?;
        }
        let sequence = events
            .last()
            .and_then(|event| event["sequence"].as_u64())
            .unwrap_or(0);
        let mut journal = Self {
            file,
            _lease: lease,
            generation: generation.map(str::to_string),
            parent: parent.map(str::to_string),
            sequence,
            round_id: uuid::Uuid::new_v4().to_string(),
            terminal: true,
        };
        if events.is_empty() && !history.is_empty() {
            journal.append_locked(json!({"type":"base_history","messages":history}))?;
        }
        journal.append_locked(json!({"type":"round_started","prompt":prompt}))?;
        journal
            .file
            .sync_data()
            .map_err(|error| error.to_string())?;
        journal.terminal = false;
        Ok(journal)
    }
    pub fn append(&mut self, event: Value) -> Result<(), String> {
        let _session_io = crate::session_agent_state::session_io_guard();
        self.append_locked(event)
    }
    fn append_locked(&mut self, mut event: Value) -> Result<(), String> {
        if self
            .parent
            .as_deref()
            .zip(self.generation.as_deref())
            .is_some_and(|(parent, epoch)| {
                !poem_session::root_registry::generation_is_current(parent, epoch)
            })
        {
            return Err(t("cli.subagentTranscript.staleParentGeneration"));
        }
        if self
            .parent
            .as_deref()
            .is_some_and(poem_session::root_registry::is_deleted)
        {
            return Err(t("cli.subagentTranscript.parentSessionDeleted"));
        }
        self.sequence += 1;
        event["sequence"] = json!(self.sequence);
        event["roundId"] = json!(self.round_id);
        event["timestamp"] = json!(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64
        );
        let terminal = matches!(
            event["type"].as_str(),
            Some("round_finished" | "round_failed" | "round_cancelled")
        );
        let mut bytes = serde_json::to_vec(&event).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        self.file.write_all(&bytes).map_err(|error| {
            t_with_params(
                "cli.subagentTranscript.cannotPersistEvent",
                &[("error", &error.to_string())],
            )
        })?;
        if terminal {
            self.file.sync_data().map_err(|error| error.to_string())?;
            self.terminal = true;
        }
        Ok(())
    }
}
impl Drop for AgentEventJournal {
    fn drop(&mut self) {
        if !self.terminal {
            let _ = self.append(json!({"type":"round_failed","message":"Agent execution exited before finalization"}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_interrupted_round_replays_messages_and_results_without_reasoning_or_deltas() {
        use poem_protocol::{ContentBlock, Message, MessageRole, ToolResult, ToolUseId};
        let tool_id = ToolUseId::new("sleep-1").unwrap();
        let events = vec![
            json!({"type":"round_started","prompt":"wait for task"}),
            json!({"type":"content_delta","delta":"UNCOMMITTED_PARTIAL"}),
            json!({"type":"thinking_delta","thinking":"PRIVATE_REASONING"}),
            event_json(&QueryEvent::Message {
                message: Message::new(
                    MessageRole::Assistant,
                    vec![ContentBlock::ToolUse {
                        id: tool_id.clone(),
                        name: "Sleep".into(),
                        input_json: "{}".into(),
                    }],
                ),
            }),
            event_json(&QueryEvent::ToolFinished {
                result: ToolResult::new(tool_id.clone(), "sleep completed", false),
            }),
            json!({"type":"round_cancelled"}),
        ];
        let messages = messages_from_events(&events).unwrap().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].text_content(), "wait for task");
        assert!(
            matches!(&messages[2].content[0], ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id == &tool_id)
        );
        let text = serde_json::to_string(&messages).unwrap();
        assert!(!text.contains("UNCOMMITTED_PARTIAL"));
        assert!(!text.contains("PRIVATE_REASONING"));
        assert!(messages_from_events(&[]).unwrap().is_none());
        assert!(messages_from_events(&[json!({"type":"message","message":null})]).is_err());
    }
    #[test]
    fn cancelled_round_is_terminal_when_the_journal_closes() {
        let root = tempfile::tempdir().unwrap();
        {
            let mut journal =
                AgentEventJournal::open(root.path(), "cancelled-worker", "work").unwrap();
            journal
                .append(json!({"type":"round_cancelled","code":"0xP0003021"}))
                .unwrap();
        }
        let events = load_events(root.path(), "cancelled-worker").unwrap();
        assert_eq!(events.last().unwrap()["type"], "round_cancelled");
        assert!(!events.iter().any(|event| event["type"] == "round_failed"));
    }
    #[test]
    fn event_json_preserves_cancellation_and_failure_categories() {
        let cancelled = event_json(&QueryEvent::Error {
            message: "partial work stopped".into(),
            error_type: "cancelled".into(),
        });
        assert_eq!(cancelled["type"], "cancelled");
        assert_eq!(cancelled["errorType"], "cancelled");
        let timeout = event_json(&QueryEvent::Error {
            message: "deadline".into(),
            error_type: "timeout".into(),
        });
        assert_eq!(timeout["type"], "error");
        assert_eq!(timeout["errorType"], "timeout");
    }
    #[test]
    fn journal_retains_rounds_and_more_than_300_events() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-journal-{}", uuid::Uuid::new_v4()));
        {
            let mut journal = AgentEventJournal::open(&root, "subagent-test", "first").unwrap();
            for _ in 0..350 {
                journal
                    .append(json!({"type":"thinking_delta","thinking":"思考"}))
                    .unwrap();
            }
            journal
                .append(json!({"type":"round_failed","message":"provider failed"}))
                .unwrap();
        }
        let mut next = AgentEventJournal::open(&root, "subagent-test", "followup").unwrap();
        next.append(json!({"type":"round_finished"})).unwrap();
        drop(next);
        let events = load_events(&root, "subagent-test").unwrap();
        assert_eq!(events.len(), 354);
        assert_eq!(events[352]["prompt"], "followup");
        assert_eq!(events.last().unwrap()["sequence"], 354);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn partial_tail_is_ignored_but_corrupt_complete_records_fail() {
        assert_eq!(parse_events(b"{\"sequence\":1}\n{\"seq").unwrap().len(), 1);
        assert!(parse_events(b"not-json\n").is_err());
    }
}
