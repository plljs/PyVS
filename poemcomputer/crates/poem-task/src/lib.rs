//! PoemAI 任务系统。
//!
//! 本 crate 重建 TaskCreate、TaskList、TaskStop 和 background 的核心边界，
//! 包括任务依赖、输出捕获、pill 标签、优先级调度、进度追踪和任务图。

pub mod error;
pub mod manager;
pub mod pill_label;
mod snapshot_persistence;
pub mod stall_watchdog;
pub mod stop_task;
pub mod storage;
pub mod task;
pub mod work_graph;

pub use error::TaskError;
pub use manager::{
    TASK_METADATA_NOTIFIED_KEY, TaskManager, TaskManagerSnapshot, TaskRecoveryAudit,
    TaskRecoveryItem, TaskRecoveryStatus, TaskStats,
};
pub use pill_label::{
    BackgroundTaskSummary, DIAMOND_FILLED, DIAMOND_OPEN, UltraplanPhase, get_pill_label,
    pill_needs_cta,
};
pub use stall_watchdog::{
    NoopStallCallback, PROMPT_PATTERNS, STALL_CHECK_INTERVAL_MS, STALL_TAIL_BYTES,
    STALL_THRESHOLD_MS, StallNotification, StallWatchdog, StallWatchdogCallback,
    StallWatchdogConfig, looks_like_prompt,
};
pub use stop_task::{StopTaskError, StopTaskResult, get_command_description, is_stoppable};
pub use storage::{
    FileTaskStore, RemoteAgentMetadata, RemoteAgentMetadataStore, TaskClaimResult, TaskFileRecord,
    TaskFileStatus, TaskFileUpdate, TaskOutputDiskStore,
};
pub use task::{
    BackgroundTaskFooterItem, Task, TaskGraph, TaskId, TaskKind, TaskOutput, TaskOutputChunk,
    TaskOutputStream, TaskPriority, TaskProgress, TaskStatus, TaskStatusColor,
    TaskStatusDisplayOptions, TaskStatusIcon, TaskTag, TeammateActivityContext,
    describe_teammate_activity, generate_task_id_like_ts, generate_task_id_like_ts_with_bytes,
    is_terminal_status, should_hide_tasks_footer, task_status_color, task_status_icon,
};
pub use work_graph::{
    WorkAgentProjection, WorkEdge, WorkEdgeKind, WorkGraph, WorkNode, WorkNodeId, WorkNodeKind,
    WorkStatus, WorkTodoProjection,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::time::Duration;

    #[test]
    fn task_lifecycle() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        assert_eq!(mgr.list().len(), 1);
        mgr.start(&id).unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Running);
        mgr.finish(&id).unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Finished);
    }

    #[test]
    fn canonical_manager_rejects_duplicate_ids_without_overwriting_state() {
        let mut manager = TaskManager::default();
        let id = TaskId::new("unique").unwrap();
        manager
            .create(id.clone(), "original", TaskKind::Shell, false)
            .unwrap();
        manager.start(&id).unwrap();

        assert!(
            manager
                .create(id.clone(), "replacement", TaskKind::Agent, false)
                .is_err()
        );
        let task = manager.get(&id).unwrap();
        assert_eq!(task.title, "original");
        assert_eq!(task.kind, TaskKind::Shell);
        assert_eq!(task.status, TaskStatus::Running);
    }

    #[test]
    fn task_kind_legacy_type_and_id_prefix_match_ts_task_contract() {
        assert_eq!(TaskKind::Shell.legacy_type(), "local_bash");
        assert_eq!(TaskKind::Shell.legacy_id_prefix(), 'b');
        assert_eq!(TaskKind::Agent.legacy_type(), "local_agent");
        assert_eq!(TaskKind::Agent.legacy_id_prefix(), 'a');
        assert_eq!(TaskKind::RemoteAgent.legacy_type(), "remote_agent");
        assert_eq!(TaskKind::RemoteAgent.legacy_id_prefix(), 'r');
        assert_eq!(
            TaskKind::InProcessTeammate.legacy_type(),
            "in_process_teammate"
        );
        assert_eq!(TaskKind::InProcessTeammate.legacy_id_prefix(), 't');
        assert_eq!(TaskKind::Workflow.legacy_type(), "local_workflow");
        assert_eq!(TaskKind::Workflow.legacy_id_prefix(), 'w');
        assert_eq!(TaskKind::MonitorMcp.legacy_type(), "monitor_mcp");
        assert_eq!(TaskKind::MonitorMcp.legacy_id_prefix(), 'm');
        assert_eq!(TaskKind::Dream.legacy_type(), "dream");
        assert_eq!(TaskKind::Dream.legacy_id_prefix(), 'd');
    }

    #[test]
    fn generate_task_id_like_ts_uses_prefix_and_byte_mod_base36_alphabet() {
        let bytes = [0, 1, 9, 10, 35, 36, 37, 255];

        let id = generate_task_id_like_ts_with_bytes(TaskKind::Shell, bytes).unwrap();

        assert_eq!(id.as_str(), "b019az013");
        assert_eq!(id.as_str().len(), 9);
    }

    #[test]
    fn task_cancelled_on_create() {
        let mut mgr = TaskManager::default();
        let r = mgr.create(TaskId::new("t1").unwrap(), "demo", TaskKind::Shell, true);
        assert!(matches!(r, Err(TaskError::Cancelled)));
    }

    #[test]
    fn task_stop() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Agent, false)
            .unwrap();
        mgr.start(&id).unwrap();
        mgr.stop(&id, Duration::from_secs(1)).unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Stopped);
    }

    #[test]
    fn task_lifecycle_rejects_invalid_state_transitions() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();

        assert!(matches!(
            mgr.finish(&id),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.fail(&id, "not running"),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.stop(&id, Duration::from_secs(1)),
            Err(TaskError::InvalidInput { .. })
        ));

        mgr.start(&id).unwrap();
        assert!(matches!(
            mgr.start(&id),
            Err(TaskError::InvalidInput { .. })
        ));
        mgr.finish(&id).unwrap();
        assert!(matches!(
            mgr.start(&id),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.finish(&id),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.stop(&id, Duration::from_secs(1)),
            Err(TaskError::InvalidInput { .. })
        ));
    }

    #[test]
    fn task_update_compat_can_complete_pending_without_weakening_finish() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();

        assert!(matches!(
            mgr.finish(&id),
            Err(TaskError::InvalidInput { .. })
        ));
        mgr.mark_completed_for_update(&id).unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Finished);
        assert_eq!(mgr.stats().total_completed, 1);

        mgr.mark_completed_for_update(&id).unwrap();
        assert_eq!(mgr.stats().total_completed, 1);
    }

    #[test]
    fn agent_lifecycle_reopen_only_accepts_finished_background_agents() {
        let mut mgr = TaskManager::default();
        let done = TaskId::new("agent-done").unwrap();
        let failed = TaskId::new("agent-failed").unwrap();
        for id in [&done, &failed] {
            mgr.create_local_agent_for_lifecycle(id.clone(), "agent", "work", true, true)
                .unwrap();
        }
        mgr.mark_agent_completed_with_result_for_lifecycle(&done, Some("first".into()))
            .unwrap();
        mgr.mark_agent_failed_for_lifecycle(&failed, "boom")
            .unwrap();

        assert!(mgr.reopen_agent_for_lifecycle(&failed).is_err());
        assert_eq!(mgr.get(&failed).unwrap().status, TaskStatus::Failed);

        mgr.reopen_agent_for_lifecycle(&done).unwrap();
        let task = mgr.get(&done).unwrap();
        assert_eq!(task.status, TaskStatus::Running);
        assert!(task.finished_at_ms.is_none());
        assert!(task.is_background);
        assert!(task.is_background_running());
        // A Running task must not be reopened again.
        assert!(mgr.reopen_agent_for_lifecycle(&done).is_err());
    }

    #[test]
    fn agent_lifecycle_terminal_methods_unlock_pending_agent_like_ts() {
        let mut mgr = TaskManager::default();
        let completed = TaskId::new("agent-completed").unwrap();
        mgr.create_local_agent_for_lifecycle(
            completed.clone(),
            "agent done",
            "inspect repo",
            true,
            false,
        )
        .unwrap();
        mgr.append_output(&completed, "final answer", "").unwrap();

        assert!(matches!(
            mgr.finish(&completed),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(
            mgr.mark_agent_completed_with_result_for_lifecycle(
                &completed,
                Some("clean final answer".to_string()),
            )
            .unwrap()
        );
        let task = mgr.get(&completed).unwrap();
        assert_eq!(task.status, TaskStatus::Finished);
        assert_eq!(task.output.combined(), "final answer");
        assert_eq!(task.description, "agent done");
        assert_eq!(task.metadata.get("prompt").unwrap(), "inspect repo");
        assert_eq!(task.metadata.get("isBackgrounded").unwrap(), true);
        assert_eq!(task.metadata.get("retrieved").unwrap(), false);
        assert_eq!(task.metadata.get("result").unwrap(), "clean final answer");
        assert_eq!(mgr.stats().total_completed, 1);

        assert!(!mgr.mark_agent_completed_for_lifecycle(&completed).unwrap());
        assert_eq!(mgr.stats().total_completed, 1);

        let failed = TaskId::new("agent-failed").unwrap();
        mgr.create_local_agent_for_lifecycle(
            failed.clone(),
            "agent failed",
            "debug network",
            true,
            true,
        )
        .unwrap();
        assert!(
            mgr.mark_agent_failed_with_error_for_lifecycle(&failed, "network")
                .unwrap()
        );
        let failed_task = mgr.get(&failed).unwrap();
        assert_eq!(failed_task.status, TaskStatus::Failed);
        assert_eq!(failed_task.metadata.get("prompt").unwrap(), "debug network");
        assert_eq!(failed_task.metadata.get("error").unwrap(), "network");
        assert_eq!(mgr.stats().total_failed, 1);

        let stopped = TaskId::new("agent-stopped").unwrap();
        mgr.create_background(stopped.clone(), "agent stopped", TaskKind::Agent, vec![])
            .unwrap();
        assert!(mgr.mark_agent_stopped_for_lifecycle(&stopped).unwrap());
        assert_eq!(mgr.get(&stopped).unwrap().status, TaskStatus::Stopped);
        assert!(
            !mgr.mark_agent_failed_for_lifecycle(&stopped, "late")
                .unwrap()
        );
        assert_eq!(mgr.get(&stopped).unwrap().status, TaskStatus::Stopped);
    }

    #[test]
    fn remote_agent_lifecycle_registration_preserves_ts_state_fields() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("remote-agent-lifecycle").unwrap();
        mgr.create_remote_agent_for_lifecycle(
            id.clone(),
            "ultrareview",
            "session-remote-1",
            "Remote review",
            "/ultrareview 42",
            Some("toolu-remote".to_string()),
            Some(true),
            Some(false),
            Some(false),
            Some(serde_json::json!({
                "owner": "poem",
                "repo": "poem",
                "prNumber": 42,
            })),
            true,
        )
        .unwrap();

        let task = mgr.get(&id).unwrap();
        assert_eq!(task.kind, TaskKind::RemoteAgent);
        assert!(task.is_background);
        assert_eq!(task.status, TaskStatus::Running);
        assert_eq!(task.title, "Remote review");
        assert_eq!(task.description, "Remote review");
        assert_eq!(task.metadata.get("remoteTaskType").unwrap(), "ultrareview");
        assert_eq!(task.metadata.get("sessionId").unwrap(), "session-remote-1");
        assert_eq!(task.metadata.get("command").unwrap(), "/ultrareview 42");
        assert_eq!(task.metadata.get("title").unwrap(), "Remote review");
        assert_eq!(task.metadata.get("toolUseId").unwrap(), "toolu-remote");
        assert_eq!(task.metadata.get("isRemoteReview").unwrap(), true);
        assert_eq!(task.metadata.get("isUltraplan").unwrap(), false);
        assert_eq!(task.metadata.get("isLongRunning").unwrap(), false);
        assert_eq!(task.metadata.get("notified").unwrap(), false);
        assert_eq!(
            task.metadata.get("remoteTaskMetadata").unwrap(),
            &serde_json::json!({
                "owner": "poem",
                "repo": "poem",
                "prNumber": 42,
            })
        );
        assert_eq!(
            task.log.last().map(String::as_str),
            Some("remote_agent_lifecycle:registered")
        );
    }

    #[test]
    fn remote_agent_lifecycle_terminal_methods_preserve_result_and_error() {
        let mut mgr = TaskManager::default();
        let completed = TaskId::new("remote-agent-completed").unwrap();
        mgr.create_remote_agent_for_lifecycle(
            completed.clone(),
            "ultrareview",
            "session-completed",
            "Remote completed",
            "/ultrareview 42",
            None,
            Some(true),
            None,
            None,
            None,
            true,
        )
        .unwrap();
        assert!(
            mgr.mark_remote_agent_completed_for_lifecycle(
                &completed,
                Some("final review".to_string())
            )
            .unwrap()
        );
        assert!(
            !mgr.mark_remote_agent_completed_for_lifecycle(&completed, Some("late".to_string()))
                .unwrap()
        );
        let completed_task = mgr.get(&completed).unwrap();
        assert_eq!(completed_task.status, TaskStatus::Finished);
        assert_eq!(
            completed_task.metadata.get("result").unwrap(),
            "final review"
        );
        assert_eq!(
            completed_task.log.last().map(String::as_str),
            Some("remote_agent_lifecycle:completed")
        );

        let failed = TaskId::new("remote-agent-failed").unwrap();
        mgr.create_remote_agent_for_lifecycle(
            failed.clone(),
            "ultrareview",
            "session-failed",
            "Remote failed",
            "/ultrareview",
            None,
            Some(true),
            None,
            None,
            None,
            true,
        )
        .unwrap();
        assert!(
            mgr.mark_remote_agent_failed_for_lifecycle(&failed, "transport failed")
                .unwrap()
        );
        let failed_task = mgr.get(&failed).unwrap();
        assert_eq!(failed_task.status, TaskStatus::Failed);
        assert_eq!(
            failed_task.metadata.get("error").unwrap(),
            "transport failed"
        );
        assert_eq!(
            failed_task.log.last().map(String::as_str),
            Some("remote_agent_lifecycle:failed: transport failed")
        );
    }

    #[test]
    fn remote_agent_lifecycle_terminal_methods_reject_non_remote_tasks() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("local-agent").unwrap();
        mgr.create_background(id.clone(), "agent", TaskKind::Agent, vec![])
            .unwrap();
        assert!(matches!(
            mgr.mark_remote_agent_completed_for_lifecycle(&id, None),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.mark_remote_agent_failed_for_lifecycle(&id, "nope"),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.mark_remote_agent_stopped_for_lifecycle(&id),
            Err(TaskError::InvalidInput { .. })
        ));
    }

    #[test]
    fn agent_lifecycle_terminal_methods_do_not_apply_to_shell_tasks() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("shell-task").unwrap();
        mgr.create_background(id.clone(), "shell", TaskKind::Shell, vec![])
            .unwrap();

        assert!(matches!(
            mgr.mark_agent_completed_for_lifecycle(&id),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.mark_agent_failed_for_lifecycle(&id, "nope"),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(matches!(
            mgr.mark_agent_stopped_for_lifecycle(&id),
            Err(TaskError::InvalidInput { .. })
        ));
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Pending);
    }

    #[test]
    fn task_not_found() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("missing").unwrap();
        assert!(matches!(mgr.start(&id), Err(TaskError::NotFound { .. })));
    }

    #[test]
    fn task_dependencies() {
        let mut mgr = TaskManager::default();
        let dep_id = TaskId::new("dep").unwrap();
        let task_id = TaskId::new("task").unwrap();

        mgr.create(dep_id.clone(), "dependency", TaskKind::Shell, false)
            .unwrap();
        mgr.create_background(
            task_id.clone(),
            "main",
            TaskKind::Agent,
            vec![dep_id.clone()],
        )
        .unwrap();

        // Can't start — dependency not finished
        assert!(matches!(
            mgr.start(&task_id),
            Err(TaskError::DependencyNotMet)
        ));

        // Finish dependency, then start
        mgr.start(&dep_id).unwrap();
        mgr.finish(&dep_id).unwrap();
        mgr.start(&task_id).unwrap();
        assert_eq!(mgr.get(&task_id).unwrap().status, TaskStatus::Running);
    }

    #[test]
    fn task_output() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.append_output(&id, "hello\n", "").unwrap();
        mgr.append_output(&id, "", "err\n").unwrap();
        mgr.append_output(&id, "world", "").unwrap();
        let output = mgr.read_output(&id).unwrap();
        assert_eq!(output.stdout, "hello\nworld");
        assert_eq!(output.stderr, "err\n");
        assert_eq!(output.combined(), "hello\nerr\nworld");
        assert_eq!(output.chunks.len(), 3);
        assert_eq!(output.chunks[0].stream, TaskOutputStream::Stdout);
        assert_eq!(output.chunks[1].stream, TaskOutputStream::Stderr);
        assert_eq!(output.chunks[2].stream, TaskOutputStream::Stdout);
    }

    #[test]
    fn task_output_legacy_snapshot_without_chunks_keeps_stdout_stderr_fallback() {
        let output: TaskOutput =
            serde_json::from_str(r#"{"stdout":"out","stderr":"err"}"#).unwrap();
        assert!(output.chunks.is_empty());
        assert_eq!(output.combined(), "out\nerr");
    }

    #[test]
    fn task_pill_label() {
        let mut mgr = TaskManager::default();
        assert_eq!(mgr.pill_label(), "");

        let id1 = TaskId::new("t1").unwrap();
        mgr.create_background(id1.clone(), "shell job", TaskKind::Shell, vec![])
            .unwrap();
        mgr.start(&id1).unwrap();
        assert_eq!(mgr.pill_label(), "1 shell");

        let id2 = TaskId::new("t2").unwrap();
        mgr.create_background(id2.clone(), "another shell", TaskKind::Shell, vec![])
            .unwrap();
        mgr.start(&id2).unwrap();
        assert_eq!(mgr.pill_label(), "2 shells");
    }

    #[test]
    fn task_pill_label_mixed() {
        let mut mgr = TaskManager::default();
        let id1 = TaskId::new("t1").unwrap();
        let id2 = TaskId::new("t2").unwrap();
        mgr.create_background(id1.clone(), "shell", TaskKind::Shell, vec![])
            .unwrap();
        mgr.create_background(id2.clone(), "agent", TaskKind::Agent, vec![])
            .unwrap();
        mgr.start(&id1).unwrap();
        mgr.start(&id2).unwrap();
        assert_eq!(mgr.pill_label(), "2 background tasks");
    }

    #[test]
    fn task_fail() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.start(&id).unwrap();
        mgr.fail(&id, "timeout").unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Failed);
    }

    #[test]
    fn task_background_running() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create_background(id.clone(), "bg", TaskKind::Workflow, vec![])
            .unwrap();
        assert!(mgr.get(&id).unwrap().is_background_running());
        mgr.start(&id).unwrap();
        assert!(mgr.get(&id).unwrap().is_background_running());
        mgr.finish(&id).unwrap();
        assert!(!mgr.get(&id).unwrap().is_background_running());
    }

    #[test]
    fn task_pill_label_single_kind() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create_background(id.clone(), "workflow", TaskKind::Workflow, vec![])
            .unwrap();
        mgr.start(&id).unwrap();
        assert_eq!(mgr.pill_label(), "1 workflow");
    }

    #[test]
    fn task_empty_id_rejected() {
        assert!(TaskId::new("").is_err());
        assert!(TaskId::new("  ").is_err());
    }

    #[test]
    fn task_empty_title_allowed_like_ts_subject_string() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "", TaskKind::Shell, false).unwrap();
        assert_eq!(mgr.get(&id).unwrap().title, "");

        mgr.update_title(&id, "  ").unwrap();
        assert_eq!(mgr.get(&id).unwrap().title, "  ");

        let bg_id = TaskId::new("bg").unwrap();
        mgr.create_background(bg_id.clone(), "", TaskKind::Agent, vec![])
            .unwrap();
        assert_eq!(mgr.get(&bg_id).unwrap().title, "");

        let priority_id = TaskId::new("prio").unwrap();
        mgr.create_with_priority(
            priority_id.clone(),
            "",
            TaskKind::Workflow,
            TaskPriority::High,
        )
        .unwrap();
        assert_eq!(mgr.get(&priority_id).unwrap().title, "");
    }

    #[test]
    fn task_output_combined_empty() {
        let output = TaskOutput::default();
        assert!(output.is_empty());
        assert_eq!(output.combined(), "");
    }

    #[test]
    fn task_can_start_no_deps() {
        let task = Task {
            id: TaskId::new("t").unwrap(),
            title: "t".to_string(),
            description: String::new(),
            active_form: None,
            owner: None,
            kind: TaskKind::Shell,
            status: TaskStatus::Pending,
            is_background: false,
            depends_on: vec![],
            blocks: vec![],
            output: TaskOutput::default(),
            log: vec![],
            priority: TaskPriority::Normal,
            progress: None,
            tags: Vec::new(),
            metadata: HashMap::new(),
            retry_count: 0,
            max_retries: 0,
            created_at_ms: 0,
            started_at_ms: None,
            finished_at_ms: None,
        };
        assert!(task.can_start(&[]));
    }

    #[test]
    fn task_priority_scheduling() {
        let mut mgr = TaskManager::default();
        mgr.create_with_priority(
            TaskId::new("low").unwrap(),
            "low priority",
            TaskKind::Shell,
            TaskPriority::Low,
        )
        .unwrap();
        mgr.create_with_priority(
            TaskId::new("high").unwrap(),
            "high priority",
            TaskKind::Shell,
            TaskPriority::High,
        )
        .unwrap();

        let next = mgr.next_scheduled().unwrap();
        assert_eq!(next.as_str(), "high");
    }

    #[test]
    fn task_progress_tracking() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.update_progress(&id, 5, 10, "step 5").unwrap();
        let task = mgr.get(&id).unwrap();
        let progress = task.progress.as_ref().unwrap();
        assert_eq!(progress.percent(), 50);
    }

    #[test]
    fn task_retry() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.set_max_retries(&id, 3).unwrap();
        mgr.start(&id).unwrap();
        mgr.fail(&id, "error").unwrap();
        assert!(mgr.get(&id).unwrap().can_retry());
        mgr.retry(&id).unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Pending);
    }

    #[test]
    fn task_mark_pending_resets_timing() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.start(&id).unwrap();
        mgr.finish(&id).unwrap();
        mgr.mark_pending(&id).unwrap();
        let task = mgr.get(&id).unwrap();
        assert_eq!(task.status, TaskStatus::Pending);
        assert!(task.started_at_ms.is_none());
        assert!(task.finished_at_ms.is_none());
    }

    #[test]
    fn task_pause_resume() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.start(&id).unwrap();
        mgr.pause(&id).unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Paused);
        mgr.resume(&id).unwrap();
        assert_eq!(mgr.get(&id).unwrap().status, TaskStatus::Running);
    }

    #[test]
    fn task_tags() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.add_tag(&id, "important").unwrap();
        mgr.add_tag(&id, "backend").unwrap();
        let tasks = mgr.list_by_tag("important");
        assert_eq!(tasks.len(), 1);
    }

    #[test]
    fn task_stats() {
        let mut mgr = TaskManager::default();
        mgr.create(TaskId::new("t1").unwrap(), "a", TaskKind::Shell, false)
            .unwrap();
        mgr.create(TaskId::new("t2").unwrap(), "b", TaskKind::Agent, false)
            .unwrap();
        let stats = mgr.stats();
        assert_eq!(stats.total, 2);
        assert_eq!(stats.pending, 2);
    }

    #[test]
    fn task_update_title_and_delete() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create_detailed(
            id.clone(),
            "old",
            "old description",
            Some("Running old".to_string()),
            Some("alice".to_string()),
            TaskKind::Shell,
            false,
        )
        .unwrap();
        mgr.update_title(&id, "new").unwrap();
        mgr.update_description(&id, "new description").unwrap();
        mgr.update_active_form(&id, Some("Running new".to_string()))
            .unwrap();
        mgr.update_owner(&id, Some("bob".to_string())).unwrap();
        assert_eq!(mgr.get(&id).unwrap().title, "new");
        assert_eq!(mgr.get(&id).unwrap().description, "new description");
        assert_eq!(
            mgr.get(&id).unwrap().active_form.as_deref(),
            Some("Running new")
        );
        assert_eq!(mgr.get(&id).unwrap().owner.as_deref(), Some("bob"));
        mgr.delete(&id).unwrap();
        assert!(mgr.get(&id).is_none());
    }

    #[test]
    fn task_block_relationship_updates_both_sides() {
        let mut mgr = TaskManager::default();
        let blocker = TaskId::new("blocker").unwrap();
        let blocked = TaskId::new("blocked").unwrap();
        mgr.create(blocker.clone(), "blocker", TaskKind::Shell, false)
            .unwrap();
        mgr.create(blocked.clone(), "blocked", TaskKind::Shell, false)
            .unwrap();

        assert!(mgr.block_task(&blocker, &blocked).unwrap());
        assert!(!mgr.block_task(&blocker, &blocked).unwrap());
        assert_eq!(mgr.get(&blocker).unwrap().blocks, vec![blocked.clone()]);
        assert_eq!(mgr.get(&blocked).unwrap().depends_on, vec![blocker]);
    }

    #[test]
    fn task_delete_removes_block_references() {
        let mut mgr = TaskManager::default();
        let blocker = TaskId::new("blocker").unwrap();
        let blocked = TaskId::new("blocked").unwrap();
        mgr.create(blocker.clone(), "blocker", TaskKind::Shell, false)
            .unwrap();
        mgr.create(blocked.clone(), "blocked", TaskKind::Shell, false)
            .unwrap();
        mgr.block_task(&blocker, &blocked).unwrap();

        mgr.delete(&blocker).unwrap();
        let remaining = mgr.get(&blocked).unwrap();
        assert!(remaining.depends_on.is_empty());
        assert!(remaining.blocks.is_empty());
        assert!(
            remaining
                .log
                .iter()
                .any(|entry| entry == "task_reference_removed:blocker")
        );
    }

    #[test]
    fn task_graph_cycle_detection() {
        let mut graph = TaskGraph::new();
        let a = TaskId::new("a").unwrap();
        let b = TaskId::new("b").unwrap();
        graph.add_node(a.clone());
        graph.add_node(b.clone());
        graph.add_edge(a.clone(), b.clone());
        graph.add_edge(b.clone(), a.clone());
        assert!(graph.has_cycle());
    }

    #[test]
    fn manager_rejects_dependency_cycle_before_persisting_edges() {
        let mut manager = TaskManager::default();
        let first = TaskId::new("first").unwrap();
        let second = TaskId::new("second").unwrap();
        manager
            .create(first.clone(), "first", TaskKind::Workflow, false)
            .unwrap();
        manager
            .create(second.clone(), "second", TaskKind::Workflow, false)
            .unwrap();
        manager.block_task(&first, &second).unwrap();
        assert!(matches!(
            manager.block_task(&second, &first),
            Err(TaskError::InvalidInput { .. })
        ));
        assert!(!manager.graph().has_cycle());
    }

    #[test]
    fn task_graph_topological_sort() {
        let mut graph = TaskGraph::new();
        let a = TaskId::new("a").unwrap();
        let b = TaskId::new("b").unwrap();
        let c = TaskId::new("c").unwrap();
        graph.add_node(a.clone());
        graph.add_node(b.clone());
        graph.add_node(c.clone());
        graph.add_edge(b.clone(), a.clone());
        graph.add_edge(c.clone(), b.clone());
        let order = graph.topological_sort().unwrap();
        // a should come before b, b before c
        let pos_a = order.iter().position(|id| id == &a).unwrap();
        let pos_b = order.iter().position(|id| id == &b).unwrap();
        let pos_c = order.iter().position(|id| id == &c).unwrap();
        assert!(pos_a < pos_b);
        assert!(pos_b < pos_c);
    }

    #[test]
    fn task_graph_topological_sort_is_deterministic_for_parallel_roots() {
        let mut graph = TaskGraph::new();
        let c = TaskId::new("c").unwrap();
        let a = TaskId::new("a").unwrap();
        let b = TaskId::new("b").unwrap();
        let final_task = TaskId::new("final").unwrap();

        // 故意以非词法顺序插入根节点。稳定的调度器不得
        // 继承 HashMap 迭代随机性或调用者插入顺序。
        for id in [&c, &a, &b, &final_task] {
            graph.add_node(id.clone());
        }
        graph.add_edge(final_task.clone(), c.clone());
        graph.add_edge(final_task.clone(), a.clone());
        graph.add_edge(final_task.clone(), b.clone());

        let expected = vec![a, b, c, final_task];
        for _ in 0..16 {
            assert_eq!(graph.topological_sort().unwrap(), expected);
        }
    }

    #[test]
    fn task_metadata() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("t1").unwrap();
        mgr.create(id.clone(), "demo", TaskKind::Shell, false)
            .unwrap();
        mgr.set_metadata(&id, "repo", "poemai").unwrap();
        let task = mgr.get(&id).unwrap();
        assert_eq!(task.metadata.get("repo").unwrap(), "poemai");
        mgr.merge_metadata(
            &id,
            serde_json::json!({
                "repo": null,
                "priority": 3,
                "tags": ["rust", "migration"]
            })
            .as_object()
            .unwrap()
            .clone(),
        )
        .unwrap();
        let task = mgr.get(&id).unwrap();
        assert!(!task.metadata.contains_key("repo"));
        assert_eq!(task.metadata.get("priority").unwrap(), 3);
        assert_eq!(
            task.metadata.get("tags").unwrap().as_array().unwrap().len(),
            2
        );
    }

    #[test]
    fn task_notified_lifecycle_matches_ts_check_and_set() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("agent-notify").unwrap();
        mgr.create_background(id.clone(), "agent", TaskKind::Agent, vec![])
            .unwrap();

        assert!(mgr.mark_notified_for_lifecycle(&id).unwrap());
        let task = mgr.get(&id).unwrap();
        assert_eq!(task.metadata.get(TASK_METADATA_NOTIFIED_KEY).unwrap(), true);
        assert!(task.log.iter().any(|entry| entry == "notified"));

        assert!(!mgr.mark_notified_for_lifecycle(&id).unwrap());
        let notified_logs = mgr
            .get(&id)
            .unwrap()
            .log
            .iter()
            .filter(|entry| entry.as_str() == "notified")
            .count();
        assert_eq!(notified_logs, 1);
    }

    #[test]
    fn task_notified_lifecycle_is_generic_like_ts_tasks() {
        let mut mgr = TaskManager::default();
        let shell = TaskId::new("shell-notify").unwrap();
        let workflow = TaskId::new("workflow-notify").unwrap();
        mgr.create_background(shell.clone(), "shell", TaskKind::Shell, vec![])
            .unwrap();
        mgr.create(workflow.clone(), "workflow", TaskKind::Workflow, false)
            .unwrap();

        assert!(mgr.mark_notified_for_lifecycle(&shell).unwrap());
        assert!(mgr.mark_notified_for_lifecycle(&workflow).unwrap());
        assert!(!mgr.mark_notified_for_lifecycle(&shell).unwrap());
        assert_eq!(
            mgr.get(&workflow)
                .unwrap()
                .metadata
                .get(TASK_METADATA_NOTIFIED_KEY)
                .unwrap(),
            true
        );
    }

    #[test]
    fn task_notified_lifecycle_persists_through_snapshot() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("persist-notified").unwrap();
        mgr.create_background(id.clone(), "agent", TaskKind::Agent, vec![])
            .unwrap();
        assert!(mgr.mark_notified_for_lifecycle(&id).unwrap());

        let mut restored = TaskManager::from_snapshot(mgr.snapshot()).unwrap();
        assert_eq!(
            restored
                .get(&id)
                .unwrap()
                .metadata
                .get(TASK_METADATA_NOTIFIED_KEY)
                .unwrap(),
            true
        );
        assert!(!restored.mark_notified_for_lifecycle(&id).unwrap());
    }

    #[test]
    fn task_list_by_status() {
        let mut mgr = TaskManager::default();
        mgr.create(TaskId::new("t1").unwrap(), "a", TaskKind::Shell, false)
            .unwrap();
        mgr.create(TaskId::new("t2").unwrap(), "b", TaskKind::Shell, false)
            .unwrap();
        mgr.start(&TaskId::new("t1").unwrap()).unwrap();
        let running = mgr.list_by_status(TaskStatus::Running);
        assert_eq!(running.len(), 1);
        let pending = mgr.list_by_status(TaskStatus::Pending);
        assert_eq!(pending.len(), 1);
    }

    #[test]
    fn task_snapshot_restores_background_output_and_stats() {
        let mut mgr = TaskManager::default();
        let id = TaskId::new("bg-1").unwrap();
        mgr.create_background(id.clone(), "agent job", TaskKind::Agent, vec![])
            .unwrap();
        mgr.start(&id).unwrap();
        mgr.append_output(&id, "stdout line\n", "stderr line\n")
            .unwrap();
        mgr.update_progress(&id, 1, 2, "halfway").unwrap();
        mgr.set_metadata(&id, "session", "s1").unwrap();

        let restored = TaskManager::from_snapshot(mgr.snapshot()).unwrap();
        let task = restored.get(&id).unwrap();
        assert_eq!(task.status, TaskStatus::Running);
        assert!(task.is_background);
        assert_eq!(task.output.stdout, "stdout line\n");
        assert_eq!(task.output.stderr, "stderr line\n");
        assert_eq!(task.output.combined(), "stdout line\nstderr line\n");
        assert_eq!(task.progress.as_ref().unwrap().percent(), 50);
        assert_eq!(task.metadata.get("session").unwrap(), "s1");
        assert_eq!(restored.stats().total_created, 1);
    }

    #[test]
    fn task_status_serializes_to_ts_compatible_values() {
        assert_eq!(
            serde_json::to_string(&TaskStatus::Pending).unwrap(),
            "\"pending\""
        );
        assert_eq!(
            serde_json::to_string(&TaskStatus::Running).unwrap(),
            "\"running\""
        );
        assert_eq!(
            serde_json::to_string(&TaskStatus::Finished).unwrap(),
            "\"completed\""
        );
        assert_eq!(
            serde_json::to_string(&TaskStatus::Failed).unwrap(),
            "\"failed\""
        );
        assert_eq!(
            serde_json::to_string(&TaskStatus::Stopped).unwrap(),
            "\"killed\""
        );

        let mut mgr = TaskManager::default();
        let id = TaskId::new("bg-ts-status").unwrap();
        mgr.create_background(id, "agent job", TaskKind::Agent, vec![])
            .unwrap();
        let json = serde_json::to_string(&mgr.snapshot()).unwrap();

        assert!(json.contains("\"status\":\"pending\""));
        assert!(!json.contains("\"Pending\""));
    }

    #[test]
    fn task_status_deserializes_ts_task_and_background_values() {
        assert_eq!(
            serde_json::from_str::<TaskStatus>("\"in_progress\"").unwrap(),
            TaskStatus::Running
        );
        assert_eq!(
            serde_json::from_str::<TaskStatus>("\"completed\"").unwrap(),
            TaskStatus::Finished
        );
        assert_eq!(
            serde_json::from_str::<TaskStatus>("\"killed\"").unwrap(),
            TaskStatus::Stopped
        );
        assert_eq!(
            serde_json::from_str::<TaskStatus>("\"Running\"").unwrap(),
            TaskStatus::Running
        );
        assert_eq!(
            serde_json::from_str::<TaskStatus>("\"Finished\"").unwrap(),
            TaskStatus::Finished
        );
    }

    #[test]
    fn task_recovery_audit_classifies_background_tasks() {
        let mut mgr = TaskManager::default();
        let done = TaskId::new("done").unwrap();
        let resumable = TaskId::new("resumable").unwrap();
        let waiting = TaskId::new("waiting").unwrap();
        let missing = TaskId::new("missing").unwrap();
        let paused = TaskId::new("paused").unwrap();
        let terminal = TaskId::new("terminal").unwrap();
        let absent = TaskId::new("absent").unwrap();

        mgr.create(done.clone(), "done", TaskKind::Shell, false)
            .unwrap();
        mgr.start(&done).unwrap();
        mgr.finish(&done).unwrap();
        mgr.create_background(resumable.clone(), "resumable", TaskKind::Agent, vec![done])
            .unwrap();
        mgr.append_output(&resumable, "out", "").unwrap();
        mgr.create_background(
            waiting.clone(),
            "waiting",
            TaskKind::Agent,
            vec![resumable.clone()],
        )
        .unwrap();
        mgr.create_background(missing.clone(), "missing", TaskKind::Agent, vec![absent])
            .unwrap();
        mgr.create_background(paused.clone(), "paused", TaskKind::Agent, vec![])
            .unwrap();
        mgr.start(&paused).unwrap();
        mgr.pause(&paused).unwrap();
        mgr.create_background(terminal.clone(), "terminal", TaskKind::Agent, vec![])
            .unwrap();
        mgr.start(&terminal).unwrap();
        mgr.stop(&terminal, Duration::from_secs(1)).unwrap();

        let audit = mgr.recovery_audit();

        assert_eq!(audit.background_total, 5);
        assert_eq!(audit.resumable_background, 1);
        assert_eq!(audit.waiting_dependencies, 1);
        assert_eq!(audit.missing_dependencies, 1);
        assert_eq!(audit.paused_background, 1);
        assert_eq!(audit.terminal_background, 1);
        assert_eq!(audit.recoverable_output_bytes, 3);
        assert!(audit.items.iter().any(|item| {
            item.id == resumable && item.recovery_status == TaskRecoveryStatus::Resumable
        }));
        assert!(audit.items.iter().any(|item| {
            item.id == waiting && item.recovery_status == TaskRecoveryStatus::WaitingDependencies
        }));
        assert!(audit.items.iter().any(|item| {
            item.id == missing
                && item.recovery_status == TaskRecoveryStatus::MissingDependencies
                && item.missing_dependencies.len() == 1
        }));
    }

    #[test]
    fn task_status_ui_contract_matches_legacy_precedence() {
        assert!(is_terminal_status(TaskStatus::Finished));
        assert!(is_terminal_status(TaskStatus::Failed));
        assert!(is_terminal_status(TaskStatus::Stopped));
        assert!(!is_terminal_status(TaskStatus::Running));

        assert_eq!(
            task_status_icon(
                TaskStatus::Finished,
                TaskStatusDisplayOptions {
                    has_error: true,
                    ..Default::default()
                }
            ),
            TaskStatusIcon::Cross
        );
        assert_eq!(
            task_status_icon(
                TaskStatus::Running,
                TaskStatusDisplayOptions {
                    awaiting_approval: true,
                    ..Default::default()
                }
            ),
            TaskStatusIcon::Question
        );
        assert_eq!(
            task_status_icon(
                TaskStatus::Running,
                TaskStatusDisplayOptions {
                    shutdown_requested: true,
                    ..Default::default()
                }
            ),
            TaskStatusIcon::Warning
        );
        assert_eq!(
            task_status_icon(
                TaskStatus::Running,
                TaskStatusDisplayOptions {
                    is_idle: true,
                    ..Default::default()
                }
            ),
            TaskStatusIcon::Ellipsis
        );
        assert_eq!(
            task_status_icon(TaskStatus::Running, TaskStatusDisplayOptions::default()),
            TaskStatusIcon::Play
        );
        assert_eq!(
            task_status_icon(TaskStatus::Finished, TaskStatusDisplayOptions::default()),
            TaskStatusIcon::Tick
        );
        assert_eq!(
            task_status_icon(TaskStatus::Stopped, TaskStatusDisplayOptions::default()),
            TaskStatusIcon::Cross
        );
        assert_eq!(
            task_status_icon(TaskStatus::Pending, TaskStatusDisplayOptions::default()),
            TaskStatusIcon::Bullet
        );

        assert_eq!(
            task_status_color(
                TaskStatus::Finished,
                TaskStatusDisplayOptions {
                    has_error: true,
                    ..Default::default()
                }
            ),
            TaskStatusColor::Error
        );
        assert_eq!(
            task_status_color(
                TaskStatus::Finished,
                TaskStatusDisplayOptions {
                    awaiting_approval: true,
                    ..Default::default()
                }
            ),
            TaskStatusColor::Warning
        );
        assert_eq!(
            task_status_color(
                TaskStatus::Finished,
                TaskStatusDisplayOptions {
                    is_idle: true,
                    ..Default::default()
                }
            ),
            TaskStatusColor::Background
        );
        assert_eq!(
            task_status_color(TaskStatus::Finished, TaskStatusDisplayOptions::default()),
            TaskStatusColor::Success
        );
        assert_eq!(
            task_status_color(TaskStatus::Failed, TaskStatusDisplayOptions::default()),
            TaskStatusColor::Error
        );
        assert_eq!(
            task_status_color(TaskStatus::Stopped, TaskStatusDisplayOptions::default()),
            TaskStatusColor::Warning
        );

        assert_eq!(
            describe_teammate_activity(&TeammateActivityContext {
                shutdown_requested: true,
                recent_activity_summary: Some("ignored".to_string()),
                ..Default::default()
            }),
            "stopping"
        );
        assert_eq!(
            describe_teammate_activity(&TeammateActivityContext {
                awaiting_plan_approval: true,
                ..Default::default()
            }),
            "awaiting approval"
        );
        assert_eq!(
            describe_teammate_activity(&TeammateActivityContext {
                is_idle: true,
                ..Default::default()
            }),
            "idle"
        );
        assert_eq!(
            describe_teammate_activity(&TeammateActivityContext {
                recent_activity_summary: Some("reading files".to_string()),
                last_activity_description: Some("searching".to_string()),
                ..Default::default()
            }),
            "reading files"
        );
        assert_eq!(
            describe_teammate_activity(&TeammateActivityContext {
                last_activity_description: Some("searching".to_string()),
                ..Default::default()
            }),
            "searching"
        );
        assert_eq!(
            describe_teammate_activity(&TeammateActivityContext::default()),
            "working"
        );

        let teammate = BackgroundTaskFooterItem {
            is_background: true,
            is_in_process_teammate: true,
            is_panel_agent: false,
        };
        let shell = BackgroundTaskFooterItem {
            is_background: true,
            is_in_process_teammate: false,
            is_panel_agent: false,
        };
        assert!(!should_hide_tasks_footer(&[teammate], false, false));
        assert!(should_hide_tasks_footer(&[teammate], true, false));
        assert!(!should_hide_tasks_footer(&[teammate, shell], true, false));
        assert!(!should_hide_tasks_footer(&[], true, false));
    }

    #[test]
    fn task_snapshot_file_roundtrip_restores_output() {
        let temp = std::env::temp_dir().join(format!("poem-task-snapshot-{}", std::process::id()));
        let path = temp.join("tasks.json");
        let _ = std::fs::remove_dir_all(&temp);

        let mut mgr = TaskManager::default();
        let id = TaskId::new("bg-file").unwrap();
        mgr.create_background(id.clone(), "shell job", TaskKind::Shell, vec![])
            .unwrap();
        mgr.append_output(&id, "persisted", "").unwrap();
        mgr.save_snapshot(&path).unwrap();

        let restored = TaskManager::load_snapshot(&path).unwrap();
        assert_eq!(
            restored.read_output(&id).unwrap().combined(),
            "persisted".to_string()
        );
        assert_eq!(restored.pill_label(), "1 shell");

        let _ = std::fs::remove_dir_all(&temp);
    }
}
