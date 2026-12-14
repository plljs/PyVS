//! This test links poem-session as a normal dependency (without cfg(test)).
use poem_protocol::{Message, MessageRole, SessionId};
use poem_session::{FileSessionStore, SessionStore, Transcript, root_registry};
use sha2::{Digest, Sha256};

#[test]
fn dependency_test_save_uses_isolated_discovery_instead_of_user_registry() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("sessions");
    let key = format!(
        "{:x}.json",
        Sha256::digest(root.to_string_lossy().as_bytes())
    );
    let user_record = poem_config::cache_migration::global_cache_directory()
        .join("session-roots")
        .join(key);
    assert!(!user_record.exists());
    let store = FileSessionStore::new(root.clone());
    store
        .save_transcript(
            &SessionId::new("isolated-dependency-test").unwrap(),
            &Transcript::from_messages(&[Message::text(MessageRole::User, "test only")]).unwrap(),
        )
        .unwrap();
    assert!(root_registry::roots().contains(&root));
    assert!(
        !user_record.exists(),
        "test save contaminated the user's registry"
    );
}
