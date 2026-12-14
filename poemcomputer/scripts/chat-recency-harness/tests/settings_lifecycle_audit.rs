//! Regression tests for settings changes, chat ownership and history recovery.
use chat_recency_regression::session::SessionHandler;
use poem_protocol::{Message, MessageRole, SessionId};
use poem_session::{FileSessionStore, SessionStore, Transcript};

#[test]
fn settings_patch_preserves_selection_and_history() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let handler = SessionHandler::new(temp.path().join("gui"));
    handler.set_poemai_working_directory(&second);
    let session = handler.create_session(Some("fixture".into()), Some(second.to_string_lossy().into())).unwrap();
    assert!(handler.get_current_session().is_some());
    let mut config = serde_json::json!({"memoryMode":"memos"});
    poem_config::settings_patch::apply(&mut config, &serde_json::json!({"memory_mode":"native"})).unwrap();
    assert_eq!(handler.get_current_session().unwrap().id, session.id);
    assert!(handler.load_session(&session.id).is_some());
    assert!(second.join(".poemai/sessions").join(&session.id).join("transcript.poemai.txt").is_file());
}

#[test]
fn cross_workspace_switch_preserves_target_selection() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let handler = SessionHandler::new(temp.path().join("gui"));
    handler.set_poemai_working_directory(&first);
    let session = handler.create_session(Some("fixture".into()), Some(first.to_string_lossy().into())).unwrap();
    handler.set_poemai_working_directory(&second);
    // Exact ordering in the Tauri switch_session command.
    handler.switch_session_checked(&session.id).unwrap();
    assert_eq!(handler.get_current_session().unwrap().id, session.id);
    handler.set_poemai_working_directory(&first);
    assert_eq!(handler.get_current_session().unwrap().id, session.id);
}

#[test]
fn legacy_gui_json_is_readable_without_rewriting() {
    let temp = tempfile::tempdir().unwrap();
    let legacy = temp.path().join("sessions");
    std::fs::create_dir_all(&legacy).unwrap();
    let json = serde_json::json!({
        "id":"legacy-flat-fixture", "title":"fixture", "created_at":"2025-10-09T08:53:20Z", "updated_at":"2025-10-09T08:53:20Z",
        "agent":null, "status":"active", "messages":[{
            "id":"message-1", "role":"user", "content":"fixture", "timestamp":1760000000000i64, "status":"complete", "tool_use":null
        }],
    });
    let parsed: chat_recency_regression::session::SessionData = serde_json::from_value(json.clone()).unwrap();
    std::fs::write(legacy.join("legacy-flat-fixture.json"), json.to_string()).unwrap();
    let handler = SessionHandler::new(legacy);
    assert!(handler.list_sessions_across_workspaces().iter().any(|session| session.id == parsed.id));
    assert_eq!(handler.load_session(&parsed.id).unwrap(), parsed);
}

#[test]
fn corrupt_active_copy_does_not_hide_valid_duplicate() {
    let temp = tempfile::tempdir().unwrap();
    let good = temp.path().join("good");
    let bad = temp.path().join("bad");
    std::fs::create_dir_all(&good).unwrap();
    std::fs::create_dir_all(&bad).unwrap();
    let handler = SessionHandler::new(temp.path().join("gui"));
    handler.set_poemai_working_directory(&good);
    let id = SessionId::new("duplicate-fixture").unwrap();
    let good_store = FileSessionStore::new(good.join(".poemai/sessions"));
    good_store.save_transcript(&id, &Transcript::from_messages(&[Message::text(MessageRole::User, "recoverable history")]).unwrap()).unwrap();
    handler.set_poemai_working_directory(&bad);
    let bad_store = FileSessionStore::new(bad.join(".poemai/sessions"));
    let bad_path = bad_store.transcript_path(&id);
    std::fs::create_dir_all(bad_path.parent().unwrap()).unwrap();
    std::fs::write(&bad_path, "invalid transcript").unwrap();
    assert!(handler.list_sessions_across_workspaces().iter().any(|session| session.id == id.as_str() && session.messages.len() == 1));
    assert!(!good_store.load_transcript(&id).unwrap().restored_messages().unwrap().is_empty());
}
