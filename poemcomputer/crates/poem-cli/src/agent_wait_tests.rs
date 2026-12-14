use super::{AgentToolScope, SessionAgentHandles, WaitAgentMessageTool, WaitAgentTool};
use poem_agent::{AgentId, AgentSpec, AgentStatus};
use poem_protocol::{SessionId, ToolUse, ToolUseId};
use poem_tools::{Tool, ToolError, ToolExecutionControl};
use serde_json::{Value, json};
use std::time::Duration;

struct Fixture {
    handles: SessionAgentHandles,
    root: tempfile::TempDir,
}

#[test]
fn receipt_wait_returns_terminal_non_delivery_without_spending_the_timeout() {
    let f = Fixture::new();
    let child = f.launch("child", None);
    f.handles
        .control_plane
        .queue_pending("pending", "receipt", &child, "PRIVATE_MESSAGE")
        .unwrap();
    f.handles.control_plane.cancel("stop", &child).unwrap();
    let before = f.journal();
    let tool = WaitAgentMessageTool(f.handles.clone(), AgentToolScope { caller: None });
    let result: Value =
        serde_json::from_str(&tool.execute(&receipt_call(30000)).unwrap().result.content).unwrap();
    assert_eq!(result["acknowledged"], false);
    assert_eq!(result["undeliverable"], true);
    assert_eq!(result["target_status"], "killed");
    assert_eq!(result["status"], "queued");
    assert_eq!(result["timed_out"], false);
    assert!(result["elapsed_ms"].as_u64().unwrap() < 1000);
    assert_eq!(f.journal(), before);
    assert!(!result.to_string().contains("PRIVATE_MESSAGE"));
}

#[test]
fn receipt_batch_only_stops_when_terminal_targets_make_its_wait_condition_impossible() {
    let f = Fixture::new();
    let child = f.launch("child", None);
    let other = f.launch("other", None);
    for id in [&child, &other] {
        f.handles
            .control_plane
            .queue_pending(
                format!("pending-{}", id.as_str()),
                "receipt",
                id,
                "PRIVATE_MESSAGE",
            )
            .unwrap();
    }
    f.handles
        .control_plane
        .cancel("stop-child", &child)
        .unwrap();
    let tool = WaitAgentMessageTool(f.handles.clone(), AgentToolScope { caller: None });
    let pairs = json!([
        {"agent_id":"child","message_id":"receipt"},
        {"agent_id":"other","message_id":"receipt"}
    ]);
    let before = f.journal();
    let any = message_read(&tool, json!({"messages":pairs,"timeout_ms":0}));
    assert_eq!(
        any["undeliverable"], false,
        "the running worker can still acknowledge"
    );
    assert_eq!(any["timed_out"], true);
    assert_eq!(any["receipts"][0]["undeliverable"], true);
    assert_eq!(any["receipts"][1]["undeliverable"], false);
    let all = message_read(
        &tool,
        json!({"messages":pairs,"wait_for":"all","timeout_ms":30000}),
    );
    assert_eq!(all["undeliverable"], true);
    assert_eq!(all["timed_out"], false);
    assert_eq!(all["acknowledged_count"], 0);
    assert!(all["elapsed_ms"].as_u64().unwrap() < 1000);
    assert_eq!(f.journal(), before);

    f.handles
        .control_plane
        .cancel("stop-other", &other)
        .unwrap();
    let before = f.journal();
    let any = message_read(&tool, json!({"messages":pairs,"timeout_ms":30000}));
    assert_eq!(any["undeliverable"], true);
    assert_eq!(any["timed_out"], false);
    assert_eq!(any["acknowledged_count"], 0);
    assert!(any["elapsed_ms"].as_u64().unwrap() < 1000);
    assert_eq!(f.journal(), before);
    assert!(!any.to_string().contains("PRIVATE_MESSAGE"));
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("wait-many-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        Self { root, handles }
    }

    fn launch(&self, name: &str, parent: Option<&AgentId>) -> AgentId {
        let id = AgentId::new(name).unwrap();
        self.handles
            .control_plane
            .launch(
                format!("seed-{name}"),
                parent,
                AgentSpec {
                    id: id.clone(),
                    role: "reviewer".into(),
                    prompt: "PRIVATE_TASK".into(),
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

    fn tool(&self, caller: Option<AgentId>) -> WaitAgentTool {
        WaitAgentTool(self.handles.clone(), AgentToolScope { caller })
    }

    fn journal(&self) -> Vec<u8> {
        std::fs::read(self.root.path().join("tasks/agent-supervisor.jsonl")).unwrap()
    }
}

fn call(input: Value) -> ToolUse {
    ToolUse::new(ToolUseId::generated(), "WaitAgent", input.to_string()).unwrap()
}

fn read(tool: &WaitAgentTool, input: Value) -> Value {
    serde_json::from_str(&tool.execute(&call(input)).unwrap().result.content).unwrap()
}

fn receipt_call(timeout: u64) -> ToolUse {
    ToolUse::new(
        ToolUseId::generated(),
        "WaitAgentMessage",
        json!({
            "agent_id":"child", "message_id":"receipt", "timeout_ms":timeout,
        })
        .to_string(),
    )
    .unwrap()
}

#[test]
fn waits_reject_terminal_caller_without_hiding_completed_history_from_main() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    let child = f.launch("child", Some(&parent));
    f.handles
        .control_plane
        .queue_pending("pending", "receipt", &child, "PRIVATE_MESSAGE")
        .unwrap();
    let tool = WaitAgentMessageTool(
        f.handles.clone(),
        AgentToolScope {
            caller: Some(parent.clone()),
        },
    );
    assert!(tool.execute(&receipt_call(0)).is_ok());
    for status in ["complete", "fail", "cancel"] {
        let caller = f.launch(status, None);
        let target = f.launch(&format!("{status}-child"), Some(&caller));
        match status {
            "complete" => f
                .handles
                .control_plane
                .complete("caller-completed", &caller, None)
                .unwrap(),
            "fail" => f
                .handles
                .control_plane
                .fail("caller-failed", &caller, "failed")
                .unwrap(),
            _ => f
                .handles
                .control_plane
                .cancel("caller-cancelled", &caller)
                .unwrap(),
        }
        let before = f.journal();
        assert!(
            f.tool(Some(caller))
                .execute(&call(json!({"agent_id":target.as_str(),"timeout_ms":0})))
                .is_err()
        );
        assert!(
            f.tool(None)
                .execute(&call(json!({"agent_id":target.as_str(),"timeout_ms":0})))
                .is_ok()
        );
        assert_eq!(f.journal(), before);
    }
    f.handles
        .control_plane
        .complete("parent-completed", &parent, None)
        .unwrap();
    let before = f.journal();
    assert!(tool.execute(&receipt_call(0)).is_err());
    assert!(
        WaitAgentMessageTool(f.handles.clone(), AgentToolScope { caller: None })
            .execute(&receipt_call(0))
            .is_ok()
    );
    assert_eq!(f.journal(), before);
}

#[test]
fn receipt_wait_rechecks_independent_tree_revocation_and_never_consumes_message() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    let child = f.launch("child", Some(&parent));
    let other = f.launch("other", None);
    f.handles
        .control_plane
        .queue_pending("pending", "receipt", &child, "PRIVATE_MESSAGE")
        .unwrap();
    let tool = WaitAgentMessageTool(
        f.handles.clone(),
        AgentToolScope {
            caller: Some(parent),
        },
    );
    assert!(tool.execute(&receipt_call(0)).is_ok());
    let journal = f.root.path().join("tasks/agent-supervisor.jsonl");
    let independent = poem_agent::DurableAgentSupervisor::open(&journal).unwrap();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        independent
            .commit("change-parent", "test-host-tree-update", |orch| {
                let mut next = orch.snapshot();
                next.runs
                    .iter_mut()
                    .find(|run| run.spec.id == child)
                    .unwrap()
                    .control_parent = Some(other);
                *orch = poem_agent::AgentOrchestrator::from_snapshot(next)?;
                Ok(())
            })
            .unwrap();
        std::fs::read(journal).unwrap()
    });
    let error = tool.execute(&receipt_call(3000)).unwrap_err();
    assert!(matches!(error, ToolError::InvalidInput { .. }));
    let expected = writer.join().unwrap();
    assert_eq!(f.journal(), expected);
    let current = f.handles.supervisor.snapshot().unwrap();
    let record = &current
        .runs
        .iter()
        .find(|run| run.spec.id.as_str() == "child")
        .unwrap()
        .pending_message_history[0];
    assert_eq!(record.delivery_attempts, 0);
    assert!(record.leased_at_ms.is_none() && record.acked_at_ms.is_none());
}

#[test]
fn wait_many_observes_one_snapshot_without_consuming_or_changing_legacy_output() {
    let fixture = Fixture::new();
    let running = fixture.launch("running", None);
    let paused = fixture.launch("paused", None);
    let done = fixture.launch("done", None);
    let failed = fixture.launch("failed", None);
    let stopped = fixture.launch("stopped", None);
    let mut mailbox = fixture.handles.control_plane.subscribe_mailbox(&running);
    fixture
        .handles
        .control_plane
        .queue_pending("queue", "message", &running, "PRIVATE_MESSAGE")
        .unwrap();
    fixture
        .handles
        .control_plane
        .interrupt_worker("pause", None, &paused)
        .unwrap();
    fixture
        .handles
        .control_plane
        .complete("done", &done, Some("PRIVATE_OUTPUT".into()))
        .unwrap();
    fixture
        .handles
        .control_plane
        .fail("fail", &failed, "PRIVATE_ERROR")
        .unwrap();
    fixture
        .handles
        .control_plane
        .cancel("stop", &stopped)
        .unwrap();
    let before = fixture.journal();
    let snapshot = fixture.handles.supervisor.snapshot().unwrap();
    let tool = fixture.tool(None);

    let result = read(
        &tool,
        json!({"agent_ids":["paused","done","running","failed","stopped"],"timeout_ms":0}),
    );
    assert_eq!(
        result["ready_agent_ids"],
        json!(["done", "failed", "stopped"])
    );
    assert_eq!(result["timed_out"], false);
    assert_eq!(
        result["agents"][0],
        json!({"agent_id":"paused","status":"waiting_for_message","terminal":false,"ready":false})
    );
    assert_eq!(result["agents"][2]["status"], "running");
    for secret in [
        "PRIVATE_TASK",
        "PRIVATE_OUTPUT",
        "PRIVATE_MESSAGE",
        "PRIVATE_ERROR",
    ] {
        assert!(!result.to_string().contains(secret));
    }
    let paused_result = read(
        &tool,
        json!({"agent_ids":["running","paused"],"wait_for":"terminal_or_waiting","timeout_ms":0}),
    );
    assert_eq!(paused_result["ready_agent_ids"], json!(["paused"]));
    assert_eq!(paused_result["agents"][1]["terminal"], false);
    let default_wait = read(&tool, json!({"agent_ids":["paused"],"timeout_ms":0}));
    assert_eq!(default_wait["timed_out"], true);
    assert_eq!(default_wait["ready_agent_ids"], json!([]));
    let single_paused = read(
        &tool,
        json!({"agent_id":"paused","wait_for":"terminal_or_waiting","timeout_ms":0}),
    );
    assert_eq!(single_paused["ready"], true);
    assert_eq!(single_paused["terminal"], false);
    assert_eq!(single_paused["timed_out"], false);
    let legacy = read(&tool, json!({"agent_id":"done","timeout_ms":0}));
    let mut legacy_keys = legacy
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    legacy_keys.sort_unstable();
    assert_eq!(
        legacy_keys,
        vec![
            "agent_id",
            "elapsed_ms",
            "observation",
            "scope",
            "session_id",
            "status",
            "terminal",
            "timed_out"
        ]
    );
    assert_eq!(legacy["scope"], "native_session_agent_terminal_observation");
    assert_eq!(legacy["status"], "completed");
    assert!(
        mailbox.is_current(),
        "observation must not replace the consumer subscription"
    );
    assert!(
        mailbox.wait_timeout(Duration::ZERO),
        "queued message remains available"
    );
    assert_eq!(fixture.handles.supervisor.snapshot().unwrap(), snapshot);
    assert_eq!(
        fixture.journal(),
        before,
        "reads never commit, lease or acknowledge"
    );
}

#[test]
fn wait_many_returns_for_a_later_target_changed_by_an_independent_supervisor() {
    let fixture = Fixture::new();
    fixture.launch("slow", None);
    let fast = fixture.launch("fast", None);
    let external = SessionAgentHandles::new(
        &fixture.handles.session_id,
        fixture.root.path().join("tasks"),
    )
    .unwrap();
    let tool = fixture.tool(None);
    let (start_tx, start_rx) = std::sync::mpsc::sync_channel(0);
    let writer = std::thread::spawn(move || {
        start_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(30));
        external
            .control_plane
            .complete("external-finish", &fast, Some("PRIVATE_RESULT".into()))
            .unwrap();
    });
    start_tx.send(()).unwrap();
    let result = read(
        &tool,
        json!({"agent_ids":["slow","fast"],"timeout_ms":3000}),
    );
    writer.join().unwrap();
    assert_eq!(result["ready_agent_ids"], json!(["fast"]));
    assert_eq!(result["timed_out"], false);
    assert_eq!(result["agents"][0]["status"], "running");
    assert!(!result.to_string().contains("PRIVATE_RESULT"));
    let run = fixture
        .handles
        .control_plane
        .snapshot(&AgentId::new("slow").unwrap())
        .unwrap();
    assert_eq!(
        run.state,
        poem_agent::control_plane::ControlAgentState::Running
    );
    let reopened = SessionAgentHandles::new(
        &fixture.handles.session_id,
        fixture.root.path().join("tasks"),
    )
    .unwrap();
    assert_eq!(
        read(
            &WaitAgentTool(reopened, AgentToolScope { caller: None }),
            json!({"agent_ids":["slow","fast"],"timeout_ms":0})
        )["ready_agent_ids"],
        json!(["fast"])
    );
}

#[test]
fn wait_many_observes_a_separate_os_process_without_starting_a_worker() {
    let fixture = Fixture::new();
    fixture.launch("process-slow", None);
    fixture.launch("process-fast", None);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "session_agent_state::agent_wait_tests::wait_many_process_helper",
            "--ignored",
            "--test-threads=1",
        ])
        .env("POEM_TEST_WAIT_ROOT", fixture.root.path())
        .env(
            "POEM_TEST_WAIT_SESSION",
            fixture.handles.session_id.as_str(),
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let result = fixture.tool(None).execute(&call(json!({
        "agent_ids":["process-slow","process-fast"],"timeout_ms":10000
    })));
    let exit_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= exit_deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the owned supervisor helper did not exit within its deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let child = child.wait_with_output().unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let result: Value = serde_json::from_str(&result.unwrap().result.content).unwrap();
    assert_eq!(result["timed_out"], false);
    assert_eq!(result["ready_agent_ids"], json!(["process-fast"]));
    assert_eq!(result["agents"][0]["status"], "running");
    assert!(
        fixture
            .handles
            .active_agent_cancellations
            .lock()
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "invoked in a separate process by wait_many_observes_a_separate_os_process_without_starting_a_worker"]
fn wait_many_process_helper() {
    let root = std::path::PathBuf::from(std::env::var_os("POEM_TEST_WAIT_ROOT").unwrap());
    let session = SessionId::new(std::env::var("POEM_TEST_WAIT_SESSION").unwrap()).unwrap();
    let external = SessionAgentHandles::new(&session, root.join("tasks")).unwrap();
    external
        .control_plane
        .complete(
            "child-process-finish",
            &AgentId::new("process-fast").unwrap(),
            None,
        )
        .unwrap();
}

#[test]
fn wait_many_rejects_mixed_unauthorized_targets_and_invalid_inputs_atomically() {
    let fixture = Fixture::new();
    let parent = fixture.launch("parent", None);
    let child = fixture.launch("child", Some(&parent));
    fixture.launch("sibling", None);
    fixture
        .handles
        .control_plane
        .complete("child-done", &child, None)
        .unwrap();
    let child_tool = fixture.tool(Some(parent));
    assert_eq!(
        read(&child_tool, json!({"agent_ids":["child"],"timeout_ms":0}))["ready_agent_ids"],
        json!(["child"])
    );
    let before = fixture.journal();
    for target in ["parent", "sibling", "unknown"] {
        assert!(
            child_tool
                .execute(&call(json!({"agent_ids":["child",target],"timeout_ms":0})))
                .is_err()
        );
    }
    let tool = fixture.tool(None);
    for input in [
        json!({}),
        json!({"agent_id":"child","agent_ids":["child"]}),
        json!({"agent_id":null}),
        json!({"agent_ids":null}),
        json!({"agent_ids":[]}),
        json!({"agent_ids":["child",null]}),
        json!({"agent_ids":["child",1]}),
        json!({"agent_ids":[""]}),
        json!({"agent_ids":["child","child"]}),
        json!({"agent_ids":vec!["child";33]}),
        json!({"agent_ids":["child"],"wait_for":"idle"}),
        json!({"agent_ids":["child"],"wait_for":null}),
        json!({"agent_ids":["child"],"timeout_ms":-1}),
        json!({"agent_ids":["child"],"timeout_ms":30001}),
        json!({"agent_ids":["child"],"timeout_ms":0.5}),
        json!({"agent_ids":["child"],"output":true}),
    ] {
        assert!(tool.execute(&call(input.clone())).is_err(), "{input}");
    }
    assert_eq!(fixture.journal(), before);
}

#[test]
fn wait_many_timeout_and_cancellation_leave_workers_and_messages_unchanged() {
    let fixture = Fixture::new();
    let id = fixture.launch("busy", None);
    fixture
        .handles
        .control_plane
        .queue_pending("queue", "pending", &id, "keep queued")
        .unwrap();
    let snapshot = fixture.handles.supervisor.snapshot().unwrap();
    let before = fixture.journal();
    let tool = fixture.tool(None);
    let input = call(json!({"agent_ids":["busy"],"timeout_ms":20}));
    let result: Value =
        serde_json::from_str(&tool.execute(&input).unwrap().result.content).unwrap();
    assert_eq!(result["timed_out"], true);
    assert!(result["elapsed_ms"].as_u64().unwrap() >= 20);

    let control = ToolExecutionControl::new();
    let to_cancel = control.clone();
    let (start_tx, start_rx) = std::sync::mpsc::sync_channel(0);
    let cancel = std::thread::spawn(move || {
        start_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(30));
        to_cancel.cancel();
    });
    start_tx.send(()).unwrap();
    assert!(matches!(
        tool.execute_with_control(
            &call(json!({"agent_ids":["busy"],"timeout_ms":3000})),
            &control
        ),
        Err(ToolError::Cancelled)
    ));
    cancel.join().unwrap();
    let expired = ToolExecutionControl::new();
    expired.timeout();
    assert!(matches!(
        tool.execute_with_control(&input, &expired),
        Err(ToolError::TimedOut { .. })
    ));
    assert_eq!(fixture.handles.supervisor.snapshot().unwrap(), snapshot);
    assert_eq!(fixture.journal(), before);
    poem_session::root_registry::advance_generation(&fixture.handles.owner_session_id).unwrap();
    assert!(tool.execute(&input).is_err());
    assert_eq!(fixture.journal(), before);
}

#[test]
fn wait_many_accepts_32_distinct_targets_and_retains_request_order() {
    let fixture = Fixture::new();
    let names = (0..32)
        .map(|index| format!("worker-{index:02}"))
        .collect::<Vec<_>>();
    for (index, name) in names.iter().enumerate() {
        let parent = (index >= 8).then(|| AgentId::new(&names[(index - 8) / 8]).unwrap());
        fixture.launch(name, parent.as_ref());
    }
    let mut reversed = names.clone();
    reversed.reverse();
    let before = fixture.journal();
    let result = read(
        &fixture.tool(None),
        json!({"agent_ids":reversed,"timeout_ms":0}),
    );
    let returned = result["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["agent_id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(returned, reversed);
    assert_eq!(result["ready_agent_ids"], json!([]));
    assert_eq!(result["timed_out"], true);
    assert!(
        fixture
            .handles
            .supervisor
            .snapshot()
            .unwrap()
            .runs
            .iter()
            .all(|run| run.status == AgentStatus::Running)
    );
    assert_eq!(fixture.journal(), before);
}

fn message_call(input: Value) -> ToolUse {
    ToolUse::new(
        ToolUseId::generated(),
        "WaitAgentMessage",
        input.to_string(),
    )
    .unwrap()
}

fn message_read(tool: &WaitAgentMessageTool, input: Value) -> Value {
    serde_json::from_str(&tool.execute(&message_call(input)).unwrap().result.content).unwrap()
}

#[test]
fn receipt_batch_observes_any_all_and_legacy_without_consuming_messages() {
    let f = Fixture::new();
    let child = f.launch("child", None);
    for name in ["done", "processing", "queued"] {
        f.handles
            .control_plane
            .queue_pending(format!("queue-{name}"), name, &child, "PRIVATE_MESSAGE")
            .unwrap();
    }
    let first = f
        .handles
        .control_plane
        .lease_next_pending("lease-done", &child)
        .unwrap()
        .unwrap();
    f.handles
        .control_plane
        .ack_pending("ack-done", &child, first.message_id)
        .unwrap();
    f.handles
        .control_plane
        .lease_next_pending("lease-processing", &child)
        .unwrap()
        .unwrap();
    let before = f.journal();
    let snapshot = f.handles.supervisor.snapshot().unwrap();
    let tool = WaitAgentMessageTool(f.handles.clone(), AgentToolScope { caller: None });
    let pairs = json!([
        {"agent_id":"child","message_id":"queued"},
        {"agent_id":"child","message_id":"done"},
        {"agent_id":"child","message_id":"processing"}
    ]);
    let any = message_read(&tool, json!({"messages":pairs,"timeout_ms":0}));
    assert_eq!(any["acknowledged_count"], 1);
    assert_eq!(any["all_acknowledged"], false);
    assert_eq!(any["timed_out"], false);
    assert_eq!(any["wait_for"], "any");
    assert_eq!(any["receipts"][0]["status"], "queued");
    assert_eq!(any["receipts"][1]["status"], "acknowledged");
    assert_eq!(any["receipts"][2]["status"], "processing");
    let all = message_read(
        &tool,
        json!({"messages":pairs,"wait_for":"all","timeout_ms":0}),
    );
    assert_eq!(all["timed_out"], true);
    assert_eq!(all["receipts"], any["receipts"]);
    assert!(!all.to_string().contains("PRIVATE_"));
    let mut legacy = message_read(
        &tool,
        json!({"agent_id":"child","message_id":"done","timeout_ms":0}),
    );
    assert_eq!(legacy["scope"], "native_agent_message_receipt");
    assert_eq!(legacy["timed_out"], false);
    assert_eq!(legacy.as_object().unwrap().len(), 15);
    for name in [
        "scope",
        "session_id",
        "timed_out",
        "elapsed_ms",
        "observation",
    ] {
        legacy.as_object_mut().unwrap().remove(name);
    }
    assert_eq!(legacy, any["receipts"][1]);
    assert_eq!(f.journal(), before);
    assert_eq!(f.handles.supervisor.snapshot().unwrap(), snapshot);
}

#[test]
fn receipt_batch_waits_for_independent_acknowledgements_in_one_current_snapshot() {
    let f = Fixture::new();
    let child = f.launch("child", None);
    let other = f.launch("other", None);
    for (id, name) in [(&child, "first"), (&other, "second")] {
        f.handles
            .control_plane
            .queue_pending(format!("queue-{name}"), name, id, "PRIVATE_MESSAGE")
            .unwrap();
    }
    let independent =
        SessionAgentHandles::new(&f.handles.session_id, f.root.path().join("tasks")).unwrap();
    let path = f.root.path().join("tasks/agent-supervisor.jsonl");
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        for (id, name) in [(&child, "first"), (&other, "second")] {
            independent
                .control_plane
                .lease_next_pending(format!("lease-{name}"), id)
                .unwrap()
                .unwrap();
            independent
                .control_plane
                .ack_pending(format!("ack-{name}"), id, name)
                .unwrap();
            std::thread::sleep(Duration::from_millis(40));
        }
        std::fs::read(path).unwrap()
    });
    let tool = WaitAgentMessageTool(f.handles.clone(), AgentToolScope { caller: None });
    let result = message_read(
        &tool,
        json!({"messages":[
        {"agent_id":"child","message_id":"first"},
        {"agent_id":"other","message_id":"second"}
    ],"wait_for":"all","timeout_ms":3000}),
    );
    assert_eq!(result["timed_out"], false);
    assert_eq!(result["all_acknowledged"], true);
    assert_eq!(result["acknowledged_count"], 2);
    assert!(
        result["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["delivery_attempts"] == 1)
    );
    assert_eq!(f.journal(), writer.join().unwrap());
}

#[test]
fn receipt_batch_rejects_unknown_inaccessible_duplicate_and_malformed_pairs_atomically() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    let child = f.launch("child", Some(&parent));
    let sibling = f.launch("sibling", None);
    for id in [&child, &sibling] {
        f.handles
            .control_plane
            .queue_pending(
                format!("queue-{}", id.as_str()),
                "receipt",
                id,
                "PRIVATE_MESSAGE",
            )
            .unwrap();
    }
    f.handles
        .control_plane
        .lease_next_pending("lease-child", &child)
        .unwrap()
        .unwrap();
    f.handles
        .control_plane
        .ack_pending("ack-child", &child, "receipt")
        .unwrap();
    let tool = WaitAgentMessageTool(
        f.handles.clone(),
        AgentToolScope {
            caller: Some(parent),
        },
    );
    let good = json!({"agent_id":"child","message_id":"receipt"});
    let before = f.journal();
    for bad in [
        json!({"agent_id":"sibling","message_id":"receipt"}),
        json!({"agent_id":"parent","message_id":"receipt"}),
        json!({"agent_id":"unknown","message_id":"receipt"}),
        json!({"agent_id":"child","message_id":"missing"}),
    ] {
        assert!(
            tool.execute(&message_call(json!({"messages":[good,bad],"timeout_ms":0})))
                .is_err()
        );
    }
    for input in [
        json!({}),
        json!({"messages":null}),
        json!({"messages":[]}),
        json!({"messages":[good,good]}),
        json!({"messages":vec![good.clone();33]}),
        json!({"messages":[null]}),
        json!({"messages":["child"]}),
        json!({"messages":[{"agent_id":1,"message_id":"receipt"}]}),
        json!({"messages":[{"agent_id":"child"}]}),
        json!({"messages":[{"agent_id":"child","message_id":" "}]}),
        json!({"messages":[{"agent_id":"child","message_id":"中".repeat(86)}]}),
        json!({"messages":[{"agent_id":"child","message_id":"receipt","caller":"parent"}]}),
        json!({"messages":[good],"agent_id":null}),
        json!({"messages":[good],"message_id":"receipt"}),
        json!({"messages":[good],"wait_for":null}),
        json!({"messages":[good],"wait_for":"terminal"}),
        json!({"messages":[good],"timeout_ms":30001}),
        json!({"messages":[good],"timeout_ms":-1}),
        json!({"messages":[good],"timeout_ms":0.5}),
        json!({"messages":[good],"session_id":"other"}),
        json!({"agent_id":"child","message_id":"receipt","wait_for":"any"}),
    ] {
        assert!(
            tool.execute(&message_call(input.clone())).is_err(),
            "{input}"
        );
    }
    assert_eq!(f.journal(), before);
}

#[test]
fn receipt_batch_timeout_cancel_generation_and_terminal_caller_preserve_queue() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    let child = f.launch("child", Some(&parent));
    f.handles
        .control_plane
        .queue_pending("queue", "receipt", &child, "PRIVATE_MESSAGE")
        .unwrap();
    let tool = WaitAgentMessageTool(
        f.handles.clone(),
        AgentToolScope {
            caller: Some(parent.clone()),
        },
    );
    let input = json!({"messages":[{"agent_id":"child","message_id":"receipt"}],"wait_for":"all","timeout_ms":20});
    let before = f.journal();
    let result = message_read(&tool, input.clone());
    assert_eq!(result["timed_out"], true);
    assert_eq!(result["acknowledged_count"], 0);
    let control = ToolExecutionControl::new();
    let cancel = control.clone();
    let cancel = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        cancel.cancel();
    });
    let mut long_input = input.clone();
    long_input["timeout_ms"] = json!(3000);
    assert!(matches!(
        tool.execute_with_control(&message_call(long_input), &control),
        Err(ToolError::Cancelled)
    ));
    cancel.join().unwrap();
    let expired = ToolExecutionControl::new();
    expired.timeout();
    assert!(matches!(
        tool.execute_with_control(&message_call(input.clone()), &expired),
        Err(ToolError::TimedOut { .. })
    ));
    assert_eq!(f.journal(), before);
    f.handles
        .control_plane
        .complete("caller-done", &parent, None)
        .unwrap();
    let before = f.journal();
    assert!(tool.execute(&message_call(input.clone())).is_err());
    assert_eq!(f.journal(), before);
    poem_session::root_registry::advance_generation(&f.handles.owner_session_id).unwrap();
    assert!(
        WaitAgentMessageTool(f.handles.clone(), AgentToolScope { caller: None })
            .execute(&message_call(input))
            .is_err()
    );
    assert_eq!(f.journal(), before);
}

#[test]
fn receipt_batch_accepts_32_messages_and_preserves_order_across_one_agent() {
    let f = Fixture::new();
    let child = f.launch("child", None);
    let mut pairs = Vec::new();
    for i in 0..32 {
        let name = format!("message-{i}");
        f.handles
            .control_plane
            .queue_pending(format!("queue-{i}"), &name, &child, "PRIVATE_MESSAGE")
            .unwrap();
        pairs.push(json!({"agent_id":"child","message_id":name}));
    }
    pairs.reverse();
    let before = f.journal();
    let result = message_read(
        &WaitAgentMessageTool(f.handles.clone(), AgentToolScope { caller: None }),
        json!({"messages":pairs,"timeout_ms":0}),
    );
    assert_eq!(result["receipts"].as_array().unwrap().len(), 32);
    let returned = result["receipts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!({"agent_id":r["agent_id"],"message_id":r["message_id"]}))
        .collect::<Vec<_>>();
    assert_eq!(returned, pairs);
    assert_eq!(result["acknowledged_count"], 0);
    assert_eq!(f.journal(), before);
}
