use super::*;

fn spec(name: &str) -> AgentSpec {
    AgentSpec {
        id: AgentId::new(name).unwrap(),
        role: "worker".into(),
        prompt: "work".into(),
        background: true,
        capabilities: Vec::new(),
        subscriptions: Vec::new(),
        max_runtime_secs: None,
        max_message_rounds: None,
    }
}

struct TestRoot(std::path::PathBuf);
impl TestRoot {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (TestRoot, DurableAgentControlPlane, AgentId, AgentId) {
    let root = TestRoot(
        std::env::temp_dir().join(format!("poem-worker-control-{}", uuid::Uuid::new_v4())),
    );
    let plane = DurableAgentControlPlane::with_defaults(Arc::new(
        DurableAgentSupervisor::open(root.path().join("agents.jsonl")).unwrap(),
    ));
    let parent = AgentId::new("parent").unwrap();
    let child = AgentId::new("child").unwrap();
    plane.launch("parent", None, spec("parent")).unwrap();
    plane.launch("child", Some(&parent), spec("child")).unwrap();
    (root, plane, parent, child)
}

#[test]
fn interrupt_resume_preserves_usage_queue_receipts_descendants_and_original_clock() {
    let (_root, plane, parent, child) = fixture();
    plane
        .launch("grandchild", Some(&child), spec("grandchild"))
        .unwrap();
    plane.charge("usage", &child, 7, 0.25).unwrap();
    plane
        .queue_pending("message", "message-1", &child, "follow up")
        .unwrap();
    plane
        .reserve("reserve", "old-round", &child, 5, 0.10)
        .unwrap();
    plane.lease_next_pending("lease", &child).unwrap().unwrap();
    let before = plane.supervisor.snapshot().unwrap();
    plane
        .interrupt_worker("interrupt", Some(&parent), &child)
        .unwrap();
    let mut paused = before.clone();
    paused
        .runs
        .iter_mut()
        .find(|run| run.spec.id == child)
        .unwrap()
        .status = AgentStatus::WaitingForMessage;
    assert_eq!(plane.supervisor.snapshot().unwrap(), paused);
    assert!(
        plane
            .lease_next_pending("paused-lease", &child)
            .unwrap()
            .is_none()
    );
    assert!(
        plane
            .reserve("paused-reserve", "new-round", &child, 1, 0.0)
            .is_err()
    );
    assert!(
        plane
            .ack_worker_pending("paused-ack", &child, "message-1")
            .is_err()
    );
    // The old in-flight round can still reconcile what it consumed while stopping.
    plane
        .reconcile_reservation("reconcile", "old-round", &child, 3, 0.05)
        .unwrap();
    let paused = plane.supervisor.snapshot().unwrap();
    plane
        .cancel_running_worker("query-cancelled", &child)
        .unwrap();
    plane
        .settle_worker("late-result", &child, Err("interrupted".into()))
        .unwrap();
    assert_eq!(plane.supervisor.snapshot().unwrap(), paused);
    plane
        .resume_worker("resume", Some(&parent), &child)
        .unwrap();
    let mut expected = paused;
    expected
        .runs
        .iter_mut()
        .find(|run| run.spec.id == child)
        .unwrap()
        .status = AgentStatus::Running;
    assert_eq!(plane.supervisor.snapshot().unwrap(), expected);
    let delivery = plane
        .lease_next_pending("resumed-lease", &child)
        .unwrap()
        .unwrap();
    assert_eq!(delivery.message_id, "message-1");
    plane
        .ack_worker_pending("resumed-ack", &child, "message-1")
        .unwrap();
    assert!(
        plane
            .pending_message_status(&child, "message-1")
            .unwrap()
            .unwrap()
            .acked_at_ms
            .is_some()
    );
}

#[test]
fn worker_control_scope_and_stale_retry_never_reapply_an_earlier_transition() {
    let (_root, plane, parent, child) = fixture();
    plane.launch("sibling", None, spec("sibling")).unwrap();
    let sibling = AgentId::new("sibling").unwrap();
    for target in [&parent, &sibling] {
        assert!(
            plane
                .interrupt_worker(format!("bad-{target:?}"), Some(&parent), target)
                .is_err()
        );
    }
    plane
        .interrupt_worker("pause-1", Some(&parent), &child)
        .unwrap();
    plane
        .resume_worker("resume-1", Some(&parent), &child)
        .unwrap();
    assert!(
        plane
            .interrupt_worker("pause-1", Some(&parent), &child)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        plane.snapshot(&child).unwrap().state,
        ControlAgentState::Running
    );
    plane
        .interrupt_worker("pause-2", Some(&parent), &child)
        .unwrap();
    assert!(
        plane
            .resume_worker("resume-1", Some(&parent), &child)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        plane.snapshot(&child).unwrap().state,
        ControlAgentState::Suspended
    );
    plane.cancel("cancel-parent", &parent).unwrap();
    assert!(
        plane
            .resume_worker("resume-1", Some(&parent), &child)
            .is_err(),
        "replay must check current caller authority"
    );
    plane.cancel("cancel-child", &child).unwrap();
    assert!(plane.resume_worker("revive", None, &child).is_err());
    plane
        .interrupt_worker("terminal-noop", None, &child)
        .unwrap();
    assert_eq!(
        plane.snapshot(&child).unwrap().state,
        ControlAgentState::Cancelled
    );
}

#[test]
fn suspended_agents_keep_capacity_and_resume_cannot_reset_the_wall_time() {
    let (_root, plane, _parent, child) = fixture();
    let plane = plane.with_max_active_agents(Some(2));
    plane.interrupt_worker("pause", None, &child).unwrap();
    assert!(plane.launch("over-limit", None, spec("extra")).is_err());
    plane
        .supervisor
        .commit("old-clock", "fixture", |orchestrator| {
            orchestrator.get_run_mut(&child).unwrap().started_at_ms = Some(1);
            Ok(())
        })
        .unwrap();
    let paused = plane.supervisor.snapshot().unwrap();
    assert!(plane.resume_worker("expired-resume", None, &child).is_err());
    assert_eq!(plane.supervisor.snapshot().unwrap(), paused);
}

#[test]
fn try_worker_lock_returns_without_executing_while_a_live_worker_owns_it() {
    let (root, plane, _parent, child) = fixture();
    let other = DurableAgentSupervisor::open(root.path().join("agents.jsonl")).unwrap();
    plane
        .supervisor
        .with_agent_worker_lock(&child, || {
            assert!(
                other
                    .try_with_agent_worker_lock(&child, || panic!("must not execute"))
                    .unwrap()
                    .is_none()
            );
        })
        .unwrap();
    assert_eq!(
        other.try_with_agent_worker_lock(&child, || 42).unwrap(),
        Some(42)
    );
}
