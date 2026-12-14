use poem_agent::{AgentId, AgentSpec};
use poem_cli::{
    CliContext,
    runtime::{execute_plugin_host_tool, plugin_host_tool_schemas},
};
use poem_protocol::{
    ContentBlock, Message, MessageRole, SessionId, ToolResultContentBlock, ToolUseId,
};
use poem_session::{FileSessionStore, SessionStore, Transcript};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());
struct Environment {
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}
impl Drop for Environment {
    fn drop(&mut self) {
        for (key, value) in self.previous.drain(..).rev() {
            unsafe {
                if let Some(value) = value {
                    std::env::set_var(key, value);
                } else {
                    std::env::remove_var(key);
                }
            }
        }
    }
}
struct Fixture {
    context: CliContext,
    session: SessionId,
    store: FileSessionStore,
    root: tempfile::TempDir,
    _env: Environment,
    _home: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = tempfile::tempdir().unwrap();
        let mut environment = Environment {
            previous: Vec::new(),
            _guard: guard,
        };
        for key in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "POEM_CONFIG_DIR",
            "CLAUDE_CONFIG_DIR",
        ] {
            environment.previous.push((key, std::env::var_os(key)));
            unsafe {
                std::env::set_var(key, home.path());
            }
        }
        let root = tempfile::tempdir_in(home.path()).unwrap();
        let session = SessionId::new(format!("conversation-{}", uuid::Uuid::new_v4())).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.path());
        context
            .config
            .insert("currentSessionId".into(), session.as_str().into());
        // Registry schema setup preflights shell containment; no shell is used.
        context.runtime_config.project.sandbox = Some(json!({"enabled":false}));
        context.runtime_config.project.permissions.allow = vec!["ReadAgentConversation".into()];
        let store = FileSessionStore::new(
            poem_config::cache_migration::workspace_state_directory(root.path()).join("sessions"),
        );
        Self {
            context,
            session,
            store,
            root,
            _env: environment,
            _home: home,
        }
    }
    fn handles(&self) -> poem_cli::session_agent_state::SessionAgentHandles {
        self.context
            .session_agent_state
            .handles_for_session(
                &self.session,
                poem_cli::runtime::compatible_agent_tasks_root(self.root.path(), &self.session),
            )
            .unwrap()
    }
    fn launch(&self, name: &str, parent: Option<&AgentId>) -> AgentId {
        let id = AgentId::new(name).unwrap();
        let handles = self.handles();
        // These fixtures seed supervisor records without runnable background
        // Task metadata. Real registry setup otherwise correctly fails such
        // orphaned workers during recovery before the reader is invoked.
        // Recovery itself is exercised by agent_lifecycle_process instead.
        handles
            .recovery_started
            .store(true, std::sync::atomic::Ordering::Release);
        handles
            .control_plane
            .launch(
                format!("seed-{name}"),
                parent,
                AgentSpec {
                    id: id.clone(),
                    role: "reviewer".into(),
                    prompt: "PRIVATE_LAUNCH_METADATA".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        id
    }
    fn child_session(&self, name: &str) -> SessionId {
        let parent = Some(self.session.as_str().to_string());
        SessionId::new(format!(
            "subagent-{:x}",
            Sha256::digest(serde_json::to_vec(&(parent, name)).unwrap())
        ))
        .unwrap()
    }
    fn save(&self, name: &str, messages: &[Message]) {
        self.store
            .save_transcript(
                &self.child_session(name),
                &Transcript::from_messages(messages).unwrap(),
            )
            .unwrap();
    }
    fn read(&self, context: &CliContext, input: Value) -> Result<Value, String> {
        let result =
            execute_plugin_host_tool(context, &self.session, "ReadAgentConversation", input)
                .map_err(|e| e.to_string())?;
        if result["isError"] == true {
            return Err(result.to_string());
        }
        serde_json::from_str(result["content"].as_str().unwrap()).map_err(|e| e.to_string())
    }
    fn child_context(&self, name: &str) -> CliContext {
        let mut context = self.context.clone();
        context.agent_worker_name = Some(name.into());
        context.capability_policy = Some(poem_cli::command::AgentCapabilityPolicy::default());
        context
    }
}

fn text(role: MessageRole, text: &str) -> Message {
    Message::new(role, vec![ContentBlock::Text { text: text.into() }])
}

#[test]
fn public_chat_and_operations_exclude_system_meta_reasoning_media_without_consuming_mail() {
    let f = Fixture::new();
    let agent = f.launch("reviewer", None);
    let id = ToolUseId::new("read-source").unwrap();
    f.save(
        "reviewer",
        &[
            text(MessageRole::System, "PRIVATE_SYSTEM"),
            text(MessageRole::User, "PRIVATE_META").with_meta(true),
            text(MessageRole::User, "Inspect source 中文🦀"),
            Message::new(
                MessageRole::Assistant,
                vec![
                    ContentBlock::Thinking {
                        thinking: "PRIVATE_REASONING".into(),
                        state: Some(poem_protocol::ProviderReasoningState {
                            format: "fixture".into(),
                            scope: "fixture".into(),
                            value: json!({"secret":"PRIVATE_STATE"}),
                        }),
                    },
                    ContentBlock::Text {
                        text: "I will inspect it".into(),
                    },
                    ContentBlock::ToolUse {
                        id: id.clone(),
                        name: "Read".into(),
                        input_json: r#"{"file_path":"src/lib.rs"}"#.into(),
                    },
                ],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResultBlocks {
                    tool_use_id: id,
                    is_error: false,
                    content: vec![
                        ToolResultContentBlock::Text {
                            text: "SOURCE_RESULT".into(),
                        },
                        ToolResultContentBlock::Image {
                            media_type: "image/png".into(),
                            data: "PRIVATE_IMAGE".into(),
                        },
                    ],
                }],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![
                    ContentBlock::Audio {
                        media_type: "audio/wav".into(),
                        data: "PRIVATE_AUDIO".into(),
                    },
                    ContentBlock::Document {
                        media_type: "application/pdf".into(),
                        data: "PRIVATE_DOCUMENT".into(),
                    },
                ],
            ),
            text(MessageRole::Assistant, "FINAL_REPORT"),
        ],
    );
    let h = f.handles();
    h.control_plane
        .queue_pending("queue", "unread-message", &agent, "PRIVATE_QUEUED_MESSAGE")
        .unwrap();
    let before = h.supervisor.snapshot().unwrap();
    let path = f.store.transcript_path(&f.child_session("reviewer"));
    let bytes = std::fs::read(&path).unwrap();
    let result = f.read(&f.context, json!({"agent_id":"reviewer"})).unwrap();
    assert_eq!(result["available"], true);
    assert_eq!(result["total_entries"], 5);
    assert_eq!(result["entries"][2]["kind"], "tool_use");
    assert_eq!(result["entries"][2]["tool_name"], "Read");
    assert_eq!(result["entries"][3]["tool_use_id"], "read-source");
    assert_eq!(result["entries"][3]["part_index"], 0);
    assert!(!result.to_string().contains("PRIVATE_"));
    assert_eq!(before, h.supervisor.snapshot().unwrap());
    assert_eq!(bytes, std::fs::read(path).unwrap());
    h.control_plane.complete("finished", &agent, None).unwrap();
    assert_eq!(
        f.read(&f.context, json!({"agent_id":"reviewer"})).unwrap()["status"],
        "completed"
    );
    let schema = plugin_host_tool_schemas(&f.context, &f.session).unwrap();
    let schema = schema
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "ReadAgentConversation")
        .unwrap();
    poem_mcp::validate_json_schema_instance(
        &json!({"agent_id":"reviewer"}),
        &schema["input_schema"],
    )
    .unwrap();
    assert!(poem_protocol::permission::is_read_only_tool_name(
        "ReadAgentConversation"
    ));
}

#[test]
fn unicode_continuations_are_bounded_and_changed_content_invalidates_old_snapshot() {
    let f = Fixture::new();
    f.launch("writer", None);
    let long = "中文🦀e\u{301}".repeat(4000);
    let messages = vec![
        text(MessageRole::User, &long),
        text(MessageRole::Assistant, ""),
    ];
    f.save("writer", &messages);
    let mut input = json!({"agent_id":"writer","limit":1,"max_chars":71});
    let mut reconstructed = String::new();
    let first = f.read(&f.context, input.clone()).unwrap();
    let digest = first["snapshot_id"].clone();
    loop {
        let page = f.read(&f.context, input).unwrap();
        let page_entries = page["entries"].as_array().unwrap();
        assert!(page_entries.len() <= 1);
        let chars: usize = page_entries
            .iter()
            .map(|e| e["text"].as_str().unwrap().chars().count())
            .sum();
        assert!(chars <= 71);
        for entry in page_entries {
            if entry["message_index"] == 0 {
                reconstructed.push_str(entry["text"].as_str().unwrap());
            }
        }
        if page["has_more"] == false {
            break;
        }
        input = json!({"agent_id":"writer","limit":1,"max_chars":71,"snapshot_id":page["snapshot_id"],"cursor":page["next_cursor"],"offset_chars":page["next_offset_chars"]});
    }
    assert_eq!(reconstructed, long);
    assert!(
        f.read(&f.context, json!({"agent_id":"writer","cursor":1}))
            .is_err()
    );
    assert!(
        f.read(
            &f.context,
            json!({"agent_id":"writer","cursor":0,"offset_chars":999999,"snapshot_id":digest})
        )
        .is_err()
    );
    f.save("writer", &[text(MessageRole::User, "changed")]);
    assert!(
        f.read(
            &f.context,
            json!({"agent_id":"writer","cursor":0,"snapshot_id":digest})
        )
        .unwrap_err()
        .contains("changed")
    );
    assert_eq!(
        f.read(&f.context, json!({"agent_id":"writer"})).unwrap()["entries"][0]["text"],
        "changed"
    );
}

#[test]
fn provider_metadata_cannot_bypass_response_bounds_and_hidden_changes_do_not_leak() {
    let f = Fixture::new();
    f.launch("labels", None);
    let huge = "工具🦀".repeat(2000);
    let id = ToolUseId::new(huge.clone()).unwrap();
    let messages = vec![Message::new(
        MessageRole::Assistant,
        vec![
            ContentBlock::ToolUse {
                id,
                name: huge,
                input_json: "{}".into(),
            },
            ContentBlock::ToolResult {
                tool_use_id: ToolUseId::new("plain-result").unwrap(),
                content: "recorded failure".into(),
                is_error: true,
            },
        ],
    )];
    f.save("labels", &messages);
    let first = f
        .read(&f.context, json!({"agent_id":"labels","max_chars":1}))
        .unwrap();
    let entry = &first["entries"][0];
    assert_eq!(entry["text"], "{");
    assert_eq!(entry["tool_name"].as_str().unwrap().chars().count(), 256);
    assert_eq!(entry["tool_use_id"].as_str().unwrap().chars().count(), 256);
    assert_eq!(entry["tool_name_truncated"], true);
    assert_eq!(entry["tool_use_id_truncated"], true);
    let all = f.read(&f.context, json!({"agent_id":"labels"})).unwrap();
    assert_eq!(all["entries"][1]["is_error"], true);
    let mut changed = messages.clone();
    changed.push(text(MessageRole::System, "PRIVATE_LATER_SYSTEM"));
    f.save("labels", &changed);
    let next = f.read(&f.context,json!({"agent_id":"labels","snapshot_id":first["snapshot_id"],"cursor":first["next_cursor"],"offset_chars":first["next_offset_chars"]})).unwrap();
    assert_eq!(next["snapshot_id"], first["snapshot_id"]);
    assert!(!next.to_string().contains("PRIVATE_"));
}

#[test]
fn active_caller_subtree_capabilities_permissions_and_session_isolation_are_enforced() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    f.launch("descendant", Some(&parent));
    f.launch("sibling", None);
    for name in ["parent", "descendant", "sibling"] {
        f.save(name, &[text(MessageRole::Assistant, name)]);
    }
    let caller = f.child_context("parent");
    assert_eq!(
        f.read(&caller, json!({"agent_id":"descendant"})).unwrap()["entries"][0]["text"],
        "descendant"
    );
    for target in ["parent", "sibling", "missing"] {
        assert!(f.read(&caller, json!({"agent_id":target})).is_err());
    }
    let mut limited = caller.clone();
    limited.capability_policy.as_mut().unwrap().disallowed_tools =
        vec!["ReadAgentConversation".into()];
    assert!(f.read(&limited, json!({"agent_id":"descendant"})).is_err());
    let mut denied = f.context.clone();
    denied.runtime_config.project.permissions.deny = vec!["ReadAgentConversation".into()];
    assert!(f.read(&denied, json!({"agent_id":"descendant"})).is_err());
    let mut ask = f.context.clone();
    ask.runtime_config.project.permissions.allow.clear();
    ask.runtime_config.project.permissions.ask = vec!["ReadAgentConversation".into()];
    assert!(f.read(&ask, json!({"agent_id":"descendant"})).is_err());
    let before_control = f.handles().supervisor.snapshot().unwrap();
    for timed_out in [false, true] {
        let control = poem_tools::ToolExecutionControl::new();
        if timed_out {
            control.timeout();
        } else {
            control.cancel();
        }
        assert!(
            poem_cli::runtime::execute_plugin_host_tool_with_control(
                &f.context,
                &f.session,
                "ReadAgentConversation",
                json!({"agent_id":"descendant"}),
                &control,
            )
            .is_err()
        );
    }
    assert_eq!(before_control, f.handles().supervisor.snapshot().unwrap());
    for name in [" ", "unregistered-caller"] {
        let invalid_caller = f.child_context(name);
        assert!(
            f.read(&invalid_caller, json!({"agent_id":"descendant"}))
                .is_err()
        );
    }
    f.handles()
        .control_plane
        .complete("parent-done", &parent, None)
        .unwrap();
    assert!(f.read(&caller, json!({"agent_id":"descendant"})).is_err());
    let mut other = f.context.clone();
    let other_session = SessionId::new("other-conversation").unwrap();
    other
        .config
        .insert("currentSessionId".into(), other_session.as_str().into());
    let result = execute_plugin_host_tool(
        &other,
        &other_session,
        "ReadAgentConversation",
        json!({"agent_id":"descendant"}),
    );
    assert!(result.is_err());
    let mut stale = f.context.clone();
    stale.config.insert(
        "agentSessionGeneration".into(),
        f.handles().generation.clone(),
    );
    f.context
        .session_agent_state
        .close_parent(f.session.as_str())
        .unwrap();
    assert!(f.read(&stale, json!({"agent_id":"descendant"})).is_err());
}

#[test]
fn canonical_history_survives_missing_projection_and_never_borrows_legacy_data() {
    let f = Fixture::new();
    f.launch("canonical", None);
    f.save(
        "canonical",
        &[text(MessageRole::Assistant, "CANONICAL_HISTORY")],
    );
    let session = f.child_session("canonical");
    let journal = f.store.event_log_path(&session);
    let original = std::fs::read(&journal).unwrap();
    let projection = f.store.transcript_path(&session);
    std::fs::remove_file(&projection).unwrap();
    f.store
        .save_transcript(
            &SessionId::new("subagent-canonical").unwrap(),
            &Transcript::from_messages(&[text(MessageRole::Assistant, "PRIVATE_LEGACY_HISTORY")])
                .unwrap(),
        )
        .unwrap();
    for obstructed_projection in [false, true] {
        if obstructed_projection {
            std::fs::create_dir(&projection).unwrap();
        }
        let model = f.read(&f.context, json!({"agent_id":"canonical"})).unwrap();
        assert_eq!(model["available"], true);
        assert_eq!(model["entries"][0]["text"], "CANONICAL_HISTORY");
        assert!(!model.to_string().contains("PRIVATE_"));
        let ui =
            poem_cli::agent_runtime::load_subagent_transcript_snapshot(&f.context, "canonical")
                .unwrap();
        assert_eq!(ui.session_id, session.as_str());
        assert!(
            serde_json::to_string(&ui.messages)
                .unwrap()
                .contains("CANONICAL_HISTORY")
        );
        assert!(!serde_json::to_string(&ui).unwrap().contains("PRIVATE_"));
        assert_eq!(std::fs::read(&journal).unwrap(), original);
        assert_eq!(projection.is_dir(), obstructed_projection);
        assert!(!projection.is_file());
    }
    std::fs::write(&journal, b"{invalid canonical event\n").unwrap();
    assert!(f.read(&f.context, json!({"agent_id":"canonical"})).is_err());
    assert!(
        poem_cli::agent_runtime::load_subagent_transcript_snapshot(&f.context, "canonical")
            .is_err()
    );
    assert_eq!(
        std::fs::read(&journal).unwrap(),
        b"{invalid canonical event\n"
    );
}

#[test]
fn production_receipt_wait_revokes_terminated_caller_and_keeps_queued_message_intact() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    let child = f.launch("child", Some(&parent));
    f.handles()
        .control_plane
        .queue_pending("pending", "receipt", &child, "PRIVATE_MESSAGE")
        .unwrap();
    let mut caller = f.child_context("parent");
    caller
        .runtime_config
        .project
        .permissions
        .allow
        .push("WaitAgentMessage".into());
    let invoke = |context: &CliContext, timeout| {
        execute_plugin_host_tool(
            context,
            &f.session,
            "WaitAgentMessage",
            json!({"agent_id":"child","message_id":"receipt","timeout_ms":timeout}),
        )
    };
    let initial = invoke(&caller, 0).unwrap();
    assert!(initial["content"].as_str().unwrap().contains("queued"));
    let journal = f
        .handles()
        .task_snapshot_path()
        .with_file_name("agent-supervisor.jsonl");
    let independent = poem_agent::DurableAgentSupervisor::open(&journal).unwrap();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(60));
        independent
            .commit("caller-completed", "test-host-completion", |orch| {
                orch.mark_finished(&parent)
            })
            .unwrap();
        std::fs::read(journal).unwrap()
    });
    assert!(invoke(&caller, 3000).is_err());
    let expected = writer.join().unwrap();
    assert_eq!(
        std::fs::read(
            f.handles()
                .task_snapshot_path()
                .with_file_name("agent-supervisor.jsonl")
        )
        .unwrap(),
        expected
    );
    let receipt = f
        .handles()
        .control_plane
        .pending_message_status(&child, "receipt")
        .unwrap()
        .unwrap();
    assert_eq!(receipt.delivery_attempts, 0);
    assert!(receipt.leased_at_ms.is_none() && receipt.acked_at_ms.is_none());
    let mut main_context = f.context.clone();
    main_context
        .runtime_config
        .project
        .permissions
        .allow
        .push("WaitAgentMessage".into());
    let main = invoke(&main_context, 0).unwrap();
    assert!(!main.to_string().contains("PRIVATE_MESSAGE"));
    assert!(main["content"].as_str().unwrap().contains("queued"));
}

#[test]
fn strict_arguments_missing_transcripts_and_unclaimed_legacy_history_fail_closed() {
    let f = Fixture::new();
    f.launch("no-history", None);
    let legacy = SessionId::new("subagent-no-history").unwrap();
    f.store
        .save_transcript(
            &legacy,
            &Transcript::from_messages(&[text(MessageRole::Assistant, "PRIVATE_UNOWNED_HISTORY")])
                .unwrap(),
        )
        .unwrap();
    let result = f
        .read(&f.context, json!({"agent_id":"no-history"}))
        .unwrap();
    assert_eq!(result["available"], false);
    assert_eq!(result["total_entries"], 0);
    assert!(!result.to_string().contains("PRIVATE_"));
    for input in [
        json!({"agent_id":"no-history","limit":0}),
        json!({"agent_id":"no-history","limit":51}),
        json!({"agent_id":"no-history","max_chars":16001}),
        json!({"agent_id":"no-history","max_chars":0}),
        json!({"agent_id":"no-history","cursor":-1}),
        json!({"agent_id":"no-history","cursor":1.5}),
        json!({"agent_id":"no-history","limit":null}),
        json!({"agent_id":"no-history","snapshot_id":"fake"}),
        json!({"agent_id":"no-history","snapshot_id":null}),
        json!({"agent_id":"no-history","caller":"parent"}),
        json!({"agent_id":"no-history","session_id":"other"}),
        json!({"agent_id":"no-history","workspace":"C:/"}),
        json!([]),
    ] {
        assert!(f.read(&f.context, input.clone()).is_err(), "{input}");
    }
    f.launch("../../untrusted", None);
    assert_eq!(
        f.read(&f.context, json!({"agent_id":"../../untrusted"}))
            .unwrap()["available"],
        false
    );
    let path = f.store.transcript_path(&f.child_session("no-history"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"{corrupt transcript").unwrap();
    assert!(
        f.read(&f.context, json!({"agent_id":"no-history"}))
            .is_err()
    );
}

#[test]
fn production_batch_receipt_wait_preserves_single_format_and_validates_whole_request() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    let child = f.launch("child", Some(&parent));
    let sibling = f.launch("sibling", None);
    let handles = f.handles();
    for (id, name) in [(&child, "done"), (&child, "queued"), (&sibling, "outside")] {
        handles
            .control_plane
            .queue_pending(format!("queue-{name}"), name, id, "PRIVATE_MESSAGE")
            .unwrap();
    }
    handles
        .control_plane
        .lease_next_pending("lease", &child)
        .unwrap()
        .unwrap();
    handles
        .control_plane
        .ack_pending("ack", &child, "done")
        .unwrap();
    let mut context = f.child_context("parent");
    context
        .runtime_config
        .project
        .permissions
        .allow
        .push("WaitAgentMessage".into());
    let invoke = |input| execute_plugin_host_tool(&context, &f.session, "WaitAgentMessage", input);
    let pairs = json!([
        {"agent_id":"child","message_id":"queued"},
        {"agent_id":"child","message_id":"done"}
    ]);
    let journal = handles
        .task_snapshot_path()
        .with_file_name("agent-supervisor.jsonl");
    let before = std::fs::read(&journal).unwrap();
    let any = invoke(json!({"messages":pairs,"timeout_ms":0})).unwrap();
    let any: Value = serde_json::from_str(any["content"].as_str().unwrap()).unwrap();
    assert_eq!(any["acknowledged_count"], 1);
    assert_eq!(any["all_acknowledged"], false);
    assert_eq!(any["timed_out"], false);
    assert_eq!(any["receipts"][0]["status"], "queued");
    let all = invoke(json!({"messages":pairs,"wait_for":"all","timeout_ms":0})).unwrap();
    let all: Value = serde_json::from_str(all["content"].as_str().unwrap()).unwrap();
    assert_eq!(all["timed_out"], true);
    assert_eq!(all["receipts"], any["receipts"]);
    let old = invoke(json!({"agent_id":"child","message_id":"done","timeout_ms":0})).unwrap();
    let old: Value = serde_json::from_str(old["content"].as_str().unwrap()).unwrap();
    assert_eq!(old.as_object().unwrap().len(), 15);
    assert_eq!(old["scope"], "native_agent_message_receipt");
    assert_eq!(old["acknowledged"], true);
    assert_eq!(old["target_status"], "running");
    assert_eq!(old["undeliverable"], false);
    for bad in [
        json!({"agent_id":"sibling","message_id":"outside"}),
        json!({"agent_id":"child","message_id":"missing"}),
    ] {
        let result = invoke(json!({"messages":[pairs[1],bad],"timeout_ms":0}));
        assert!(result.is_err() || result.as_ref().unwrap()["isError"] == true);
    }
    assert!(!all.to_string().contains("PRIVATE_"));
    assert_eq!(std::fs::read(&journal).unwrap(), before);
    let schema = plugin_host_tool_schemas(&context, &f.session).unwrap();
    let tool = schema
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "WaitAgentMessage")
        .unwrap();
    assert_eq!(
        tool["input_schema"]["properties"]["messages"]["maxItems"],
        32
    );
    for input in [
        json!({"agent_id":"child","message_id":"done"}),
        json!({"messages":pairs,"wait_for":"all"}),
    ] {
        poem_mcp::validate_json_schema_instance(&input, &tool["input_schema"]).unwrap();
    }
    for input in [
        json!({"messages":pairs,"agent_id":"child"}),
        json!({"agent_id":"child","message_id":"done","wait_for":"any"}),
    ] {
        assert!(poem_mcp::validate_json_schema_instance(&input, &tool["input_schema"]).is_err());
    }
}
