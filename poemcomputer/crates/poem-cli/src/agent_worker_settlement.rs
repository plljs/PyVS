//! Project the journal's accepted worker outcome into the existing Task/output views.
use super::*;

pub(super) fn completed_output_text(output: String) -> String {
    serde_json::from_str(&output)
        .ok()
        .and_then(|value| agent_output_text(&value))
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(output)
}

pub(super) fn settle_background_worker(
    plane: &DurableAgentControlPlane,
    task_manager: &Arc<Mutex<TaskManager>>,
    task_snapshot_path: &std::path::Path,
    output_store: Option<&TaskOutputDiskStore>,
    agent_id: &AgentId,
    task_id: &TaskId,
    worker_epoch: &str,
    cancelled: bool,
    result: Result<AgentQueryRound, CliError>,
) -> Result<(), String> {
    if cancelled {
        plane
            .cancel_running_worker(
                format!("agent-cancelled:{}:{worker_epoch}", agent_id.as_str()),
                agent_id,
            )
            .map_err(|error| error.to_string())?;
    }
    let result = result
        .map(|round| Some(round.output.to_string()))
        .map_err(|error| error.to_string());
    let settled = plane
        .settle_worker(
            format!("agent-worker-settle:{}:{worker_epoch}", agent_id.as_str()),
            agent_id,
            result,
        )
        .map_err(|error| error.to_string())?;
    match settled.status {
        poem_agent::AgentStatus::Cancelled => {
            persist_cancelled_agent_task(task_manager, task_snapshot_path, task_id)
        }
        poem_agent::AgentStatus::Finished | poem_agent::AgentStatus::Failed => {
            let completed = settled.status == poem_agent::AgentStatus::Finished;
            let text = if completed {
                completed_output_text(settled.output)
            } else {
                settled
                    .error
                    .unwrap_or_else(|| "Agent worker failed without a recorded reason".into())
            };
            // Keep clean TaskOutput text and existing disk output behavior. The
            // authoritative terminal decision is never replaced by a view I/O error.
            if let Some(store) = output_store {
                store
                    .append_task_output(task_id, &format!("{text}\n"))
                    .map_err(|error| error.to_string())?;
            }
            let mut manager = task_manager
                .lock()
                .map_err(|_| t("agent.taskManagerLockFailed"))?;
            let previous = manager.clone();
            let updated = if completed {
                manager.mark_agent_completed_with_result_for_lifecycle(task_id, Some(text))
            } else {
                manager.mark_agent_failed_for_lifecycle(task_id, text)
            };
            updated.map_err(|error| error.to_string())?;
            if let Err(error) = manager.save_snapshot(task_snapshot_path) {
                manager.restore_memory(previous);
                return Err(error.to_string());
            }
            Ok(())
        }
        // A nonterminal authority must not become a terminal Task merely because
        // an old worker returned. Resume/continuation belongs to its controller.
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (
        tempfile::TempDir,
        Arc<DurableAgentSupervisor>,
        DurableAgentControlPlane,
        Arc<Mutex<TaskManager>>,
        AgentId,
        TaskId,
    ) {
        let root = tempfile::tempdir().unwrap();
        let supervisor = Arc::new(
            DurableAgentSupervisor::open(root.path().join("agent-supervisor.jsonl")).unwrap(),
        );
        let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
        let agent_id = AgentId::new("worker").unwrap();
        let task_id = TaskId::new("worker").unwrap();
        plane
            .launch(
                "launch",
                None,
                AgentSpec {
                    id: agent_id.clone(),
                    role: "worker".into(),
                    prompt: "work".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        let mut manager = TaskManager::default();
        manager
            .create_local_agent_for_lifecycle(task_id.clone(), "worker", "work", true, true)
            .unwrap();
        manager
            .save_snapshot(&root.path().join("tasks.json"))
            .unwrap();
        (
            root,
            supervisor,
            plane,
            Arc::new(Mutex::new(manager)),
            agent_id,
            task_id,
        )
    }

    fn result(failed: bool) -> Result<AgentQueryRound, CliError> {
        if failed {
            return Err(CliError::Config {
                reason: "stale worker failure".into(),
            });
        }
        Ok(AgentQueryRound {
            output: serde_json::json!({"content":[{"type":"text","text":"stale worker result"}]}),
            history: Vec::new(),
            usage: AgentUsage::default(),
        })
    }

    #[test]
    fn background_worker_settlement_uses_the_authoritative_outcome_before_task_and_output_views() {
        for expected in [
            poem_agent::AgentStatus::Cancelled,
            poem_agent::AgentStatus::Finished,
            poem_agent::AgentStatus::Failed,
        ] {
            for failed in [false, true] {
                let (root, supervisor, plane, manager, agent, task) = fixture();
                let external = DurableAgentControlPlane::with_defaults(Arc::new(
                    DurableAgentSupervisor::open(supervisor.journal_path()).unwrap(),
                ));
                match expected {
                    poem_agent::AgentStatus::Cancelled => external.cancel("external-decision", &agent).unwrap(),
                    poem_agent::AgentStatus::Finished => external.complete("external-decision", &agent,
                        Some(serde_json::json!({"content":[{"type":"text","text":"accepted result"}]}).to_string())).unwrap(),
                    _ => external.fail("external-decision", &agent, "accepted error").unwrap(),
                }
                let accepted = external.supervisor().snapshot().unwrap();
                // No watchdog or in-memory cancellation signal: this deterministically
                // exercises the stale-result window of the real worker finalizer.
                settle_background_worker(
                    &plane,
                    &manager,
                    &root.path().join("tasks.json"),
                    None,
                    &agent,
                    &task,
                    "late-worker",
                    false,
                    result(failed),
                )
                .unwrap();
                assert_eq!(supervisor.snapshot().unwrap(), accepted);
                let view = manager.lock().unwrap().get(&task).unwrap().clone();
                match expected {
                    poem_agent::AgentStatus::Cancelled => {
                        assert_eq!(view.status, poem_task::TaskStatus::Stopped)
                    }
                    poem_agent::AgentStatus::Finished => {
                        assert_eq!(view.status, poem_task::TaskStatus::Finished);
                        assert_eq!(view.metadata["result"], "accepted result");
                    }
                    _ => {
                        assert_eq!(view.status, poem_task::TaskStatus::Failed);
                        assert_eq!(view.metadata["error"], "accepted error");
                    }
                }
                assert_eq!(
                    TaskManager::load_snapshot(&root.path().join("tasks.json"))
                        .unwrap()
                        .get(&task)
                        .unwrap()
                        .status,
                    view.status
                );
            }
        }
    }

    #[test]
    fn background_worker_settlement_preserves_completion_when_task_projection_save_fails() {
        let (root, supervisor, plane, manager, agent, task) = fixture();
        let blocked = root.path().join("snapshot-is-directory");
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            settle_background_worker(
                &plane,
                &manager,
                &blocked,
                None,
                &agent,
                &task,
                "projection-failure",
                false,
                result(false)
            )
            .is_err()
        );
        let decided = supervisor.snapshot().unwrap();
        assert_eq!(decided.runs[0].status, poem_agent::AgentStatus::Finished);
        assert_eq!(
            manager.lock().unwrap().get(&task).unwrap().status,
            poem_task::TaskStatus::Running
        );
        // Existing Task reconciliation repairs the failed view from the accepted
        // decision; it never has to run the model or its tools a second time.
        let runtime = CliAgentRuntime::new(
            Arc::new(CliContext::snapshot().with_workspace_root(root.path().to_path_buf())),
            manager.clone(),
            supervisor.clone(),
            None,
            root.path().join("tasks.json"),
            Arc::new(SubagentQueryExecutor {
                run: Arc::new(|_, _, _, _, _, _, _| panic!("view repair must not invoke a model")),
            }),
            Arc::new(AtomicBool::new(false)),
        );
        runtime
            .finish_recovered_task(
                &task,
                Some(completed_output_text(decided.runs[0].output.clone())),
            )
            .unwrap();
        let view = manager.lock().unwrap().get(&task).unwrap().clone();
        assert_eq!(view.status, poem_task::TaskStatus::Finished);
        assert_eq!(view.metadata["result"], "stale worker result");
        assert_eq!(supervisor.snapshot().unwrap(), decided);
    }
}
