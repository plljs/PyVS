use poem_cli::{CliContext, agent_runtime::load_subagent_transcript_snapshot};
use poem_protocol::SessionId;
use poem_session::{FileSessionStore, SessionStore, Transcript};

#[test]
fn legacy_transcript_respects_parent_owner() {
    let root = std::env::temp_dir().join(format!("poem-audit-legacy-{}", uuid::Uuid::new_v4()));
    let store = FileSessionStore::new(
        poem_config::cache_migration::workspace_state_directory(&root).join("sessions"),
    );
    let legacy = SessionId::new("subagent-reader").unwrap();
    store
        .save_transcript(&legacy, &Transcript::default())
        .unwrap();
    poem_cli::subagent_transcript::save_owner(&root, legacy.as_str(), "parent-a").unwrap();
    let mut context = CliContext::snapshot().with_workspace_root(root.clone());
    context
        .config
        .insert("currentSessionId".into(), "parent-b".into());
    assert!(load_subagent_transcript_snapshot(&context, "reader").is_err());
    context
        .config
        .insert("currentSessionId".into(), "parent-a".into());
    assert_eq!(
        load_subagent_transcript_snapshot(&context, "reader")
            .unwrap()
            .session_id,
        "subagent-reader"
    );
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn owned_legacy_event_only_history_remains_readable() {
    let root = std::env::temp_dir().join(format!("poem-audit-events-{}", uuid::Uuid::new_v4()));
    {
        let mut journal = poem_cli::subagent_transcript::AgentEventJournal::open(
            &root,
            "subagent-reader",
            "saved history",
        )
        .unwrap();
        journal
            .append(serde_json::json!({"type":"round_finished"}))
            .unwrap();
    }
    poem_cli::subagent_transcript::save_owner(&root, "subagent-reader", "parent-a").unwrap();
    assert!(
        !poem_cli::subagent_transcript::load_events(&root, "subagent-reader")
            .unwrap()
            .is_empty()
    );
    let mut context = CliContext::snapshot().with_workspace_root(root.clone());
    context
        .config
        .insert("currentSessionId".into(), "parent-a".into());
    assert_eq!(
        load_subagent_transcript_snapshot(&context, "reader")
            .unwrap()
            .events
            .len(),
        2
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unowned_legacy_history_is_rejected_when_other_parent_transcripts_exist() {
    let root = std::env::temp_dir().join(format!("poem-legacy-ambiguous-{}", uuid::Uuid::new_v4()));
    let store = FileSessionStore::new(
        poem_config::cache_migration::workspace_state_directory(&root).join("sessions"),
    );
    for id in ["subagent-reader", "parent-a", "parent-b"] {
        store
            .save_transcript(&SessionId::new(id).unwrap(), &Transcript::default())
            .unwrap();
    }
    let mut context = CliContext::snapshot().with_workspace_root(root.clone());
    context
        .config
        .insert("currentSessionId".into(), "parent-a".into());
    let _locale = poem_i18n::scoped_language(poem_i18n::Locale::En);
    let error = load_subagent_transcript_snapshot(&context, "reader").unwrap_err();
    assert!(
        error
            .to_string()
            .contains(&poem_i18n::t("cli.agentRuntime.legacyHistoryNoOwner")),
        "{error}"
    );
    poem_cli::agent_runtime::claim_legacy_subagent_history(&context, "reader").unwrap();
    poem_cli::agent_runtime::claim_legacy_subagent_history(&context, "reader").unwrap();
    assert!(load_subagent_transcript_snapshot(&context, "reader").is_ok());
    context
        .config
        .insert("currentSessionId".into(), "parent-b".into());
    assert!(poem_cli::agent_runtime::claim_legacy_subagent_history(&context, "reader").is_err());
    assert!(load_subagent_transcript_snapshot(&context, "reader").is_err());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn closing_one_parent_cancels_only_its_workers_and_rejects_new_handles() {
    let root = std::env::temp_dir().join(format!("poem-close-parent-{}", uuid::Uuid::new_v4()));
    let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
    let id = poem_agent::AgentId::new("reader").unwrap();
    for parent in ["close-a", "close-b"] {
        let handles = registry
            .handles_for_session(
                &SessionId::new(parent).unwrap(),
                root.join(parent).join("tasks"),
            )
            .unwrap();
        handles
            .control_plane
            .launch(
                format!("launch-{parent}"),
                None,
                poem_agent::AgentSpec {
                    id: id.clone(),
                    role: "general-purpose".into(),
                    prompt: "read".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
    }
    registry.close_parent("close-a").unwrap();
    let a = registry
        .existing_handles_for_session(&SessionId::new("close-a").unwrap())
        .unwrap();
    assert!(a.supervisor.snapshot().unwrap().runs[0].is_terminal());
    assert!(
        !registry
            .existing_handles_for_session(&SessionId::new("close-b").unwrap())
            .unwrap()
            .supervisor
            .snapshot()
            .unwrap()
            .runs[0]
            .is_terminal()
    );
    assert!(
        registry
            .handles_for_session(
                &SessionId::new("close-a").unwrap(),
                root.join("close-a/tasks")
            )
            .is_err()
    );
    registry.finish_parent_close("close-a", true);
    assert!(
        registry
            .existing_handles_for_session(&SessionId::new("close-a").unwrap())
            .is_none()
    );
    assert!(
        registry
            .existing_handles_for_session(&SessionId::new("close-b").unwrap())
            .is_some()
    );
    drop(a);
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn deleted_parent_rejects_event_and_transcript_writes() {
    let root = std::env::temp_dir().join(format!("poem-deleted-parent-{}", uuid::Uuid::new_v4()));
    let parent = format!("deleted-parent-{}", uuid::Uuid::new_v4());
    poem_cli::subagent_transcript::save_owner(&root, "subagent-reader", &parent).unwrap();
    let mut journal =
        poem_cli::subagent_transcript::AgentEventJournal::open(&root, "subagent-reader", "work")
            .unwrap();
    poem_session::root_registry::mark_deleted(&parent).unwrap();
    assert!(
        journal
            .append(serde_json::json!({"type":"text_delta","text":"late"}))
            .is_err()
    );
    assert!(
        poem_cli::subagent_transcript::AgentEventJournal::open_with_parent(
            &root,
            "new-child-after-delete",
            "late",
            &[],
            Some(&parent)
        )
        .is_err()
    );
    assert!(
        !poem_config::cache_migration::workspace_state_directory(&root)
            .join("sessions/new-child-after-delete")
            .exists()
    );
    assert!(poem_cli::subagent_transcript::save_owner(&root, "subagent-reader", &parent).is_err());
    let mut context = CliContext::snapshot().with_workspace_root(root.clone());
    context
        .config
        .insert("currentSessionId".into(), parent.clone());
    assert!(load_subagent_transcript_snapshot(&context, "reader").is_err());
    drop(journal);
    poem_session::root_registry::restore_deleted(&parent).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
