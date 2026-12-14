use poem_app_server::*;
use serde_json::json;

fn identity(cube: &str) -> MemoryIdentity {
    serde_json::from_value(json!({"workspaceId":"w","cubeId":cube,"userId":"u","sessionId":"s"}))
        .unwrap()
}

#[tokio::test]
async fn batched_lookup_preserves_order_and_excludes_deleted_and_other_cubes() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let mut saved = Vec::new();
    for (cube, key) in [
        ("a", "first"),
        ("a", "second"),
        ("a", "deleted"),
        ("b", "foreign"),
    ] {
        saved.push(
            api.add(AddMemoryRequest {
                identity: identity(cube),
                key: key.into(),
                value: key.into(),
                scope: Default::default(),
                metadata: None,
            })
            .await
            .unwrap()
            .memory,
        );
    }
    api.delete(DeleteMemoryRequest {
        identity: identity("a"),
        thread_id: "s".into(),
        key: "deleted".into(),
        reason: "test deletion".into(),
    })
    .await
    .unwrap();
    let mut ids = vec![saved[1].id.clone()];
    ids.extend((0..950).map(|i| format!("missing-{i}")));
    ids.extend(saved.iter().map(|e| e.id.clone()));
    let output = api
        .get_cube_memories_by_ids(&identity("a"), &ids)
        .await
        .unwrap();
    assert_eq!(
        output.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
        vec!["second", "first"]
    );
    assert!(
        api.get_cube_memories_by_ids(&identity("a"), &[])
            .await
            .unwrap()
            .is_empty()
    );
    let mut other = identity("a");
    other.user_id = Some("other".into());
    assert!(
        api.get_cube_memories_by_ids(&other, &ids)
            .await
            .unwrap()
            .is_empty()
    );
}
