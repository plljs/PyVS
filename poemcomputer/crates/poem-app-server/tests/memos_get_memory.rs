use poem_app_server::*;
use serde_json::json;

#[tokio::test]
async fn get_memory_filters_paginates_each_type_and_preserves_totals() {
    let dir = tempfile::tempdir().unwrap();
    let api = MemoryApi::open(dir.path().join("memory.sqlite"))
        .await
        .unwrap();
    for (cube, key, kind, category) in [
        ("a", "1", "LongTermMemory", "yes"),
        ("a", "2", "WorkingMemory", "yes"),
        ("a", "3", "PreferenceMemory", "yes"),
        ("a", "4", "SkillMemory", "yes"),
        ("a", "5", "ToolSchemaMemory", "yes"),
        ("b", "6", "LongTermMemory", "yes"),
        ("a", "7", "LongTermMemory", "no"),
    ] {
        api.add(AddMemoryRequest {
            identity: serde_json::from_value(
                json!({"workspaceId":"w","cubeId":cube,"userId":"u","sessionId":"s"}),
            )
            .unwrap(),
            key: key.into(),
            value: format!("memory {key}"),
            scope: Default::default(),
            metadata: Some(json!({"memory_type":kind,"category":category,"embedding":[1.0,0.0]})),
        })
        .await
        .unwrap();
    }
    let adapter = MemOsHttpAdapter::new(api);
    let body = json!({"workspace_id":"w","user_id":"u","mem_cube_id":"a","page":2,"page_size":1,"filter":{"category":"yes"},"include_skill_memory":false});
    let response = adapter
        .handle(HttpRequest::json(
            HttpMethod::Post,
            "/product/get_memory",
            body,
        ))
        .await;
    assert_eq!(response.status, 200, "{}", response.body);
    let data = &response.body["data"];
    assert_eq!(data["text_mem"][0]["total_nodes"], 2);
    assert_eq!(data["text_mem"][0]["memories"].as_array().unwrap().len(), 1);
    assert_eq!(data["pref_mem"][0]["total_nodes"], 1);
    assert_eq!(data["pref_mem"][0]["memories"], json!([]));
    assert_eq!(data["skill_mem"], json!([]));
    assert_eq!(data["tool_mem"][0]["total_nodes"], 1);
    assert_eq!(
        data["text_mem"][0]["memories"][0]["metadata"]["embedding"],
        json!([1.0, 0.0])
    );
    assert!(data.get("data").is_none());
}

#[tokio::test]
async fn get_memory_rejects_invalid_options() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = MemOsHttpAdapter::new(
        MemoryApi::open(dir.path().join("memory.sqlite"))
            .await
            .unwrap(),
    );
    for extra in [
        json!({"page":0}),
        json!({"page_size":0}),
        json!({"filter":{"key":{"bogus":1}}}),
        json!({"include_tool_memory":"yes"}),
    ] {
        let mut body = json!({"workspace_id":"w","user_id":"u","mem_cube_id":"a"});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let response = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/get_memory",
                body,
            ))
            .await;
        assert_eq!(response.status, 422, "{}", response.body);
    }
}
