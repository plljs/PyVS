use poem_db::sqlite_async::SqliteMemoryStore;
use poem_db::{MemoryAccessContext, MemoryEntry, MemoryScope, MemoryStore};
use poem_protocol::SessionId;

#[tokio::test]
async fn reembed_all_updates_rows_and_rejects_bad_shape_without_partial_update() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteMemoryStore::new(dir.path().join("reembed.sqlite"))
        .await
        .unwrap();
    let session = SessionId::new("reembed").unwrap();
    store.ensure_session(&session, dir.path()).await.unwrap();
    for key in ["one", "two"] {
        store
            .save_memory(MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            ))
            .await
            .unwrap();
    }
    let access = poem_db::MemoryAccessContext::system();
    assert_eq!(
        store
            .reembed_all(&access, "test-model", "v2", 2, |texts| Ok(texts
                .iter()
                .map(|_| vec![1.0, 0.0])
                .collect()))
            .await
            .unwrap(),
        2
    );
    let row: (String, String, i64) = sqlx::query_as("SELECT embedding_model, embedding_version, embedding_normalized FROM memories ORDER BY id LIMIT 1").fetch_one(store.pool()).await.unwrap();
    assert_eq!(row, ("test-model".into(), "v2".into(), 0));
    assert!(
        store
            .reembed_all(&access, "test-model", "v3", 2, |_| Ok(vec![vec![1.0]]))
            .await
            .is_err()
    );
    let version: String =
        sqlx::query_scalar("SELECT embedding_version FROM memories ORDER BY id LIMIT 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(version, "v2");
}

#[tokio::test]
async fn expand_memory_ids_is_bounded_and_relation_filtered() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteMemoryStore::new(dir.path().join("graph.sqlite"))
        .await
        .unwrap();
    let session = SessionId::new("graph").unwrap();
    store.ensure_session(&session, dir.path()).await.unwrap();
    let access =
        MemoryAccessContext::for_session("workspace-a", &session, Some("root".into()), None);
    let mut entries = Vec::new();
    for key in ["a", "b", "c", "d"] {
        entries.push(
            MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace-a", Some("root".into()), None),
        );
    }
    for entry in &entries {
        store.save_memory(entry.clone()).await.unwrap();
    }
    for pair in entries.windows(2) {
        store
            .add_memory_edge(&access, &pair[0].id, &pair[1].id, "RELATED")
            .await
            .unwrap();
    }
    store
        .add_memory_edge(&access, &entries[0].id, &entries[3].id, "FOLLOWING")
        .await
        .unwrap();
    assert_eq!(
        store
            .expand_memory_ids(&access, &[entries[0].id.clone()], 3)
            .await
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        store
            .expand_memory_ids_with_options(&access, &[entries[0].id.clone()], 3, 2, &["RELATED"])
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn graph_expansion_cannot_traverse_foreign_owner_or_cube() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteMemoryStore::new(dir.path().join("acl.sqlite"))
        .await
        .unwrap();
    let session = SessionId::new("acl-graph").unwrap();
    store.ensure_session(&session, dir.path()).await.unwrap();
    let access = MemoryAccessContext::for_session("w", &session, Some("alice".into()), None);
    let mut rows = Vec::new();
    for (key, user, cube) in [
        ("seed", "alice", "a"),
        ("foreign", "bob", "a"),
        ("behind_foreign", "alice", "a"),
        ("other_cube", "alice", "b"),
        ("behind_cube", "alice", "a"),
    ] {
        let mut entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Project,
            key.into(),
            key.into(),
        )
        .with_ownership("w", Some(user.into()), None);
        entry.metadata["mem_cube_id"] = serde_json::json!(cube);
        store.save_memory(entry.clone()).await.unwrap();
        rows.push(entry);
    }
    for (a, b) in [(0, 1), (1, 2), (0, 3), (3, 4)] {
        store
            .add_memory_edge(
                &MemoryAccessContext::system(),
                &rows[a].id,
                &rows[b].id,
                "RELATED",
            )
            .await
            .unwrap();
    }
    assert_eq!(
        store
            .expand_memory_ids_in_cube(&access, &[rows[0].id.clone()], 3, 256, "a")
            .await
            .unwrap(),
        vec![rows[0].id.clone()]
    );
    let requested = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    assert_eq!(
        store
            .expand_memory_ids_in_cube_with_visible_ids(
                &access,
                &[rows[0].id.clone()],
                3,
                256,
                "a",
                &requested
            )
            .await
            .unwrap(),
        vec![rows[0].id.clone()]
    );
    let unscoped = store
        .expand_memory_ids(&access, &[rows[0].id.clone()], 3)
        .await
        .unwrap();
    assert!(!unscoped.contains(&rows[1].id));
    assert!(!unscoped.contains(&rows[2].id));
    assert!(
        store
            .expand_memory_ids_with_options(
                &access,
                &[rows[0].id.clone()],
                1,
                256,
                &["RELATED' OR 1=1--"]
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reembedding_batches_and_skips_concurrently_changed_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteMemoryStore::new(dir.path().join("batch.sqlite"))
        .await
        .unwrap();
    let session = SessionId::new("batch").unwrap();
    store.ensure_session(&session, dir.path()).await.unwrap();
    let mut rows = Vec::new();
    for i in 0..65 {
        let entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Project,
            format!("key-{i}"),
            format!("text-{i}"),
        );
        store.save_memory(entry.clone()).await.unwrap();
        rows.push(entry);
    }
    let calls = std::cell::Cell::new(0);
    let access = poem_db::MemoryAccessContext::system();
    assert_eq!(
        store
            .reembed_all(&access, "model", "v1", 2, |texts| {
                assert!(texts.len() <= 32);
                calls.set(calls.get() + 1);
                Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
            })
            .await
            .unwrap(),
        65
    );
    assert_eq!(calls.get(), 3);
    assert!(
        !store
            .update_memory_embedding(
                &MemoryAccessContext::system(),
                &rows[0].id,
                "stale text",
                "bad",
                "bad",
                &[0.0, 1.0]
            )
            .await
            .unwrap()
    );
    let model: String = sqlx::query_scalar("SELECT embedding_model FROM memories WHERE id=?")
        .bind(&rows[0].id)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(model, "model");
}

#[tokio::test]
async fn reembed_all_embeds_only_records_visible_to_access() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteMemoryStore::new(dir.path().join("scoped-reembed.sqlite"))
        .await
        .unwrap();
    let session = SessionId::new("scoped-reembed").unwrap();
    store.ensure_session(&session, dir.path()).await.unwrap();
    let alice = MemoryEntry::new(
        session.clone(),
        MemoryScope::Project,
        "alice".into(),
        "alice text".into(),
    )
    .with_ownership("workspace", Some("alice".into()), None);
    let bob = MemoryEntry::new(
        session.clone(),
        MemoryScope::Project,
        "bob".into(),
        "bob text".into(),
    )
    .with_ownership("workspace", Some("bob".into()), None);
    store.save_memory(alice).await.unwrap();
    store.save_memory(bob).await.unwrap();
    let access =
        MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
    let embedded = std::cell::RefCell::new(Vec::new());
    assert_eq!(
        store
            .reembed_all(&access, "model", "v1", 2, |texts| {
                embedded.borrow_mut().extend(texts.iter().cloned());
                Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
            })
            .await
            .unwrap(),
        1
    );
    assert_eq!(*embedded.borrow(), vec!["alice text"]);
}

#[tokio::test]
async fn metrics_do_not_require_or_create_a_persisted_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteMemoryStore::new(dir.path().join("metrics.sqlite"))
        .await
        .unwrap();
    store
        .record_metric(Some("not-persisted"), "memos.search.budget_exceeded", 1.0)
        .await
        .unwrap();
    let metric: (Option<String>, f64) = sqlx::query_as("SELECT thread_id, value FROM metrics")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(metric, (None, 1.0));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM threads")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}
