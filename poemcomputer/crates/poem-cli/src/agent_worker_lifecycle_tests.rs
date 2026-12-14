use super::tests::{agent_definition_with_mcp, request_with_agent_definition};
use super::*;
use poem_protocol::{ToolUse, ToolUseId};
use poem_tools::Tool;

fn call(name: &str, invocation: &str, target: &AgentId) -> ToolUse {
    ToolUse::new(
        ToolUseId::new(invocation).unwrap(),
        name,
        serde_json::json!({"agent_id":target.as_str()}).to_string(),
    )
    .unwrap()
}

fn wait_until(description: &str, condition: impl Fn() -> bool) {
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(std::time::Instant::now() < until, "{description}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn running_child_receives_mail_between_tools_writes_result_and_reports_to_parent() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("hello.txt"),
        "one\ntwo\nthree\nfour\nfive\n",
    )
    .unwrap();
    let tool_response = |id: &str, name: &str, input: serde_json::Value| {
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            serde_json::json!({"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{
            "index":0,"id":id,"type":"function","function":{"name":name,"arguments":input.to_string()}
        }]},"finish_reason":"tool_calls"}]})
        )
    };
    let responses = vec![
        tool_response("sleep-1", "Sleep", serde_json::json!({"duration_ms":1})),
        tool_response(
            "read-1",
            "Read",
            serde_json::json!({"file_path":"hello.txt"}),
        ),
        tool_response(
            "write-1",
            "Write",
            serde_json::json!({"file_path":"subagent_result.md","content":"subagent done; 5 lines\n"}),
        ),
        tool_response(
            "read-2",
            "Read",
            serde_json::json!({"file_path":"subagent_result.md"}),
        ),
        tool_response(
            "report-1",
            "SendMessage",
            serde_json::json!({"to":"parent","message":"Read and Write completed: 5 lines","summary":"done"}),
        ),
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            serde_json::json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"CHILD_TASK_COMPLETE"},"finish_reason":"stop"}]})
        ),
    ];
    let (endpoint, server) =
        crate::memos_openai_runtime::stream_http_tests::server_sequence(responses);
    let mut context = CliContext::snapshot().with_workspace_root(root.path());
    context.runtime_config.project.api.provider = Some("openai".into());
    context.runtime_config.project.api.format = "openai".into();
    context.runtime_config.project.api.base_url = Some(endpoint);
    context.runtime_config.project.api.api_key = Some("fixture-only".into());
    context.runtime_config.project.api.model = Some("fixture-mailbox".into());
    context.runtime_config.project.api.retry_count = Some(0);
    context.runtime_config.project.api.timeout_ms = Some(5000);
    context.runtime_config.project.sandbox = Some(serde_json::json!({"enabled":false}));
    context.runtime_config.project.permissions.allow = vec![
        "Sleep".into(),
        "Read".into(),
        "Write".into(),
        "SendMessage".into(),
    ];
    let session = SessionId::new(format!("live-mailbox-{}", uuid::Uuid::new_v4())).unwrap();
    context
        .config
        .insert("currentSessionId".into(), session.as_str().into());
    let handles = crate::runtime::runtime_agent_session_handles(&context, &session).unwrap();
    let plane = handles.control_plane.clone();
    let agent = AgentId::new("waiting-child").unwrap();
    let callback_agent = agent.clone();
    let fanout = crate::session_agent_state::SendMessageToAgentsTool(
        handles.clone(),
        crate::session_agent_state::AgentToolScope::for_context(&context).unwrap(),
    );
    let receipt_id = Arc::new(Mutex::new(None::<String>));
    let callback_receipt_id = receipt_id.clone();
    let failures = Arc::new(Mutex::new(Vec::new()));
    let callback_failures = failures.clone();
    let checkpoint_context = context.clone();
    let checkpoint_handles = handles.clone();
    let saw_live_history = Arc::new(AtomicBool::new(false));
    let saw_history = saw_live_history.clone();
    let executor = SubagentQueryExecutor::from_cli_core_with_callback(Some(Arc::new(
        move |event| {
            if let QueryEvent::ToolStarted { tool_use } = event {
                if tool_use.name == "Sleep" {
                    let call = ToolUse::new(
                        ToolUseId::new("fanout-live-task").unwrap(),
                        "SendMessageToAgents",
                        serde_json::json!({"message":"NOW_READ_WRITE_AND_REPORT"}).to_string(),
                    )
                    .unwrap();
                    let result: serde_json::Value =
                        serde_json::from_str(&fanout.execute(&call).unwrap().result.content)
                            .unwrap();
                    assert_eq!(result["queued_count"], 1);
                    *callback_receipt_id.lock().unwrap() = Some(
                        result["recipients"][0]["message_id"]
                            .as_str()
                            .unwrap()
                            .into(),
                    );
                }
                if tool_use.name == "Write" {
                    let id = callback_receipt_id.lock().unwrap().clone().unwrap();
                    let receipt = plane
                        .pending_message_status(&callback_agent, &id)
                        .unwrap()
                        .unwrap();
                    assert!(receipt.leased_at_ms.is_some());
                    assert!(
                        receipt.acked_at_ms.is_none(),
                        "delivery cannot claim query completion"
                    );
                    let history = load_scoped_agent_conversation(
                        &checkpoint_context,
                        &checkpoint_handles,
                        &callback_agent,
                    )
                    .unwrap()
                    .unwrap();
                    assert!(history.iter().any(|message| message.content.iter().any(|block| matches!(block, ContentBlock::ToolUse { name, .. } if name == "Sleep"))));
                    saw_history.store(true, Ordering::SeqCst);
                }
            }
            if let QueryEvent::ToolFinished { result } = event {
                if result.is_error {
                    callback_failures
                        .lock()
                        .unwrap()
                        .push(result.content.clone());
                }
            }
        },
    )));
    let runtime = CliAgentRuntime::new_with_control_plane_and_cancellations(
        scoped_agent_context(Arc::new(context.clone()), &handles),
        handles.task_manager.clone(),
        handles.control_plane.clone(),
        Some(handles.output_store.clone()),
        handles.task_snapshot_path(),
        Arc::new(executor),
        handles.recovery_started.clone(),
        handles.active_agent_cancellations(),
    );
    let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
    request.name = agent.as_str().into();
    request.prompt = "Wait for the controller task, then Read hello.txt, Write and verify subagent_result.md and SendMessage to parent.".into();
    request.run_in_background = true;
    request.allowed_tools = Some(vec![
        "Sleep".into(),
        "Read".into(),
        "Write".into(),
        "SendMessage".into(),
    ]);
    runtime.launch_agent(&request).unwrap();
    wait_until("live mailbox child did not settle", || {
        handles
            .supervisor
            .snapshot()
            .unwrap()
            .runs
            .iter()
            .any(|run| run.spec.id == agent && run.is_terminal())
    });
    wait_until("worker did not release lifecycle lock", || {
        !handles.has_live_agent(&agent)
    });
    let snapshot = handles.supervisor.snapshot().unwrap();
    let run = snapshot
        .runs
        .iter()
        .find(|run| run.spec.id == agent)
        .unwrap();
    assert_eq!(
        run.status,
        poem_agent::AgentStatus::Finished,
        "{:?}",
        run.error
    );
    assert!(
        failures.lock().unwrap().is_empty(),
        "{:?}",
        failures.lock().unwrap()
    );
    assert!(saw_live_history.load(Ordering::SeqCst));
    let receipt = handles
        .control_plane
        .pending_message_status(&agent, receipt_id.lock().unwrap().as_ref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(receipt.delivery_attempts, 1);
    assert!(receipt.acked_at_ms.is_some());
    assert_eq!(
        std::fs::read_to_string(root.path().join("subagent_result.md")).unwrap(),
        "subagent done; 5 lines\n"
    );
    assert_eq!(snapshot.main_reports.len(), 1);
    assert!(snapshot.main_reports[0].content.contains("5 lines"));
    let wire = server.join().unwrap();
    assert_eq!(
        wire.matches("POST ").count(),
        6,
        "no extra query may rerun the queued task"
    );
    assert!(wire.contains("NOW_READ_WRITE_AND_REPORT"));
    assert!(wire.contains("Agent mailbox delivery"));
}

#[test]
fn cancelled_query_keeps_live_history_and_recovery_delivers_task_before_old_wait_prompt() {
    let root = tempfile::tempdir().unwrap();
    let mut context = CliContext::snapshot().with_workspace_root(root.path());
    let session = SessionId::new(format!("cancel-checkpoint-{}", uuid::Uuid::new_v4())).unwrap();
    context
        .config
        .insert("currentSessionId".into(), session.as_str().into());
    let handles = crate::runtime::runtime_agent_session_handles(&context, &session).unwrap();
    let context = scoped_agent_context(Arc::new(context), &handles);
    let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
    request.name = "cancelled-waiter".into();
    request.prompt = "ORIGINAL_WAIT_INSTRUCTION".into();
    request.run_in_background = true;
    let agent = AgentId::new(&request.name).unwrap();
    handles
        .control_plane
        .launch(
            "launch",
            None,
            agent_spec_from_launch_request(&request, agent.clone()),
        )
        .unwrap();
    let plane = handles.control_plane.clone();
    let callback_agent = agent.clone();
    let executor = SubagentQueryExecutor {
        run: Arc::new(move |_, _, _, _, _, _, callback| {
            let callback = callback.unwrap();
            callback(&QueryEvent::Message {
                message: Message::new(
                    MessageRole::Assistant,
                    vec![ContentBlock::ToolUse {
                        id: poem_protocol::ToolUseId::new("sleep-before-interrupt").unwrap(),
                        name: "Sleep".into(),
                        input_json: "{\"duration_ms\":1}".into(),
                    }],
                ),
            });
            callback(&QueryEvent::ToolFinished {
                result: poem_protocol::ToolResult::new(
                    poem_protocol::ToolUseId::new("sleep-before-interrupt").unwrap(),
                    "Slept for 1ms.",
                    false,
                ),
            });
            plane
                .queue_pending(
                    "queue-before-interrupt",
                    "resume-task",
                    &callback_agent,
                    "RUN_QUEUED_TASK",
                )
                .unwrap();
            Err(CliError::Cancelled)
        }),
    };
    assert!(matches!(
        run_background_agent_lifecycle(
            &context,
            &executor,
            &handles.control_plane,
            &request,
            &agent,
            None,
            QueryControl::default(),
            false
        ),
        Err(CliError::Cancelled)
    ));
    let session = subagent_session_id(&context, &agent).unwrap();
    let history = load_subagent_history(&context, &session).unwrap().unwrap();
    assert!(
        history
            .iter()
            .any(|message| message.text_content() == "ORIGINAL_WAIT_INSTRUCTION")
    );
    assert!(history.iter().any(|message| message.content.iter().any(|block| matches!(block,
        ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id.as_str() == "sleep-before-interrupt"))));
    let executor = SubagentQueryExecutor {
        run: Arc::new(move |child, _, prompt, mut history, _, _, _| {
            assert_eq!(
                prompt, "RUN_QUEUED_TASK",
                "recovery must not rerun the initial waiting prompt"
            );
            assert!(
                child
                    .agent_round_mailbox
                    .as_ref()
                    .unwrap()
                    .messages()
                    .unwrap()
                    .is_empty(),
                "initial delivery must not be injected twice"
            );
            history.push(Message::text(MessageRole::User, prompt));
            let answer = Message::text(MessageRole::Assistant, "RECOVERED_TASK_RESULT");
            history.push(answer.clone());
            Ok((vec![QueryEvent::Message { message: answer }], history))
        }),
    };
    run_background_agent_lifecycle(
        &context,
        &executor,
        &handles.control_plane,
        &request,
        &agent,
        None,
        QueryControl::default(),
        true,
    )
    .unwrap();
    let receipt = handles
        .control_plane
        .pending_message_status(&agent, "resume-task")
        .unwrap()
        .unwrap();
    assert!(receipt.acked_at_ms.is_some());
    assert_eq!(receipt.delivery_attempts, 1);
}

#[test]
fn worker_interrupt_resume_uses_registered_tools_retained_chat_and_one_real_http_round() {
    let root = tempfile::tempdir().unwrap();
    let answer = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({
            "choices":[{"index":0,"delta":{"role":"assistant","content":"RESUMED_RESULT"},"finish_reason":"stop"}]
        })
    );
    let (endpoint, server) =
        crate::memos_openai_runtime::stream_http_tests::server_sequence(vec![answer]);
    let mut context = CliContext::snapshot().with_workspace_root(root.path());
    context.runtime_config.project.api.provider = Some("openai".into());
    context.runtime_config.project.api.format = "openai".into();
    context.runtime_config.project.api.base_url = Some(endpoint);
    context.runtime_config.project.api.api_key = Some("fixture-only".into());
    context.runtime_config.project.api.model = Some("fixture-control".into());
    context.runtime_config.project.api.retry_count = Some(0);
    context.runtime_config.project.api.timeout_ms = Some(5000);
    context.capability_policy = Some(AgentCapabilityPolicy {
        allowed_tools: Some(vec![
            "InterruptAgent".into(),
            "ResumeAgent".into(),
            "SendMessage".into(),
            "Read".into(),
        ]),
        ..Default::default()
    });
    let session = SessionId::new(format!("worker-control-{}", uuid::Uuid::new_v4())).unwrap();
    context
        .config
        .insert("currentSessionId".into(), session.as_str().into());
    let registry = crate::runtime::try_default_tool_registry(&context, &session, None).unwrap();
    let handles = crate::runtime::runtime_agent_session_handles(&context, &session).unwrap();
    let (entered, entry) = std::sync::mpsc::channel();
    let (cancelled, cancellation) = std::sync::mpsc::channel();
    let (release, gate) = std::sync::mpsc::channel();
    let gate = Mutex::new(gate);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let executor = SubagentQueryExecutor {
        run: Arc::new(move |_, _, prompt, mut history, _, control, _| {
            observed.fetch_add(1, Ordering::SeqCst);
            entered.send(()).unwrap();
            wait_until("live query was not interrupted", || {
                control.cancellation_token.is_cancelled()
            });
            cancelled.send(()).unwrap();
            gate.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(8))
                .unwrap();
            let assistant = Message::text(MessageRole::Assistant, "RETAINED_CHILD_CHAT");
            history.push(Message::text(MessageRole::User, prompt));
            history.push(assistant.clone());
            Ok((vec![QueryEvent::Message { message: assistant }], history))
        }),
    };
    let runtime = CliAgentRuntime::new_with_control_plane_and_cancellations(
        scoped_agent_context(Arc::new(context.clone()), &handles),
        handles.task_manager.clone(),
        handles.control_plane.clone(),
        Some(handles.output_store.clone()),
        handles.task_snapshot_path(),
        Arc::new(executor),
        handles.recovery_started.clone(),
        handles.active_agent_cancellations(),
    );
    let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
    request.name = "controlled-worker".into();
    request.prompt = "ORIGINAL_CHILD_REQUEST".into();
    request.run_in_background = true;
    request.allowed_tools = Some(vec!["Read".into()]);
    request.model = Some("fixture-control".into());
    runtime.launch_agent(&request).unwrap();
    let agent = AgentId::new(&request.name).unwrap();
    entry.recv_timeout(Duration::from_secs(6)).unwrap();
    let original = handles
        .supervisor
        .snapshot()
        .unwrap()
        .runs
        .into_iter()
        .find(|run| run.spec.id == agent)
        .unwrap()
        .started_at_ms;
    let pause = call("InterruptAgent", "pause-1", &agent);
    let resume = call("ResumeAgent", "resume-1", &agent);
    for invocation in [&pause, &resume] {
        assert!(!registry.is_safe_read_only(invocation));
        assert!(
            registry
                .find(&invocation.name)
                .unwrap()
                .requires_permission(invocation)
        );
        assert!(!poem_protocol::permission::is_read_only_tool_name(
            &invocation.name
        ));
    }
    let paused = registry.execute(&pause).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&paused.result.content).unwrap()["status"],
        "waiting"
    );
    cancellation.recv_timeout(Duration::from_secs(4)).unwrap();
    assert!(
        registry.execute(&resume).is_err(),
        "cannot resume an old query still holding its lifecycle lock"
    );
    release.send(()).unwrap();
    wait_until("interrupted worker never exited", || {
        !handles.has_live_agent(&agent)
    });
    assert_eq!(
        handles.control_plane.snapshot(&agent).unwrap().state,
        poem_agent::ControlAgentState::Suspended
    );
    let task = TaskId::new(agent.as_str()).unwrap();
    assert_eq!(
        handles
            .task_manager
            .lock()
            .unwrap()
            .get(&task)
            .unwrap()
            .status,
        poem_task::TaskStatus::Running
    );
    runtime.recover_background_workers_for(Some(&agent));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "automatic recovery must not execute paused Agents"
    );
    let send=ToolUse::new(ToolUseId::new("queued-while-paused").unwrap(),"SendMessage",
        serde_json::json!({"to":agent.as_str(),"message":"QUEUED_RESUME_INSTRUCTION","summary":"continue"}).to_string()).unwrap();
    let receipt: serde_json::Value =
        serde_json::from_str(&registry.execute(&send).unwrap().result.content).unwrap();
    let message_id = receipt["message_id"].as_str().unwrap();
    assert_eq!(
        handles.control_plane.snapshot(&agent).unwrap().state,
        poem_agent::ControlAgentState::Suspended
    );
    assert!(
        handles
            .control_plane
            .pending_message_status(&agent, message_id)
            .unwrap()
            .unwrap()
            .acked_at_ms
            .is_none()
    );
    // Leave the retry check independent of provider completion and elapsed time.
    registry.execute(&resume).unwrap();
    registry.execute(&pause).unwrap();
    assert_ne!(
        handles.control_plane.snapshot(&agent).unwrap().state,
        poem_agent::ControlAgentState::Suspended,
        "old interrupt replay must not cancel resumed work"
    );
    wait_until("resumed Agent did not finish", || {
        handles.control_plane.snapshot(&agent).unwrap().state
            == poem_agent::ControlAgentState::Completed
    });
    let status = handles
        .control_plane
        .pending_message_status(&agent, message_id)
        .unwrap()
        .unwrap();
    assert_eq!(status.delivery_attempts, 1);
    assert!(status.acked_at_ms.is_some());
    assert_eq!(
        handles
            .task_manager
            .lock()
            .unwrap()
            .get(&task)
            .unwrap()
            .status,
        poem_task::TaskStatus::Finished
    );
    let run = handles
        .supervisor
        .snapshot()
        .unwrap()
        .runs
        .into_iter()
        .find(|run| run.spec.id == agent)
        .unwrap();
    assert_eq!(run.started_at_ms, original);
    assert!(run.output.contains("RESUMED_RESULT"));
    let wire = server.join().unwrap();
    assert!(wire.contains("RETAINED_CHILD_CHAT"));
    assert!(wire.contains("ORIGINAL_CHILD_REQUEST"));
    assert!(wire.contains("QUEUED_RESUME_INSTRUCTION"));
    assert!(!wire.contains(poem_session::CONTINUE_FROM_INTERRUPTION_PROMPT));
    assert_eq!(wire.matches("POST ").count(), 1);
}

#[test]
fn worker_interrupt_tools_enforce_scope_metadata_control_and_replay_boundaries() {
    use crate::session_agent_state::{AgentToolScope, InterruptAgentTool, ResumeAgentTool};
    let root = tempfile::tempdir().unwrap();
    let context = CliContext::snapshot().with_workspace_root(root.path());
    let session = SessionId::new(format!("worker-control-scope-{}", uuid::Uuid::new_v4())).unwrap();
    let handles = context
        .session_agent_state
        .handles_for_session(&session, root.path().join("tasks"))
        .unwrap();
    let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
    request.run_in_background = true;
    let parent = AgentId::new("parent").unwrap();
    let child = AgentId::new(&request.name).unwrap();
    handles
        .control_plane
        .launch(
            "parent",
            None,
            agent_spec_from_launch_request(&request, parent.clone()),
        )
        .unwrap();
    handles
        .control_plane
        .launch(
            "child",
            Some(&parent),
            agent_spec_from_launch_request(&request, child.clone()),
        )
        .unwrap();
    let scope = AgentToolScope::for_context(&context).unwrap();
    let interrupt = InterruptAgentTool(handles.clone(), scope.clone());
    let pause = call("InterruptAgent", "pause", &child);
    assert!(
        interrupt.execute(&pause).is_err(),
        "missing background launch metadata must reject interruption"
    );
    {
        let mut tasks = handles.task_manager.lock().unwrap();
        tasks
            .create_local_agent_for_lifecycle(
                TaskId::new(child.as_str()).unwrap(),
                "test",
                "test",
                true,
                true,
            )
            .unwrap();
        tasks
            .set_metadata(
                &TaskId::new(child.as_str()).unwrap(),
                "agentLaunchRequest",
                serde_json::to_value(&request).unwrap(),
            )
            .unwrap();
    }
    let control = poem_tools::ToolExecutionControl::new();
    control.cancel();
    assert!(matches!(
        interrupt.execute_with_control(&pause, &control),
        Err(ToolError::Cancelled)
    ));
    assert_eq!(
        handles.control_plane.snapshot(&child).unwrap().state,
        poem_agent::ControlAgentState::Running
    );
    interrupt.execute(&pause).unwrap();
    let mut child_context = context.clone();
    child_context.agent_worker_name = Some(parent.as_str().into());
    let child_scope = AgentToolScope::for_context(&child_context).unwrap();
    let child_tool = InterruptAgentTool(handles.clone(), child_scope);
    assert!(
        child_tool
            .execute(&call("InterruptAgent", "self", &parent))
            .is_err()
    );
    assert!(child_tool.execute(&pause).is_ok());
    handles
        .control_plane
        .resume_worker("resume-previous", None, &child)
        .unwrap();
    interrupt.execute(&pause).unwrap();
    assert_eq!(
        handles.control_plane.snapshot(&child).unwrap().state,
        poem_agent::ControlAgentState::Running
    );
    handles
        .control_plane
        .interrupt_worker("pause-again", None, &child)
        .unwrap();
    let locked_resume = ResumeAgentTool(handles.clone(), scope.clone(), Arc::new(context.clone()));
    let external = DurableAgentSupervisor::open(handles.supervisor.journal_path()).unwrap();
    external
        .with_agent_worker_lock(&child, || {
            let started = std::time::Instant::now();
            assert!(
                locked_resume
                    .execute(&call("ResumeAgent", "contended-resume", &child))
                    .is_err()
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "resume must not wait under session I/O for an external worker"
            );
        })
        .unwrap();
    assert_eq!(
        handles.control_plane.snapshot(&child).unwrap().state,
        poem_agent::ControlAgentState::Suspended
    );
    for input in [
        r#"{"agent_id":"agent-1","caller":"parent"}"#,
        r#"[]"#,
        r#"{"agent_id":null}"#,
    ] {
        assert!(
            interrupt
                .execute(&ToolUse::new(ToolUseId::generated(), "InterruptAgent", input).unwrap())
                .is_err()
        );
    }
    let resume_call = call("ResumeAgent", "resume-old", &child);
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"poem.worker-control.v1\0");
    hash.update([0]);
    for part in ["ResumeAgent", "", resume_call.id.as_str(), child.as_str()] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    let event = format!("agent-worker-control:{:x}", hash.finalize());
    handles
        .control_plane
        .resume_worker(&event, None, &child)
        .unwrap();
    handles
        .control_plane
        .interrupt_worker("later-pause", None, &child)
        .unwrap();
    let resume = ResumeAgentTool(handles.clone(), scope, Arc::new(context.clone()));
    let replay: serde_json::Value =
        serde_json::from_str(&resume.execute(&resume_call).unwrap().result.content).unwrap();
    assert_eq!(replay["recovery_requested"], false);
    assert_eq!(replay["status"], "waiting");
    assert!(!handles.has_live_agent(&child));
    let cancelled_resume = poem_tools::ToolExecutionControl::new();
    cancelled_resume.cancel();
    assert!(matches!(
        resume.execute_with_control(&call("ResumeAgent", "cancelled", &child), &cancelled_resume),
        Err(ToolError::Cancelled)
    ));
    let host_queue = queue_or_reopen_agent_followup_in_session(
        &handles,
        &child,
        "host-message",
        "host instruction",
    )
    .unwrap();
    assert!(
        !host_queue,
        "queueing a message must not reopen a paused Agent"
    );
    assert_eq!(
        handles.control_plane.snapshot(&child).unwrap().state,
        poem_agent::ControlAgentState::Suspended
    );
    handles
        .control_plane
        .cancel("retire-parent", &parent)
        .unwrap();
    assert!(child_tool.execute(&pause).is_err());
    // The host API also enforces bound child identity, even before scheduling.
    assert!(resume_agent_in_session(Arc::new(child_context), &handles, &parent).is_err());
    poem_session::root_registry::advance_generation(&handles.owner_session_id).unwrap();
    assert!(interrupt.execute(&pause).is_err());
}

#[test]
fn suspended_durable_state_stops_an_independent_query_without_terminal_cancellation() {
    let root = tempfile::tempdir().unwrap();
    let plane = Arc::new(DurableAgentControlPlane::with_defaults(Arc::new(
        DurableAgentSupervisor::open(root.path().join("agents.jsonl")).unwrap(),
    )));
    let request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
    let id = AgentId::new(&request.name).unwrap();
    plane
        .launch(
            "launch",
            None,
            agent_spec_from_launch_request(&request, id.clone()),
        )
        .unwrap();
    let (query, _guard) = arm_agent_wall_time_deadline(plane.clone(), id.clone());
    let external = DurableAgentControlPlane::with_defaults(Arc::new(
        DurableAgentSupervisor::open(plane.supervisor().journal_path()).unwrap(),
    ));
    external.interrupt_worker("pause", None, &id).unwrap();
    wait_until("watchdog did not observe durable pause", || {
        query.cancellation_token.is_cancelled()
    });
    assert_eq!(
        plane.snapshot(&id).unwrap().state,
        poem_agent::ControlAgentState::Suspended
    );
    plane
        .cancel_running_worker("late-query-cancel", &id)
        .unwrap();
    assert_eq!(
        plane.snapshot(&id).unwrap().state,
        poem_agent::ControlAgentState::Suspended
    );
}

#[test]
fn recovered_watchdog_uses_the_remaining_original_wall_time() {
    let root = tempfile::tempdir().unwrap();
    let plane = Arc::new(DurableAgentControlPlane::with_defaults(Arc::new(
        DurableAgentSupervisor::open(root.path().join("agents.jsonl")).unwrap(),
    )));
    let request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
    let id = AgentId::new(&request.name).unwrap();
    plane
        .launch(
            "launch",
            None,
            agent_spec_from_launch_request(&request, id.clone()),
        )
        .unwrap();
    plane
        .supervisor()
        .commit("past-clock", "fixture", |orchestrator| {
            orchestrator.get_run_mut(&id).unwrap().started_at_ms = Some(1);
            Ok(())
        })
        .unwrap();
    let (query, _guard) = arm_agent_wall_time_deadline(plane.clone(), id.clone());
    wait_until("watchdog restarted an expired clock", || {
        query.cancellation_token.is_cancelled()
            && plane.snapshot(&id).unwrap().state == poem_agent::ControlAgentState::Cancelled
    });
}

#[test]
fn interrupted_delivery_round_does_not_acknowledge_its_late_success() {
    let root = tempfile::tempdir().unwrap();
    let context = CliContext::snapshot().with_workspace_root(root.path());
    let plane = Arc::new(DurableAgentControlPlane::with_defaults(Arc::new(
        DurableAgentSupervisor::open(root.path().join("agents.jsonl")).unwrap(),
    )));
    let request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
    let id = AgentId::new(&request.name).unwrap();
    plane
        .launch(
            "launch",
            None,
            agent_spec_from_launch_request(&request, id.clone()),
        )
        .unwrap();
    plane
        .queue_pending("queue", "pending-instruction", &id, "instruction")
        .unwrap();
    save_subagent_history(
        &context,
        &subagent_session_id(&context, &id).unwrap(),
        &[Message::text(MessageRole::User, "original task")],
    )
    .unwrap();
    let external = DurableAgentControlPlane::with_defaults(Arc::new(
        DurableAgentSupervisor::open(plane.supervisor().journal_path()).unwrap(),
    ));
    let target = id.clone();
    let executor = SubagentQueryExecutor {
        run: Arc::new(move |_, _, prompt, mut history, _, _, _| {
            assert_eq!(prompt, "instruction");
            external
                .interrupt_worker("interrupt-during-round", None, &target)
                .unwrap();
            let message = Message::text(MessageRole::Assistant, "late round success");
            history.push(Message::text(MessageRole::User, prompt));
            history.push(message.clone());
            Ok((vec![QueryEvent::Message { message }], history))
        }),
    };
    assert!(
        run_background_agent_lifecycle(
            &context,
            &executor,
            &plane,
            &request,
            &id,
            None,
            QueryControl::default(),
            true
        )
        .is_err()
    );
    let receipt = plane
        .pending_message_status(&id, "pending-instruction")
        .unwrap()
        .unwrap();
    assert_eq!(receipt.delivery_attempts, 1);
    assert!(receipt.acked_at_ms.is_none());
    assert_eq!(
        plane.snapshot(&id).unwrap().state,
        poem_agent::ControlAgentState::Suspended
    );
}
