use super::{
    CliSendMessageAgentRuntime, legacy_send_message_invocation_id,
    scoped_send_message_invocation_id,
};
use poem_agent::{AgentId, AgentSpec};
use poem_tools::additional_tools::{
    OrchestratorSendMessageAgentRuntime, SendMessageAgentInvocationResult, SendMessageAgentRequest,
    SendMessageAgentRuntime,
};

struct Fixture {
    handles: crate::session_agent_state::SessionAgentHandles,
    root: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let session =
            poem_protocol::SessionId::new(format!("send-identity-{}", uuid::Uuid::new_v4()))
                .unwrap();
        let handles = crate::session_agent_state::SessionAgentHandles::new(
            &session,
            root.path().join("tasks"),
        )
        .unwrap();
        Self { handles, root }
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
                    prompt: "private".into(),
                    background: true,
                    capabilities: vec![],
                    subscriptions: vec![],
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        id
    }
    fn runtime(&self, caller: Option<&str>) -> CliSendMessageAgentRuntime {
        let mut context = crate::CliContext::snapshot().with_workspace_root(self.root.path());
        context.agent_worker_name = caller.map(str::to_owned);
        CliSendMessageAgentRuntime::for_context(&context, self.handles.control_plane.clone())
    }
    fn send(
        &self,
        caller: Option<&str>,
        target: &AgentId,
        call: &str,
    ) -> SendMessageAgentInvocationResult {
        self.runtime(caller)
            .deliver_to_agent_with_invocation_id(&request(target), call)
            .unwrap()
    }
    fn legacy(&self, caller: Option<&AgentId>, target: &AgentId, call: &str) -> String {
        OrchestratorSendMessageAgentRuntime::with_control_plane(self.handles.control_plane.clone())
            .deliver_to_agent_with_invocation_id(
                &request(target),
                &legacy_send_message_invocation_id(caller, call),
            )
            .unwrap()
            .message_id
            .unwrap()
    }
    fn journal(&self) -> Vec<u8> {
        std::fs::read(self.root.path().join("tasks/agent-supervisor.jsonl")).unwrap()
    }
}
fn request(target: &AgentId) -> SendMessageAgentRequest {
    SendMessageAgentRequest {
        to: target.as_str().into(),
        message: "same text 中文🦀".into(),
    }
}

#[test]
fn local_send_identity_separates_main_named_main_and_delimiter_fields() {
    let f = Fixture::new();
    let main = f.launch("main", None);
    let worker = f.launch("worker", Some(&main));
    assert_eq!(
        legacy_send_message_invocation_id(None, "shared-call"),
        legacy_send_message_invocation_id(Some(&main), "shared-call")
    );
    let root = f.send(None, &worker, "shared-call").message_id.unwrap();
    let child = f
        .send(Some("main"), &worker, "shared-call")
        .message_id
        .unwrap();
    assert_ne!(root, child);
    let before = f.journal();
    assert_eq!(
        f.send(None, &worker, "shared-call").message_id.as_deref(),
        Some(root.as_str())
    );
    assert_eq!(
        f.send(Some("main"), &worker, "shared-call")
            .message_id
            .as_deref(),
        Some(child.as_str())
    );
    assert_eq!(before, f.journal());
    let records = f
        .handles
        .supervisor
        .snapshot()
        .unwrap()
        .runs
        .into_iter()
        .find(|run| run.spec.id == worker)
        .unwrap()
        .pending_message_history;
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .all(|record| record.delivery_attempts == 0 && record.acked_at_ms.is_none())
    );

    let a = f.launch("a", None);
    let ab = f.launch("a\0b", Some(&a));
    let nested = f.launch("nested", Some(&ab));
    assert_eq!(
        legacy_send_message_invocation_id(Some(&a), "b\0call"),
        legacy_send_message_invocation_id(Some(&ab), "call")
    );
    assert_ne!(
        scoped_send_message_invocation_id(Some(&a), "b\0call"),
        scoped_send_message_invocation_id(Some(&ab), "call")
    );
    assert_ne!(
        f.send(Some("a"), &nested, "b\0call").message_id,
        f.send(Some("a\0b"), &nested, "call").message_id
    );
}

#[test]
fn local_send_identity_recovers_proven_legacy_acceptance_without_requeue_or_resume() {
    let f = Fixture::new();
    let parent = f.launch("parent", None);
    let worker = f.launch("worker", Some(&parent));
    for (caller, invocation) in [(None, "root-old"), (Some(&parent), "child-old")] {
        let id = f.legacy(caller, &worker, invocation);
        let before = f.journal();
        let replay = f.send(caller.map(AgentId::as_str), &worker, invocation);
        assert_eq!(replay.message_id.as_deref(), Some(id.as_str()));
        assert_eq!(before, f.journal());
    }
    let id = f.legacy(None, &worker, "completed-old");
    for i in 0..3 {
        let delivery = f
            .handles
            .control_plane
            .lease_next_pending(format!("lease-{i}"), &worker)
            .unwrap()
            .unwrap();
        f.handles
            .control_plane
            .ack_pending(format!("ack-{i}"), &worker, delivery.message_id)
            .unwrap();
    }
    f.handles
        .control_plane
        .complete("complete", &worker, None)
        .unwrap();
    let before = f.journal();
    let runtime = f
        .runtime(None)
        .with_completed_agent_resumer(std::sync::Arc::new(|_, _, _| {
            panic!("legacy acknowledged replay must not resume worker")
        }));
    let replay = runtime
        .deliver_to_agent_with_invocation_id(&request(&worker), "completed-old")
        .unwrap();
    assert_eq!(replay.message_id.as_deref(), Some(id.as_str()));
    assert_eq!(before, f.journal());
}

#[test]
fn local_send_identity_rejects_ambiguous_or_corrupt_legacy_proof_without_writes() {
    let f = Fixture::new();
    let main = f.launch("main", None);
    let worker = f.launch("worker", Some(&main));
    f.legacy(None, &worker, "ambiguous-old");
    let before = f.journal();
    for caller in [None, Some("main")] {
        let error = f
            .runtime(caller)
            .deliver_to_agent_with_invocation_id(&request(&worker), "ambiguous-old")
            .unwrap_err();
        assert!(error.to_string().contains("ambiguous"));
        assert_eq!(before, f.journal());
    }
    assert_ne!(
        f.send(None, &worker, "fresh-call").message_id,
        f.send(Some("main"), &worker, "fresh-call").message_id
    );
    let path = f.root.path().join("tasks/agent-supervisor.jsonl");
    let mut corrupt = f.journal();
    corrupt.extend_from_slice(b"{invalid record\n");
    std::fs::write(&path, &corrupt).unwrap();
    assert!(
        f.runtime(None)
            .deliver_to_agent_with_invocation_id(&request(&worker), "another-fresh-call")
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), corrupt);
}
