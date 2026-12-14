use crate::command::{
    McpInstructionsRuntimeState, SkillListingRuntimeState, skill_listing_agent_key,
};
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::{Message, SessionId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SESSION_CONTEXT_STATE_VERSION: u32 = 2;
const MIN_SUPPORTED_SESSION_CONTEXT_STATE_VERSION: u32 = 1;
const SESSION_CONTEXT_STATE_FILE: &str = "context-state.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionContextState {
    version: u32,
    #[serde(default)]
    transcript_digest: Option<String>,
    session_id: String,
    updated_at_ms: u64,
    compact_generation: u64,
    history: Vec<Message>,
    sent_skill_names_by_agent: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    suppress_next_skill_listing_by_agent: BTreeSet<String>,
    /// Version 1 compatibility. A global pending suppression is migrated to the restoring Agent.
    #[serde(default)]
    suppress_next_skill_listing: bool,
    announced_mcp_names: BTreeSet<String>,
}

impl SessionContextState {
    fn capture(
        context: &CliContext,
        session_id: &SessionId,
        history: &[Message],
        compact_generation: u64,
    ) -> Result<Self, CliError> {
        let skill_state = context
            .skill_listing_state
            .lock()
            .map_err(|_| context_state_error(t("session.skillStateLockCorrupted")))?
            .clone();
        let mcp_state = context
            .mcp_instructions_state
            .lock()
            .map_err(|_| context_state_error(t("session.mcpStateLockCorrupted")))?
            .clone();
        let updated_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;
        Ok(Self {
            version: SESSION_CONTEXT_STATE_VERSION,
            transcript_digest: transcript_digest(context, session_id),
            session_id: session_id.as_str().to_string(),
            updated_at_ms,
            compact_generation,
            history: history.to_vec(),
            sent_skill_names_by_agent: skill_state.sent_by_agent,
            suppress_next_skill_listing_by_agent: skill_state.suppress_next_by_agent,
            suppress_next_skill_listing: false,
            announced_mcp_names: mcp_state
                .announced_by_session
                .get(session_id.as_str())
                .cloned()
                .unwrap_or_default(),
        })
    }

    pub(crate) fn history(&self) -> &[Message] {
        &self.history
    }

    pub(crate) fn compact_generation(&self) -> u64 {
        self.compact_generation
    }

    pub(crate) fn apply_runtime_state(&self, context: &CliContext) -> Result<(), CliError> {
        let mut skill_state = context
            .skill_listing_state
            .lock()
            .map_err(|_| context_state_error(t("session.skillStateLockCorrupted")))?;
        let mut suppress_next_by_agent = self.suppress_next_skill_listing_by_agent.clone();
        if self.suppress_next_skill_listing {
            suppress_next_by_agent.insert(skill_listing_agent_key(context));
        }
        *skill_state = SkillListingRuntimeState {
            sent_by_agent: self.sent_skill_names_by_agent.clone(),
            suppress_next_by_agent,
        };
        drop(skill_state);

        let mut mcp_state = context
            .mcp_instructions_state
            .lock()
            .map_err(|_| context_state_error(t("session.mcpStateLockCorrupted")))?;
        *mcp_state = McpInstructionsRuntimeState::default();
        if !self.announced_mcp_names.is_empty() {
            mcp_state
                .announced_by_session
                .insert(self.session_id.clone(), self.announced_mcp_names.clone());
        }
        Ok(())
    }
}

pub(crate) fn session_context_state_path(context: &CliContext, session_id: &SessionId) -> PathBuf {
    poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
        .join("sessions")
        .join(session_id.as_str())
        .join(SESSION_CONTEXT_STATE_FILE)
}

pub(crate) fn save_session_context_state(
    context: &CliContext,
    session_id: &SessionId,
    history: &[Message],
    compact_generation: u64,
) -> Result<PathBuf, CliError> {
    let state = SessionContextState::capture(context, session_id, history, compact_generation)?;
    let path = session_context_state_path(context, session_id);
    let json = serde_json::to_string_pretty(&state).map_err(|error| {
        context_state_error(t_with_params(
            "session.serializeFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    poem_session::atomic_write_text(&path, &json).map_err(|error| {
        context_state_error(t_with_params(
            "session.writeFailed",
            &[("error", &error.to_string())],
        ))
    })?;
    Ok(path)
}

pub fn save_query_context_state(
    context: &CliContext,
    session_id: &SessionId,
    history: &[Message],
) -> Result<PathBuf, CliError> {
    let generation = restored_compact_generation(context, session_id)?;
    save_session_context_state(context, session_id, history, generation)
}

pub(crate) fn save_compacted_context_state(
    context: &CliContext,
    session_id: &SessionId,
    history: &[Message],
) -> Result<PathBuf, CliError> {
    // Never replace an existing compact checkpoint with an empty history.  An
    // empty result can only come from a failed/partial compaction and would
    // make the next resume appear to have no conversation at all.
    let path = session_context_state_path(context, session_id);
    if history.is_empty() && path.exists() {
        return Err(context_state_error(t(
            "cli.contextState.refuseOverwriteEmpty",
        )));
    }
    let generation = restored_compact_generation(context, session_id)?.saturating_add(1);
    save_session_context_state(context, session_id, history, generation)
}

fn restored_compact_generation(
    context: &CliContext,
    session_id: &SessionId,
) -> Result<u64, CliError> {
    if let Some(state) = load_session_context_state(context, session_id)? {
        return Ok(state.compact_generation());
    }
    let bundle_path =
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions")
            .join(session_id.as_str())
            .join("bundle.v1.json");
    let envelope = match poem_session::SessionBundleEnvelope::read_from(&bundle_path) {
        Ok(envelope) => envelope,
        Err(_) if !bundle_path.exists() => return Ok(0),
        Err(error) => {
            return Err(context_state_error(t_with_params(
                "session.readBundleCompressionFailed",
                &[
                    ("path", &bundle_path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )));
        }
    };
    Ok(envelope
        .bundle
        .metadata
        .get("compression")
        .and_then(|value| value.get("compactGeneration"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0))
}

fn transcript_digest(context: &CliContext, session_id: &SessionId) -> Option<String> {
    use sha2::{Digest, Sha256};
    let store = poem_session::FileSessionStore::new(
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions"),
    );
    store
        .load_transcript(session_id)
        .ok()
        .and_then(|t| t.restored_messages().ok())
        .and_then(|messages| serde_json::to_vec(&messages).ok())
        .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) fn load_session_context_state(
    context: &CliContext,
    session_id: &SessionId,
) -> Result<Option<SessionContextState>, CliError> {
    let path = session_context_state_path(context, session_id);
    let state = load_session_context_state_path(&path, session_id)?;
    if let Some(value) = &state {
        if value.transcript_digest.is_some()
            && value.transcript_digest != transcript_digest(context, session_id)
        {
            return Ok(None);
        }
    }
    Ok(state)
}

fn load_session_context_state_path(
    path: &Path,
    session_id: &SessionId,
) -> Result<Option<SessionContextState>, CliError> {
    let json = match std::fs::read_to_string(path) {
        Ok(json) => json,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(context_state_error(t_with_params(
                "session.readFailed",
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )));
        }
    };
    let state = serde_json::from_str::<SessionContextState>(&json).map_err(|error| {
        context_state_error(t_with_params(
            "session.parseFailed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ))
    })?;
    if !(MIN_SUPPORTED_SESSION_CONTEXT_STATE_VERSION..=SESSION_CONTEXT_STATE_VERSION)
        .contains(&state.version)
    {
        return Err(context_state_error(t_with_params(
            "session.unsupportedVersion",
            &[
                ("version", &state.version.to_string()),
                ("expected", &SESSION_CONTEXT_STATE_VERSION.to_string()),
            ],
        )));
    }
    if state.session_id != session_id.as_str() {
        return Err(context_state_error(t_with_params(
            "session.idMismatch",
            &[
                ("file_id", &state.session_id),
                ("requested_id", session_id.as_str()),
            ],
        )));
    }
    Ok(Some(state))
}

fn context_state_error(reason: impl Into<String>) -> CliError {
    CliError::Config {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::MessageRole;
    use tempfile::tempdir;

    #[test]
    fn shared_snapshot_is_invalidated_by_cross_frontend_history_changes() {
        use poem_session::SessionStore;
        let root = tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(root.path());
        let id = SessionId::new("shared-snapshot").unwrap();
        let store =
            poem_session::FileSessionStore::new(root.path().join(".poemai").join("sessions"));
        let full = vec![
            Message::text(MessageRole::User, "original"),
            Message::text(MessageRole::Assistant, "answer"),
        ];
        store
            .save_transcript(
                &id,
                &poem_session::Transcript::from_messages(&full).unwrap(),
            )
            .unwrap();
        let compact = vec![Message::text(MessageRole::System, "summary")];
        save_query_context_state(&context, &id, &compact).unwrap();
        assert_eq!(
            load_shared_model_history(root.path(), id.as_str())
                .unwrap()
                .unwrap()[0]
                .text_content(),
            "summary"
        );
        store
            .save_transcript(
                &id,
                &poem_session::Transcript::from_messages(&full[..1]).unwrap(),
            )
            .unwrap();
        assert!(
            load_shared_model_history(root.path(), id.as_str())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn persisted_context_keeps_opaque_reasoning_without_visible_text() {
        let root = tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(root.path());
        let session = SessionId::new("opaque-state").unwrap();
        let history = vec![Message::new(
            MessageRole::Assistant,
            vec![poem_protocol::ContentBlock::Thinking {
                thinking: String::new(),
                state: Some(poem_protocol::ProviderReasoningState {
                    format: "openai_responses".into(),
                    scope: "account-model-digest".into(),
                    value: serde_json::json!({"type":"reasoning","id":"rs_1","encrypted_content":"+/=opaque","summary":[]}),
                }),
            }],
        )];
        save_compacted_context_state(&context, &session, &history).unwrap();
        let restored = load_session_context_state(&context, &session)
            .unwrap()
            .unwrap();
        assert_eq!(restored.history(), history);
    }

    #[test]
    fn prompt_compact_reference_envelope_survives_native_save_resume_and_recompaction() {
        let root = tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(root.path());
        let session = SessionId::new("compact-reference-roundtrip").unwrap();
        let id = poem_protocol::ToolUseId::new("persisted-read").unwrap();
        let history = vec![
            Message::text(MessageRole::System, "host"),
            Message::text(MessageRole::User, "old task"),
            Message::new(
                MessageRole::Assistant,
                vec![poem_protocol::ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "Read".into(),
                    input_json: r#"{"file_path":"old.rs"}"#.into(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![poem_protocol::ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "PRIVATE ORIGINAL BODY".into(),
                    is_error: false,
                }],
            ),
            Message::text(MessageRole::Assistant, "old reply"),
            Message::text(MessageRole::User, "current task"),
        ];
        let compacted = poem_core::compact_summarize::apply_model_compact_messages_for_model(
            "gpt-5",
            history,
            1,
            "first summary",
            None,
        )
        .unwrap();
        save_compacted_context_state(&context, &session, &compacted).unwrap();
        let restored = load_session_context_state(&context, &session)
            .unwrap()
            .unwrap();
        assert_eq!(restored.history(), compacted);
        assert_eq!(restored.compact_generation(), 1);
        let hint = restored
            .history()
            .iter()
            .find(|m| m.is_meta && m.text_content().contains("poem.compact.references"))
            .unwrap();
        assert_eq!(hint.content.len(), 2);
        let mut again = restored.history().to_vec();
        again.push(Message::text(MessageRole::Assistant, "current reply"));
        again.push(Message::text(MessageRole::User, "next task"));
        let again = poem_core::compact_summarize::apply_model_compact_messages_for_model(
            "gemini-2.5-pro",
            again,
            1,
            "second summary",
            None,
        )
        .unwrap();
        let hint = again
            .iter()
            .find(|m| m.is_meta && m.text_content().contains("poem.compact.references"))
            .unwrap();
        assert!(hint.text_content().contains("old.rs"));
        assert!(hint.text_content().contains("carried_reference_hint"));
        assert!(
            !again
                .iter()
                .any(|m| m.text_content().contains("PRIVATE ORIGINAL BODY"))
        );
        save_compacted_context_state(&context, &session, &again).unwrap();
        let restored = load_session_context_state(&context, &session)
            .unwrap()
            .unwrap();
        assert_eq!(restored.history(), again);
        assert_eq!(restored.compact_generation(), 2);
    }

    #[test]
    fn prompt_local_reference_data_only_round_trips_before_model_binding() {
        let root = tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(root.path());
        let session = SessionId::new("local-reference-data-only").unwrap();
        let id = poem_protocol::ToolUseId::new("local-persist-read").unwrap();
        let history = vec![
            Message::text(MessageRole::System, "host"),
            Message::text(MessageRole::User, "old task"),
            Message::new(
                MessageRole::Assistant,
                vec![poem_protocol::ContentBlock::ToolUse {
                    id: id.clone(),
                    name: "Read".into(),
                    input_json: r#"{"file_path":"old.rs"}"#.into(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![poem_protocol::ContentBlock::ToolResult {
                    tool_use_id: id,
                    content: "PRIVATE OLD BODY ".repeat(2_000),
                    is_error: false,
                }],
            ),
            Message::text(MessageRole::Assistant, "old response"),
            Message::text(MessageRole::User, "current task"),
        ];
        let history = poem_core::compact::ContextCompactor::new(
            1,
            1,
            poem_core::compact::CompactStrategy::Truncate,
        )
        .compact(history);
        let hint = history
            .iter()
            .find(|m| m.is_meta && m.text_content().contains("poem.compact.references"))
            .unwrap();
        assert_eq!(hint.content.len(), 1);
        assert!(hint.text_content().contains("local_transform"));
        assert!(!hint.text_content().contains("### Source:"));
        save_compacted_context_state(&context, &session, &history).unwrap();
        let restored = load_session_context_state(&context, &session)
            .unwrap()
            .unwrap();
        assert_eq!(restored.history(), history);
        assert!(
            !restored
                .history()
                .iter()
                .any(|m| m.text_content().contains("PRIVATE OLD BODY"))
        );
    }

    #[test]
    fn compact_context_state_round_trips_history_and_dynamic_prompt_state() {
        let temp = tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("context-state-roundtrip").unwrap();
        context
            .skill_listing_state
            .lock()
            .unwrap()
            .sent_by_agent
            .entry(String::new())
            .or_default()
            .insert("planner".to_string());
        context
            .mcp_instructions_state
            .lock()
            .unwrap()
            .announced_by_session
            .entry(session_id.as_str().to_string())
            .or_default()
            .insert("filesystem".to_string());
        let history = vec![Message::text(MessageRole::System, "compacted summary")];

        save_compacted_context_state(&context, &session_id, &history).unwrap();

        let restored_context = CliContext::snapshot().with_workspace_root(temp.path());
        let state = load_session_context_state(&restored_context, &session_id)
            .unwrap()
            .unwrap();
        state.apply_runtime_state(&restored_context).unwrap();
        assert_eq!(state.history(), history);
        assert_eq!(state.compact_generation(), 1);
        assert!(
            restored_context
                .skill_listing_state
                .lock()
                .unwrap()
                .sent_by_agent[""]
                .contains("planner")
        );
        assert!(
            restored_context
                .mcp_instructions_state
                .lock()
                .unwrap()
                .announced_by_session[session_id.as_str()]
            .contains("filesystem")
        );
    }

    #[test]
    fn corrupt_context_state_fails_closed() {
        let temp = tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("context-state-corrupt").unwrap();
        let path = session_context_state_path(&context, &session_id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not-json").unwrap();

        let error = load_session_context_state(&context, &session_id).unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
    }

    #[test]
    fn compact_uses_imported_bundle_generation_as_baseline() {
        let temp = tempdir().unwrap();
        let context = CliContext::snapshot().with_workspace_root(temp.path());
        let session_id = SessionId::new("context-state-imported-generation").unwrap();
        let mut bundle =
            poem_session::SessionBundleV1::new(&session_id, poem_session::Transcript::default());
        bundle.metadata = serde_json::json!({
            "compression": {"compactGeneration": 4}
        });
        let envelope = poem_session::SessionBundleEnvelope::seal(bundle).unwrap();
        let bundle_path = session_context_state_path(&context, &session_id)
            .parent()
            .unwrap()
            .join("bundle.v1.json");
        envelope.write_to(bundle_path).unwrap();

        save_compacted_context_state(&context, &session_id, &[]).unwrap();

        let restored = load_session_context_state(&context, &session_id)
            .unwrap()
            .unwrap();
        assert_eq!(restored.compact_generation(), 5);
    }

    #[test]
    fn version_one_global_skill_suppression_migrates_to_restoring_agent() {
        let temp = tempdir().unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(temp.path());
        context.agent_worker_name = Some("child-reviewer".to_string());
        let session_id = SessionId::new("context-state-v1-migration").unwrap();
        let path = session_context_state_path(&context, &session_id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({
                "version": 1,
                "session_id": session_id.as_str(),
                "updated_at_ms": 1,
                "compact_generation": 0,
                "history": [],
                "sent_skill_names_by_agent": {},
                "suppress_next_skill_listing": true,
                "announced_mcp_names": []
            })
            .to_string(),
        )
        .unwrap();

        let state = load_session_context_state(&context, &session_id)
            .unwrap()
            .unwrap();
        state.apply_runtime_state(&context).unwrap();

        let skill_state = context.skill_listing_state.lock().unwrap();
        assert!(
            skill_state
                .suppress_next_by_agent
                .contains("child-reviewer")
        );
        assert!(!skill_state.suppress_next_by_agent.contains(""));
    }
}

/// The shared model snapshot is independent of each frontend's display rows.
pub fn load_shared_model_history(
    workspace: &Path,
    session_id: &str,
) -> Result<Option<Vec<Message>>, String> {
    let context = CliContext::snapshot().with_workspace_root(workspace.to_path_buf());
    let id = SessionId::new(session_id.to_string()).map_err(|e| e.to_string())?;
    load_session_context_state(&context, &id)
        .map(|state| state.map(|s| s.history))
        .map_err(|e| e.to_string())
}

pub fn refresh_shared_model_history(workspace: &Path, session_id: &str) -> Result<(), String> {
    let context = CliContext::snapshot().with_workspace_root(workspace.to_path_buf());
    let id = SessionId::new(session_id.to_string()).map_err(|e| e.to_string())?;
    let path = session_context_state_path(&context, &id);
    if let Some(mut state) =
        load_session_context_state_path(&path, &id).map_err(|e| e.to_string())?
    {
        state.transcript_digest = transcript_digest(&context, &id);
        let json = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
        poem_session::atomic_write_text(&path, &json).map_err(|e| e.to_string())?;
    }
    Ok(())
}
