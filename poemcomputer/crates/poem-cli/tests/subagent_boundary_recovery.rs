use poem_cli::{
    CliContext, agent_runtime::load_subagent_transcript_snapshot,
    session_agent_state::SessionAgentStateRegistry,
};
use poem_protocol::{Message, MessageRole, SessionId};
use poem_session::{FileSessionStore, SessionStore, Transcript};
use std::sync::Arc;
fn root(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "poem-boundary-audit-{label}-{}",
        uuid::Uuid::new_v4()
    ))
}
#[test]
fn explicit_reopen_restores_new_handles_and_revokes_old_ones() {
    let root = root("restore");
    let registry = SessionAgentStateRegistry::default();
    let id = SessionId::new(format!("audit-{}", uuid::Uuid::new_v4())).unwrap();
    let old = registry
        .handles_for_session(&id, root.join("tasks"))
        .unwrap();
    registry.close_parent(id.as_str()).unwrap();
    registry.finish_parent_close(id.as_str(), true);
    poem_session::root_registry::mark_deleted(id.as_str()).unwrap();
    poem_session::root_registry::restore_deleted(id.as_str()).unwrap();
    assert!(!poem_session::root_registry::is_deleted(id.as_str()));
    assert!(
        registry
            .handles_for_session(&id, root.join("tasks"))
            .is_err()
    );
    registry.reopen_parent(id.as_str()).unwrap();
    let fresh = registry
        .handles_for_session(&id, root.join("tasks"))
        .unwrap();
    assert!(fresh.is_current());
    assert!(!old.is_current());
    drop(fresh);
    drop(old);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn duplicate_journal_writer_is_rejected_without_losing_events() {
    let root = root("writers");
    let mut a =
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "A")
            .unwrap();
    assert!(
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "B")
            .is_err()
    );
    a.append(serde_json::json!({"type":"content_delta","delta":"A result"}))
        .unwrap();
    a.append(serde_json::json!({"type":"round_finished"}))
        .unwrap();
    drop(a);
    let mut b =
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "B")
            .unwrap();
    b.append(serde_json::json!({"type":"round_finished"}))
        .unwrap();
    drop(b);
    let events = poem_cli::subagent_transcript::load_events(&root, "subagent-reader").unwrap();
    let mut seen = std::collections::HashSet::new();
    assert!(
        events
            .iter()
            .all(|event| seen.insert(event["sequence"].as_u64().unwrap()))
    );
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn repeated_session_id_rejects_another_root() {
    let root = root("scope");
    let registry = SessionAgentStateRegistry::default();
    let id = SessionId::new("copied-session-id").unwrap();
    let a = registry
        .handles_for_session(&id, root.join("workspace-a/tasks"))
        .unwrap();
    assert!(
        registry
            .handles_for_session(&id, root.join("workspace-b/tasks"))
            .is_err()
    );
    drop(a);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn invalid_owner_is_rejected_and_preserved() {
    let _locale = poem_i18n::scoped_language(poem_i18n::Locale::En);
    let root = root("owner");
    let store = FileSessionStore::new(
        poem_config::cache_migration::workspace_state_directory(&root).join("sessions"),
    );
    let id = SessionId::new("subagent-reader").unwrap();
    let path = store
        .save_transcript(
            &id,
            &Transcript::from_messages(&[Message::text(MessageRole::Assistant, "saved result")])
                .unwrap(),
        )
        .unwrap();
    std::fs::write(
        path.with_file_name("agent-owner.json"),
        "{\"parentSessionId\":",
    )
    .unwrap();
    let mut context = CliContext::snapshot().with_workspace_root(root.clone());
    context
        .config
        .insert("currentSessionId".into(), "parent-a".into());
    assert!(
        load_subagent_transcript_snapshot(&context, "reader")
            .unwrap_err()
            .to_string()
            .contains("invalid agent owner")
    );
    assert_eq!(
        std::fs::read_to_string(path.with_file_name("agent-owner.json")).unwrap(),
        "{\"parentSessionId\":"
    );
    drop(context);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn corrupt_events_allow_validated_final_transcript_with_warning() {
    let root = root("corrupt");
    let store = FileSessionStore::new(
        poem_config::cache_migration::workspace_state_directory(&root).join("sessions"),
    );
    let id = SessionId::new("subagent-reader").unwrap();
    let path = store
        .save_transcript(
            &id,
            &Transcript::from_messages(&[Message::text(
                MessageRole::Assistant,
                "saved final result",
            )])
            .unwrap(),
        )
        .unwrap();
    assert!(
        store
            .load_transcript_text(&id)
            .unwrap()
            .contains("saved final result")
    );
    std::fs::write(
        path.with_file_name("agent-events.jsonl"),
        "invalid completed line\n",
    )
    .unwrap();
    let context = CliContext::snapshot().with_workspace_root(root.clone());
    let snapshot = load_subagent_transcript_snapshot(&context, "reader").unwrap();
    assert_eq!(snapshot.warnings.len(), 1);
    assert!(!snapshot.messages.is_empty());
    drop(context);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn failed_recovery_can_retry_after_lock_repair() {
    let root = root("recovery");
    let registry = SessionAgentStateRegistry::default();
    let id = SessionId::new("recovery-poison").unwrap();
    let handles = registry
        .handles_for_session(&id, root.join("tasks"))
        .unwrap();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _lock = handles.task_manager.lock().unwrap();
        panic!("diagnostic lock poison");
    }));
    let context = Arc::new(CliContext::snapshot().with_workspace_root(root.clone()));
    let first = poem_cli::agent_runtime::shared_cli_agent_runtime(context.clone(), &handles);
    assert!(
        !handles
            .recovery_started
            .load(std::sync::atomic::Ordering::Acquire)
    );
    handles.task_manager.clear_poison();
    let second = poem_cli::agent_runtime::shared_cli_agent_runtime(context, &handles);
    assert!(
        handles
            .recovery_started
            .load(std::sync::atomic::Ordering::Acquire)
    );
    drop(first);
    drop(second);
    drop(handles);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn generation_revokes_old_writer_across_threads_and_restore() {
    let root = root("epoch");
    let parent = format!("epoch-{}", uuid::Uuid::new_v4());
    poem_cli::subagent_transcript::save_owner(&root, "subagent-reader", &parent).unwrap();
    let mut journal =
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "old")
            .unwrap();
    poem_session::root_registry::advance_generation(&parent).unwrap();
    let denied = std::thread::spawn(move || {
        journal
            .append(serde_json::json!({"type":"content_delta","delta":"stale"}))
            .is_err()
    })
    .join()
    .unwrap();
    assert!(denied);
    let mut fresh =
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "new")
            .unwrap();
    fresh
        .append(serde_json::json!({"type":"round_finished"}))
        .unwrap();
    drop(fresh);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
#[ignore]
fn writer_lease_child_process() {
    let root = std::path::PathBuf::from(std::env::var("POEM_TEST_WRITER_ROOT").unwrap());
    assert!(
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "child")
            .is_err()
    );
}
#[test]
fn writer_lease_excludes_another_process() {
    let root = root("process");
    let writer =
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "parent")
            .unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "writer_lease_child_process", "--ignored"])
        .env("POEM_TEST_WRITER_ROOT", &root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_task_directory_remains_compatible_with_cached_handles() {
    let root = root("legacy-root");
    let context = CliContext::snapshot().with_workspace_root(root.clone());
    let id = SessionId::new("legacy-compatible").unwrap();
    let legacy = poem_config::cache_migration::workspace_state_directory(&root)
        .join("sessions")
        .join(id.as_str())
        .join("tool-results/tasks");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("agent-supervisor.jsonl"), "").unwrap();
    let selected = poem_cli::runtime::session_agent_tasks_root(&context, &id);
    assert_eq!(selected, legacy);
    let handles = context
        .session_agent_state
        .handles_for_session(&id, selected.clone())
        .unwrap();
    assert!(
        context
            .session_agent_state
            .handles_for_session(&id, selected)
            .is_ok()
    );
    drop(handles);
    drop(context);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn frozen_task_root_does_not_follow_another_workspace() {
    let root = root("frozen-root");
    let mut context = CliContext::snapshot().with_workspace_root(root.join("workspace-b"));
    let id = SessionId::new("parent-a").unwrap();
    let frozen = root.join("workspace-a/.poemai/sessions/parent-a/tasks");
    context.config.insert(
        "sessionAgentTasksRoot".into(),
        frozen.to_string_lossy().into_owned(),
    );
    context
        .config
        .insert("sessionAgentTasksSessionId".into(), id.as_str().into());
    assert_eq!(
        poem_cli::runtime::session_agent_tasks_root(&context, &id),
        frozen
    );
    assert_ne!(
        poem_cli::runtime::session_agent_tasks_root(&context, &SessionId::new("parent-b").unwrap()),
        frozen
    );
}
