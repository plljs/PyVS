//! Third-round lifecycle, backup and storage regression coverage.
use poem_cli::{CliContext, session_agent_state::SessionAgentStateRegistry};
use poem_protocol::SessionId;
use poem_session::{SessionBundleEnvelope, SessionBundleV1, SessionMetadata, Transcript};
use std::sync::{Arc, atomic::Ordering};

fn fixture() -> (tempfile::TempDir, SessionAgentStateRegistry, SessionId) {
    (
        tempfile::tempdir().unwrap(),
        SessionAgentStateRegistry::default(),
        SessionId::new(format!("audit-{}", uuid::Uuid::new_v4())).unwrap(),
    )
}
fn write(root: &std::path::Path, relative: &str, text: &str) {
    let p = root.join(relative);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}
fn archive(source: &std::path::Path, parent: &str) -> serde_json::Value {
    write(
        source,
        "subagent-Reader/agent-owner.json",
        &serde_json::json!({"parentSessionId":parent}).to_string(),
    );
    write(
        source,
        "subagent-Reader/transcript.poemai.txt",
        "saved child",
    );
    poem_session::agent_archive::collect_agent_archive(source, parent).unwrap()
}
#[test]
fn revoked_handles_cannot_overwrite_replacement_snapshot() {
    let (root, registry, id) = fixture();
    let handles = registry
        .handles_for_session(&id, root.path().join("tasks"))
        .unwrap();
    poem_session::root_registry::advance_generation(id.as_str()).unwrap();
    assert!(!handles.is_current());
    std::fs::write(handles.task_snapshot_path(), "fresh replacement sentinel").unwrap();
    assert!(handles.persist_tasks().is_err());
    assert_eq!(
        std::fs::read_to_string(handles.task_snapshot_path()).unwrap(),
        "fresh replacement sentinel"
    );
}
#[test]
fn recovery_retries_after_snapshot_storage_repair() {
    let (root, registry, id) = fixture();
    let handles = registry
        .handles_for_session(&id, root.path().join("tasks"))
        .unwrap();
    let task = poem_task::TaskId::new("missing-request").unwrap();
    handles
        .task_manager
        .lock()
        .unwrap()
        .create_local_agent_for_lifecycle(task.clone(), "test", "test", true, true)
        .unwrap();
    // Complete writes fail deterministically without permissions or disk manipulation.
    std::fs::create_dir(handles.task_snapshot_path()).unwrap();
    let context = Arc::new(CliContext::snapshot().with_workspace_root(root.path().to_path_buf()));
    let runtime = poem_cli::agent_runtime::shared_cli_agent_runtime(context.clone(), &handles);
    assert!(!handles.recovery_started.load(Ordering::Acquire));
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
    std::fs::remove_dir(handles.task_snapshot_path()).unwrap();
    let again = poem_cli::agent_runtime::shared_cli_agent_runtime(context, &handles);
    assert!(handles.recovery_started.load(Ordering::Acquire));
    assert_eq!(
        handles
            .task_manager
            .lock()
            .unwrap()
            .get(&task)
            .unwrap()
            .status,
        poem_task::TaskStatus::Failed
    );
    drop(runtime);
    drop(again);
}
#[test]
#[cfg(windows)]
fn archive_rejects_case_alias_child_ids() {
    let source = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let mut value = archive(source.path(), "parent");
    let mut alias = value["children"][0].clone();
    alias["sessionId"] = "subagent-reader".into();
    value["children"].as_array_mut().unwrap().push(alias);
    assert!(
        poem_session::agent_archive::stage_agent_archive(stage.path(), "parent", &value).is_err()
    );
}
#[test]
fn restore_quarantines_obsolete_owned_children() {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let value = archive(source.path(), "parent");
    write(
        target.path(),
        "subagent-after-backup/agent-owner.json",
        r#"{"parentSessionId":"parent"}"#,
    );
    write(
        target.path(),
        "subagent-after-backup/transcript.poemai.txt",
        "not in backup",
    );
    let id = SessionId::new("parent").unwrap();
    let mut bundle = SessionBundleV1::new(&id, Transcript::default());
    bundle.metadata = serde_json::json!({"poemAgentArchive":value});
    let envelope = SessionBundleEnvelope::seal(bundle).unwrap();
    poem_session::import_bundle_atomically(target.path(), &envelope, &SessionMetadata::new(id))
        .unwrap();
    let reexport =
        poem_session::agent_archive::collect_agent_archive(target.path(), "parent").unwrap();
    assert_eq!(reexport["children"].as_array().unwrap().len(), 1);
}
#[test]
fn parent_todos_survive_backup() {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    write(
        source.path(),
        "parent/todos.json",
        r#"[{"id":"todo1","content":"keep me","status":"pending"}]"#,
    );
    write(source.path(), "parent/tasks/example.output", "task result");
    let value =
        poem_session::agent_archive::collect_agent_archive(source.path(), "parent").unwrap();
    poem_session::agent_archive::stage_agent_archive(target.path(), "parent", &value).unwrap();
    assert!(target.path().join("parent/tasks/example.output").exists());
    assert!(target.path().join("parent/todos.json").exists());
}
#[test]
fn owner_save_rejects_reassignment() {
    let root = tempfile::tempdir().unwrap();
    poem_cli::subagent_transcript::save_owner(root.path(), "subagent-shared", "parent-a").unwrap();
    assert!(
        poem_cli::subagent_transcript::save_owner(root.path(), "subagent-shared", "parent-b")
            .is_err()
    );
    let path = poem_config::cache_migration::workspace_state_directory(root.path())
        .join("sessions/subagent-shared/tasks/tasks.json");
    assert_eq!(
        poem_cli::subagent_transcript::read_owner_for_task_snapshot(&path)
            .unwrap()
            .as_deref(),
        Some("parent-a")
    );
}
#[test]
fn explicit_storage_root_restores_history_across_workspaces() {
    use poem_session::SessionStore;
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("a");
    let other = root.path().join("b");
    let sessions =
        poem_config::cache_migration::workspace_state_directory(&original).join("sessions");
    let store = poem_session::FileSessionStore::new(sessions.clone());
    let child = SessionId::new("subagent-reader").unwrap();
    store
        .save_transcript(
            &child,
            &Transcript::from_messages(&[poem_protocol::Message::text(
                poem_protocol::MessageRole::Assistant,
                "history from a",
            )])
            .unwrap(),
        )
        .unwrap();
    poem_cli::subagent_transcript::save_owner(&original, child.as_str(), "parent-a").unwrap();
    let mut wrong = CliContext::snapshot().with_workspace_root(other);
    wrong
        .config
        .insert("currentSessionId".into(), "parent-a".into());
    wrong
        .config
        .insert("sessionAgentTasksSessionId".into(), "parent-a".into());
    wrong.config.insert(
        "sessionAgentTasksRoot".into(),
        sessions
            .join("parent-a/tasks")
            .to_string_lossy()
            .into_owned(),
    );
    assert_eq!(
        poem_cli::runtime::session_agent_tasks_root(&wrong, &SessionId::new("parent-a").unwrap()),
        sessions.join("parent-a/tasks")
    );
    wrong.config.insert(
        "agentTranscriptSessionsRoot".into(),
        sessions.to_string_lossy().into_owned(),
    );
    assert!(
        !poem_cli::agent_runtime::load_subagent_transcript_snapshot(&wrong, "reader")
            .unwrap()
            .messages
            .is_empty()
    );
    let correct = wrong.with_workspace_root(original);
    assert!(
        !poem_cli::agent_runtime::load_subagent_transcript_snapshot(&correct, "reader")
            .unwrap()
            .messages
            .is_empty()
    );
}
#[test]
fn revoked_runtime_cannot_register_foreground_run() {
    use poem_tools::additional_tools::{AgentLaunchRequest, AgentRuntime};
    let (root, registry, id) = fixture();
    let handles = registry
        .handles_for_session(&id, root.path().join("tasks"))
        .unwrap();
    let mut context = CliContext::snapshot().with_workspace_root(root.path().to_path_buf());
    context
        .config
        .insert("currentSessionId".into(), id.as_str().into());
    let runtime = poem_cli::agent_runtime::shared_cli_agent_runtime(Arc::new(context), &handles);
    poem_session::root_registry::advance_generation(id.as_str()).unwrap();
    assert!(!handles.is_current());
    let request:AgentLaunchRequest=serde_json::from_value(serde_json::json!({
 "name":"stale-foreground","agent_type":"general-purpose","agent_definition":null,"description":"audit","prompt":"offline audit",
 "run_in_background":false,"model":null,"allowed_tools":null,"disallowed_tools":null,"team_name":null,"mode":null,"isolation":null,"cwd":null,
 "is_fork":false,"query_source":null,"use_exact_tools":false,"inherits_model":false,"fork_context_messages":[],"fork_prompt_messages":[],
 "fork_system_prompt_override":null,"fork_exact_tool_names":[],"fork_parent_is_non_interactive_session":null,"fork_parent_thinking_config":null
 })).unwrap();
    assert!(runtime.launch_agent(&request).is_err());
    assert_eq!(handles.supervisor.snapshot().unwrap().runs.len(), 0);
}

#[test]
fn dropping_prepared_import_preserves_live_data_and_epoch() {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let id = SessionId::new(format!("prepared-{}", uuid::Uuid::new_v4())).unwrap();
    write(
        target.path(),
        &format!("{}/tasks/live.output", id.as_str()),
        "live data",
    );
    let before = poem_session::root_registry::generation(id.as_str()).unwrap();
    let mut bundle = SessionBundleV1::new(&id, Transcript::default());
    bundle.metadata = serde_json::json!({"poemAgentArchive":archive(source.path(),id.as_str())});
    let envelope = SessionBundleEnvelope::seal(bundle).unwrap();
    let prepared = poem_session::bundle::prepare_bundle_import(
        target.path(),
        &envelope,
        &SessionMetadata::new(id.clone()),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(target.path().join(id.as_str()).join("tasks/live.output")).unwrap(),
        "live data"
    );
    drop(prepared);
    assert_eq!(
        poem_session::root_registry::generation(id.as_str()).unwrap(),
        before
    );
    assert!(!target.path().join("subagent-Reader").exists());
    assert!(
        !std::fs::read_dir(target.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().contains(".import-"))
    );
}
#[test]
fn invalid_prepared_archive_does_not_touch_live_state() {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let id = SessionId::new(format!("invalid-{}", uuid::Uuid::new_v4())).unwrap();
    let mut value = archive(source.path(), id.as_str());
    value["children"][0]["files"][0]["sha256"] = "invalid".into();
    write(
        target.path(),
        &format!("{}/tasks/live.output", id.as_str()),
        "live data",
    );
    let before = poem_session::root_registry::generation(id.as_str()).unwrap();
    let mut bundle = SessionBundleV1::new(&id, Transcript::default());
    bundle.metadata = serde_json::json!({"poemAgentArchive":value});
    let envelope = SessionBundleEnvelope::seal(bundle).unwrap();
    assert!(
        poem_session::bundle::prepare_bundle_import(
            target.path(),
            &envelope,
            &SessionMetadata::new(id.clone())
        )
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(target.path().join(id.as_str()).join("tasks/live.output")).unwrap(),
        "live data"
    );
    assert_eq!(
        poem_session::root_registry::generation(id.as_str()).unwrap(),
        before
    );
}
#[test]
fn explicit_resume_only_reconciles_the_selected_agent() {
    let (root, registry, id) = fixture();
    let handles = registry
        .handles_for_session(&id, root.path().join("tasks"))
        .unwrap();
    for name in ["selected", "unrelated"] {
        handles
            .task_manager
            .lock()
            .unwrap()
            .create_local_agent_for_lifecycle(
                poem_task::TaskId::new(name).unwrap(),
                "test",
                "test",
                true,
                true,
            )
            .unwrap();
    }
    let context = Arc::new(CliContext::snapshot().with_workspace_root(root.path().to_path_buf()));
    assert!(
        poem_cli::agent_runtime::resume_agent_in_session(
            context,
            &handles,
            &poem_agent::AgentId::new("selected").unwrap()
        )
        .is_err()
    );
    assert_eq!(
        handles
            .task_manager
            .lock()
            .unwrap()
            .get(&poem_task::TaskId::new("unrelated").unwrap())
            .unwrap()
            .status,
        poem_task::TaskStatus::Running
    );
    assert!(!handles.recovery_started.load(Ordering::Acquire));
}

#[test]
fn child_identity_cannot_alias_parent_identity() {
    let source = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let value = archive(source.path(), "subagent-reader");
    assert!(
        poem_session::agent_archive::stage_agent_archive(stage.path(), "subagent-reader", &value)
            .is_err()
    );
}
#[test]
#[cfg(windows)]
fn failed_child_commit_rolls_back_parent_and_preserves_children() {
    use std::os::windows::fs::OpenOptionsExt;
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let value = archive(source.path(), "parent");
    write(target.path(), "parent/live.txt", "original parent");
    write(
        target.path(),
        "subagent-Reader/agent-owner.json",
        r#"{"parentSessionId":"parent"}"#,
    );
    write(
        target.path(),
        "subagent-Reader/transcript.poemai.txt",
        "original child",
    );
    let id = SessionId::new("parent").unwrap();
    let mut bundle = SessionBundleV1::new(&id, Transcript::default());
    bundle.metadata = serde_json::json!({"poemAgentArchive":value});
    let envelope = SessionBundleEnvelope::seal(bundle).unwrap();
    let prepared = poem_session::bundle::prepare_bundle_import(
        target.path(),
        &envelope,
        &SessionMetadata::new(id),
    )
    .unwrap();
    let lease = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(target.path().join("subagent-Reader/transcript.poemai.txt"))
        .unwrap();
    assert!(prepared.commit().is_err());
    drop(lease);
    assert_eq!(
        std::fs::read_to_string(target.path().join("parent/live.txt")).unwrap(),
        "original parent"
    );
    assert_eq!(
        std::fs::read_to_string(target.path().join("subagent-Reader/transcript.poemai.txt"))
            .unwrap(),
        "original child"
    );
}
