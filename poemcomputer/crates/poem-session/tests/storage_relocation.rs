use poem_protocol::SessionId;
use poem_session::FileSessionStore;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
#[test]
fn retained_session_store_follows_repeat_migration_without_legacy_link() {
    let root = std::env::temp_dir().join(format!(
        "poem-session-relocation-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    let config = root.join("config");
    unsafe {
        std::env::set_var("POEM_CONFIG_DIR", &config);
    }
    let store = FileSessionStore::new(workspace.join(".poemai/sessions"));
    let id = SessionId::new("retained-store").unwrap();
    let first = root.join("first");
    fs::create_dir_all(&first).unwrap();
    fs::write(first.join("existing-cache.txt"), "keep cached data").unwrap();
    poem_config::cache_migration::migrate_directory(&workspace, "workspace-state", &first).unwrap();
    assert_eq!(
        store.event_log_path(&id),
        first
            .canonicalize()
            .unwrap()
            .join("sessions/retained-store/events.v1.jsonl")
    );
    fs::create_dir_all(store.metadata_path(&id).parent().unwrap()).unwrap();
    fs::write(store.metadata_path(&id), "{}").unwrap();
    let physical_store = FileSessionStore::new(first.canonicalize().unwrap().join("sessions"));
    let mut queued = poem_session::JsonlWriteQueue::new();
    let queued_path = first.join("sessions/retained-store/queued.jsonl");
    queued
        .enqueue_line(&queued_path, "before relocation")
        .unwrap();
    let log =
        poem_session::SessionEventLog::new(first.join("sessions/retained-store/canonical.jsonl"));
    log.append("before", serde_json::json!({"value":1}))
        .unwrap();
    let second = root.join("second");
    let writing = poem_config::cache_migration::storage_io_guard().unwrap();
    assert!(
        poem_config::cache_migration::migrate_directory(&workspace, "workspace-state", &second)
            .is_err()
    );
    assert!(!second.exists());
    drop(writing);
    poem_config::cache_migration::migrate_directory(&workspace, "workspace-state", &second)
        .unwrap();
    #[cfg(windows)]
    fs::remove_dir(workspace.join(".poemai")).unwrap();
    #[cfg(unix)]
    fs::remove_file(workspace.join(".poemai")).unwrap();
    let expected: PathBuf = second
        .canonicalize()
        .unwrap()
        .join("sessions/retained-store/metadata.json");
    assert_eq!(store.metadata_path(&id), expected);
    assert_eq!(fs::read(store.metadata_path(&id)).unwrap(), b"{}");
    fs::write(store.event_log_path(&id), "new event").unwrap();
    assert_eq!(
        fs::read(second.join("sessions/retained-store/events.v1.jsonl")).unwrap(),
        b"new event"
    );
    assert!(
        !first
            .join("sessions/retained-store/events.v1.jsonl")
            .exists()
    );
    assert_eq!(physical_store.metadata_path(&id), store.metadata_path(&id));
    assert_eq!(
        fs::read(second.join("existing-cache.txt")).unwrap(),
        b"keep cached data"
    );
    queued.flush().unwrap();
    assert_eq!(queued.pending_len(), 0);
    assert_eq!(
        fs::read(second.join("sessions/retained-store/queued.jsonl")).unwrap(),
        b"before relocation\n"
    );
    assert!(!queued_path.exists());
    let event = log.append("after", serde_json::json!({"value":2})).unwrap();
    assert_eq!(event.sequence, 2);
    // Registry publication fails after copying: the original data and config must survive.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let registry = config.join("storage-location.json");
        let before = fs::read(&registry).unwrap();
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&registry)
            .unwrap();
        let refused = root.join("registry-locked-target");
        assert!(
            poem_config::cache_migration::migrate_directory(
                &workspace,
                "workspace-state",
                &refused
            )
            .is_err()
        );
        drop(locked);
        assert_eq!(fs::read(&registry).unwrap(), before);
        assert_eq!(fs::read(store.metadata_path(&id)).unwrap(), b"{}");
        assert!(!config.join("storage-migration.pending.json").exists());
    }
    // Missing target must never be silently recreated as an empty history.
    let offline = root.join("offline-second");
    fs::rename(&second, &offline).unwrap();
    let unavailable = poem_config::cache_migration::storage_status(&workspace);
    assert!(unavailable.as_ref().map_or(true, |status| {
        status
            .entries
            .iter()
            .any(|entry| entry.category == "workspace-state" && entry.error.is_some())
    }));
    assert!(!second.exists());
    queued
        .enqueue_line(&queued_path, "retry after recovery")
        .unwrap();
    assert!(queued.flush().is_err());
    assert_eq!(queued.pending_len(), 1);
    fs::rename(&offline, &second).unwrap();
    queued.flush().unwrap();
    assert_eq!(queued.pending_len(), 0);
    // Corrupt settings block migration before touching source data.
    let registry = config.join("storage-location.json");
    let before = fs::read(&registry).unwrap();
    fs::write(&registry, "{broken").unwrap();
    let refused = root.join("corrupt-config-target");
    assert!(
        poem_config::cache_migration::migrate_directory(&workspace, "workspace-state", &refused)
            .is_err()
    );
    assert!(!refused.exists());
    fs::write(&registry, &before).unwrap();
    // Simulate an interruption after moving the old entry aside, before publishing its replacement.
    let alias = workspace.join(".poemai");
    poem_config::cache_migration::storage_status(&workspace).unwrap();
    let recovery_backup = workspace.join("state-interrupted-backup");
    fs::rename(&alias, &recovery_backup).unwrap();
    let pending = serde_json::json!({"previousRegistry":serde_json::from_slice::<serde_json::Value>(&before).unwrap(),"report":{"entries":[{"source":alias,"destination":root.join("uncommitted"),"backup":recovery_backup,"files":1}]}});
    fs::write(
        config.join("storage-migration.pending.json"),
        serde_json::to_vec(&pending).unwrap(),
    )
    .unwrap();
    poem_config::cache_migration::recover_pending_migration().unwrap();
    assert!(
        alias
            .join("sessions/retained-store/metadata.json")
            .is_file()
    );
    assert!(!config.join("storage-migration.pending.json").exists());
    println!("verified fixture retained at {}", root.display());
}
