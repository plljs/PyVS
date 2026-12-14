use poem_app_server::*;
use poem_db::{MemoryExportBundle, MemoryImportPolicy, MemoryScope};
use serde_json::json;

fn identity(cube: &str) -> MemoryIdentity {
    MemoryIdentity {
        workspace_id: "workspace".into(),
        cube_id: cube.into(),
        user_id: Some("user".into()),
        agent_id: None,
        session_id: Some("session".into()),
    }
}

#[tokio::test]
async fn cube_boundaries_apply_to_reads_writes_and_imports() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    for cube in ["a", "b"] {
        api.create_cube(CreateCubeRequest {
            identity: identity(cube),
            name: None,
            path: None,
        })
        .await
        .unwrap();
    }
    let original = api
        .add(AddMemoryRequest {
            identity: identity("a"),
            key: "key".into(),
            value: "orchid".into(),
            scope: MemoryScope::Project,
            metadata: None,
        })
        .await
        .unwrap()
        .memory;
    assert!(
        api.export(ExportMemoryRequest {
            identity: identity("b")
        })
        .await
        .unwrap()
        .entries
        .is_empty()
    );
    let agent = MemOsAgentAdapter::new(api.sqlite_store());
    let response = agent
        .agent(AgentRequest {
            identity: Some(identity("b")),
            query: "orchid".into(),
            thread_id: None,
            limit: 5,
            config: None,
            history: Vec::new(),
        })
        .await
        .unwrap();
    assert!(response.context.is_empty());
    assert!(
        api.update(UpdateMemoryRequest {
            identity: identity("b"),
            memory: original.clone()
        })
        .await
        .is_err()
    );
    assert!(
        api.feedback(FeedbackRequest {
            identity: identity("b"),
            memory_id: original.id.clone(),
            rating: 5,
            comment: None
        })
        .await
        .is_err()
    );
    assert!(
        !api.delete(DeleteMemoryRequest {
            identity: identity("b"),
            thread_id: "session".into(),
            key: "key".into(),
            reason: "wrong cube".into()
        })
        .await
        .unwrap()
    );
    let bundle = MemoryExportBundle {
        schema_version: 1,
        source_workspace_id: "workspace".into(),
        exported_at: 0,
        entries: vec![original.clone()],
    };
    assert!(
        api.import(ImportMemoryRequest {
            identity: identity("b"),
            bundle,
            policy: MemoryImportPolicy::SameWorkspaceOnly
        })
        .await
        .is_err()
    );
    let second = api
        .add(AddMemoryRequest {
            identity: identity("b"),
            key: "key".into(),
            value: "rose".into(),
            scope: MemoryScope::Project,
            metadata: None,
        })
        .await
        .unwrap()
        .memory;
    assert_ne!(original.id, second.id);
    let entries = api
        .search(SearchMemoryRequest {
            identity: identity("a"),
            query: "".into(),
            limit: 5,
        })
        .await
        .unwrap()
        .memories;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value, "orchid");
    assert!(
        api.search(SearchMemoryRequest {
            identity: identity("a"),
            query: "".into(),
            limit: 0
        })
        .await
        .unwrap()
        .memories
        .is_empty()
    );
}

#[tokio::test]
async fn chat_turns_do_not_overwrite_previous_turns_or_other_cubes() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let agent = MemOsAgentAdapter::new(api.sqlite_store());
    for (cube, text) in [("a", "first"), ("a", "second"), ("b", "third")] {
        agent
            .chat(ChatRequest {
                identity: Some(identity(cube)),
                messages: vec![json!({"role":"user","content":text})],
                backend: "memos".into(),
                generation: Default::default(),
            })
            .await
            .unwrap();
    }
    let entries = api
        .search(SearchMemoryRequest {
            identity: identity("a"),
            query: "".into(),
            limit: 10,
        })
        .await
        .unwrap()
        .memories;
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|e| e.value == "first"));
    assert!(entries.iter().any(|e| e.value == "second"));
}

#[tokio::test]
async fn conflicting_import_rolls_back_the_whole_batch() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let mut a = api
        .add(AddMemoryRequest {
            identity: identity("a"),
            key: "a".into(),
            value: "original a".into(),
            scope: Default::default(),
            metadata: None,
        })
        .await
        .unwrap()
        .memory;
    let mut b = api
        .add(AddMemoryRequest {
            identity: identity("b"),
            key: "b".into(),
            value: "original b".into(),
            scope: Default::default(),
            metadata: None,
        })
        .await
        .unwrap()
        .memory;
    a.id = "fresh-import-id".into();
    a.key = "must roll back".into();
    b.metadata["mem_cube_id"] = "a".into();
    let bundle = MemoryExportBundle {
        schema_version: 1,
        source_workspace_id: "workspace".into(),
        exported_at: 0,
        entries: vec![a, b],
    };
    assert!(
        api.import(ImportMemoryRequest {
            identity: identity("a"),
            bundle,
            policy: MemoryImportPolicy::SameWorkspaceOnly
        })
        .await
        .is_err()
    );
    assert_eq!(
        api.list_cube_memories(&identity("a")).await.unwrap().len(),
        1
    );
    assert_eq!(
        api.list_cube_memories(&identity("b")).await.unwrap()[0].value,
        "original b"
    );
}

#[tokio::test]
async fn generic_native_writes_cannot_overwrite_another_cubes_logical_key() {
    use poem_db::MemoryStore;
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    let a = api
        .add(AddMemoryRequest {
            identity: identity("a"),
            key: "same".into(),
            value: "original a".into(),
            scope: Default::default(),
            metadata: None,
        })
        .await
        .unwrap()
        .memory;
    let mut b = a.clone();
    b.id = "separate-b-id".into();
    b.metadata["mem_cube_id"] = "b".into();
    b.value = "native b".into();
    api.sqlite_store().save_memory(b).await.unwrap();
    assert_eq!(
        api.list_cube_memories(&identity("a")).await.unwrap()[0].value,
        "original a"
    );
    assert_eq!(
        api.list_cube_memories(&identity("b")).await.unwrap()[0].value,
        "native b"
    );
    let mut stolen = a;
    stolen.metadata["mem_cube_id"] = "b".into();
    assert!(api.sqlite_store().save_memory(stolen).await.is_err());
}
